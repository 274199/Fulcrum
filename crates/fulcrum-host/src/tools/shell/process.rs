//! OS process execution for the `shell` tool.
//!
//! On Windows this uses a suspended `CreateProcessW`, assigns the process to a Job Object with
//! `KILL_ON_JOB_CLOSE`, then resumes the primary thread. Only this module touches Win32 handles.

use crate::tools::OutputHandler;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

pub(crate) struct ProcessRequest {
    pub bash_path: PathBuf,
    pub command: String,
    pub workdir: PathBuf,
    pub timeout: Duration,
    pub cancel: CancellationToken,
    /// Complete child environment (already filtered of model API keys by `shell`).
    pub env: Vec<(OsString, OsString)>,
    pub capture_limit: usize,
    pub output_handler: Option<Arc<dyn OutputHandler>>,
}

/// Incremental UTF-8 decoder that preserves incomplete trailing sequences across pipe chunks.
pub(crate) struct Utf8StreamDecoder {
    pending: Vec<u8>,
}

impl Utf8StreamDecoder {
    pub(crate) fn new() -> Self {
        Self {
            pending: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut decoded = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(text) => {
                    decoded.push_str(text);
                    self.pending.clear();
                    break;
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    if valid > 0 {
                        if let Ok(text) = std::str::from_utf8(&self.pending[..valid]) {
                            decoded.push_str(text);
                        }
                        self.pending.drain(..valid);
                        continue;
                    }
                    if let Some(invalid_len) = error.error_len() {
                        decoded.push('\u{FFFD}');
                        let consume = invalid_len.min(self.pending.len()).max(1);
                        self.pending.drain(..consume);
                        continue;
                    }
                    // Incomplete trailing multibyte sequence: wait for the next chunk.
                    break;
                }
            }
        }
        decoded
    }

    pub(crate) fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let decoded = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        decoded
    }
}

pub(crate) struct ProcessOutcome {
    pub exit_code: Option<i32>,
    pub captured: Vec<u8>,
    pub capture_truncated: bool,
    pub timed_out: bool,
    pub cancelled: bool,
    pub error: Option<String>,
    pub wall_time: Duration,
}

impl ProcessOutcome {
    fn failure(error: String, started: Instant) -> Self {
        Self {
            exit_code: None,
            captured: Vec::new(),
            capture_truncated: false,
            timed_out: false,
            cancelled: false,
            error: Some(error),
            wall_time: started.elapsed(),
        }
    }

    fn cancelled(started: Instant) -> Self {
        Self {
            exit_code: None,
            captured: Vec::new(),
            capture_truncated: false,
            timed_out: false,
            cancelled: true,
            error: None,
            wall_time: started.elapsed(),
        }
    }
}

pub(crate) async fn run_process(request: ProcessRequest) -> ProcessOutcome {
    let started = Instant::now();
    if request.cancel.is_cancelled() {
        return ProcessOutcome::cancelled(started);
    }

    #[cfg(windows)]
    {
        windows::run(request, started).await
    }
    #[cfg(not(windows))]
    {
        let _ = (request, started);
        ProcessOutcome::failure(
            "shell runtime is only supported on Windows in v1".to_owned(),
            started,
        )
    }
}

#[cfg(windows)]
mod windows {
    use super::{ProcessOutcome, ProcessRequest, Utf8StreamDecoder};
    use std::ffi::{OsStr, OsString};
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::{null, null_mut};
    use std::thread;
    use std::time::Duration;
    use tokio::sync::{mpsc, oneshot};
    use tokio::time::Instant;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GENERIC_READ, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
        SetHandleInformation, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        ReadFile,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
        GetExitCodeProcess, INFINITE, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
        STARTUPINFOW, TerminateProcess, WaitForSingleObject,
    };

    const TERMINATION_GRACE: Duration = Duration::from_millis(1_000);

    struct SendHandle(HANDLE);
    // Win32 handles are process-wide kernel object references and may be used from any thread.
    unsafe impl Send for SendHandle {}
    unsafe impl Sync for SendHandle {}

    impl SendHandle {
        fn get(&self) -> HANDLE {
            self.0
        }
    }

    impl Drop for SendHandle {
        fn drop(&mut self) {
            if is_valid_handle(self.0) {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn is_valid_handle(handle: HANDLE) -> bool {
        !handle.is_null() && handle != INVALID_HANDLE_VALUE
    }

    fn last_error() -> String {
        std::io::Error::last_os_error().to_string()
    }

    struct Job {
        handle: SendHandle,
    }

    impl Job {
        fn new() -> Result<Self, String> {
            let raw = unsafe { CreateJobObjectW(null(), null()) };
            if !is_valid_handle(raw) {
                return Err(format!("CreateJobObjectW failed: {}", last_error()));
            }
            let job = Self {
                handle: SendHandle(raw),
            };
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = unsafe {
                SetInformationJobObject(
                    job.handle.get(),
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if ok == 0 {
                return Err(format!("SetInformationJobObject failed: {}", last_error()));
            }
            Ok(job)
        }

        fn handle(&self) -> HANDLE {
            self.handle.get()
        }

        fn terminate(&self) {
            unsafe {
                TerminateJobObject(self.handle(), 1);
            }
        }
    }

    struct RawChild {
        process: SendHandle,
        pipe_read: SendHandle,
    }

    pub(super) async fn run(request: ProcessRequest, started: Instant) -> ProcessOutcome {
        let job = match Job::new() {
            Ok(job) => job,
            Err(error) => return ProcessOutcome::failure(error, started),
        };
        let child = match spawn_process(&request, &job) {
            Ok(child) => child,
            Err(error) => return ProcessOutcome::failure(error, started),
        };
        let RawChild {
            process,
            pipe_read: read_handle,
        } = child;

        let (mut reader_rx, _reader_thread) = spawn_reader(read_handle);
        let (mut exit_rx, _waiter_thread) = spawn_waiter(process);

        let mut capture = OutputCapture::new(request.capture_limit);
        let mut decoder = Utf8StreamDecoder::new();
        let mut exit_finished = false;
        let mut exit_code: Option<u32> = None;
        let mut reader_closed = false;
        let mut timed_out = false;
        let mut cancelled = false;
        let mut grace_deadline: Option<Instant> = None;
        let deadline = Instant::now() + request.timeout;

        loop {
            if exit_finished && reader_closed {
                break;
            }
            if grace_deadline.is_some_and(|grace| Instant::now() >= grace) {
                break;
            }

            let grace_future = grace_deadline.unwrap_or(deadline);
            tokio::select! {
                _ = request.cancel.cancelled(), if !cancelled && !timed_out && exit_code.is_none() => {
                    cancelled = true;
                    job.terminate();
                    if grace_deadline.is_none() {
                        grace_deadline = Some(Instant::now() + TERMINATION_GRACE);
                    }
                }
                _ = tokio::time::sleep_until(deadline), if !timed_out && !cancelled && exit_code.is_none() => {
                    timed_out = true;
                    job.terminate();
                    if grace_deadline.is_none() {
                        grace_deadline = Some(Instant::now() + TERMINATION_GRACE);
                    }
                }
                exit = &mut exit_rx, if !exit_finished => {
                    exit_finished = true;
                    exit_code = exit.ok().flatten();
                    if !timed_out && !cancelled {
                        // No background tasks in v1: when the main process exits, terminate any
                        // remaining job members so inherited pipe handles close and output drains.
                        job.terminate();
                        if grace_deadline.is_none() {
                            grace_deadline = Some(Instant::now() + TERMINATION_GRACE);
                        }
                    }
                }
                chunk = reader_rx.recv(), if !reader_closed => {
                    match chunk {
                        Some(bytes) => {
                            capture.push(&bytes);
                            if let Some(handler) = &request.output_handler {
                                let text = decoder.push(&bytes);
                                if !text.is_empty() {
                                    handler.output_chunk(&text);
                                }
                            }
                        }
                        None => {
                            reader_closed = true;
                            if let Some(handler) = &request.output_handler {
                                let text = decoder.finish();
                                if !text.is_empty() {
                                    handler.output_chunk(&text);
                                }
                            }
                        }
                    }
                }
                _ = tokio::time::sleep_until(grace_future), if grace_deadline.is_some() => {
                    break;
                }
            }
        }

        let exit_error = if exit_finished && exit_code.is_none() && !timed_out && !cancelled {
            Some("failed to obtain process exit code".to_owned())
        } else {
            None
        };

        ProcessOutcome {
            exit_code: if timed_out || cancelled {
                None
            } else {
                exit_code.map(|code| code as i32)
            },
            captured: capture.bytes,
            capture_truncated: capture.truncated,
            timed_out,
            cancelled,
            error: exit_error,
            wall_time: started.elapsed(),
        }
    }

    struct OutputCapture {
        bytes: Vec<u8>,
        limit: usize,
        truncated: bool,
    }

    impl OutputCapture {
        fn new(limit: usize) -> Self {
            Self {
                bytes: Vec::new(),
                limit,
                truncated: false,
            }
        }

        fn push(&mut self, chunk: &[u8]) {
            if chunk.is_empty() {
                return;
            }
            if self.bytes.len() < self.limit {
                let take = (self.limit - self.bytes.len()).min(chunk.len());
                self.bytes.extend_from_slice(&chunk[..take]);
                if take < chunk.len() {
                    self.truncated = true;
                }
            } else {
                self.truncated = true;
            }
        }
    }

    fn spawn_reader(read_handle: SendHandle) -> (mpsc::Receiver<Vec<u8>>, thread::JoinHandle<()>) {
        let (tx, rx) = mpsc::channel::<Vec<u8>>(64);
        let handle = thread::spawn(move || {
            let mut buffer = vec![0u8; 8192];
            loop {
                let mut read = 0u32;
                let ok = unsafe {
                    ReadFile(
                        read_handle.get(),
                        buffer.as_mut_ptr(),
                        buffer.len() as u32,
                        &mut read,
                        null_mut(),
                    )
                };
                if ok == 0 || read == 0 {
                    break;
                }
                if tx.blocking_send(buffer[..read as usize].to_vec()).is_err() {
                    break;
                }
            }
        });
        (rx, handle)
    }

    fn spawn_waiter(
        process: SendHandle,
    ) -> (oneshot::Receiver<Option<u32>>, thread::JoinHandle<()>) {
        let (tx, rx) = oneshot::channel();
        let handle = thread::spawn(move || {
            let wait = unsafe { WaitForSingleObject(process.get(), INFINITE) };
            let mut code = 0u32;
            let exit_code = if wait == WAIT_OBJECT_0
                && unsafe { GetExitCodeProcess(process.get(), &mut code) } != 0
            {
                Some(code)
            } else {
                None
            };
            let _ = tx.send(exit_code);
        });
        (rx, handle)
    }

    fn spawn_process(request: &ProcessRequest, job: &Job) -> Result<RawChild, String> {
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: null_mut(),
            bInheritHandle: 1,
        };

        let mut read_raw: HANDLE = null_mut();
        let mut write_raw: HANDLE = null_mut();
        let pipe_ok = unsafe { CreatePipe(&mut read_raw, &mut write_raw, &sa, 0) };
        if pipe_ok == 0 || !is_valid_handle(read_raw) || !is_valid_handle(write_raw) {
            return Err(format!("CreatePipe failed: {}", last_error()));
        }
        let read_handle = SendHandle(read_raw);
        let write_handle = SendHandle(write_raw);
        if unsafe { SetHandleInformation(read_handle.get(), HANDLE_FLAG_INHERIT, 0) } == 0 {
            return Err(format!("SetHandleInformation failed: {}", last_error()));
        }

        let nul = wide_os(OsStr::new("NUL"));
        let stdin_raw = unsafe {
            CreateFileW(
                nul.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                &sa,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        if !is_valid_handle(stdin_raw) {
            return Err(format!("failed to open NUL for stdin: {}", last_error()));
        }
        let stdin_handle = SendHandle(stdin_raw);

        let mut startup: STARTUPINFOW = unsafe { zeroed() };
        startup.cb = size_of::<STARTUPINFOW>() as u32;
        startup.dwFlags = STARTF_USESTDHANDLES;
        startup.hStdInput = stdin_handle.get();
        startup.hStdOutput = write_handle.get();
        startup.hStdError = write_handle.get();

        let mut command_line = build_command_line(&request.bash_path, &request.command);
        let application = wide_os(request.bash_path.as_os_str());
        let workdir = wide_os(request.workdir.as_os_str());
        let environment = build_environment_block(&request.env);
        let mut process_info: PROCESS_INFORMATION = unsafe { zeroed() };

        let created = unsafe {
            CreateProcessW(
                application.as_ptr(),
                command_line.as_mut_ptr(),
                null(),
                null(),
                1,
                CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
                environment.as_ptr() as *const _,
                workdir.as_ptr(),
                &startup,
                &mut process_info,
            )
        };
        if created == 0 {
            return Err(format!("failed to start Git Bash: {}", last_error()));
        }

        let process = SendHandle(process_info.hProcess);
        let thread = SendHandle(process_info.hThread);

        let assigned = unsafe { AssignProcessToJobObject(job.handle(), process.get()) };
        if assigned == 0 {
            let error = last_error();
            unsafe {
                TerminateProcess(process.get(), 1);
            }
            return Err(format!("failed to assign process to Job Object: {error}"));
        }

        let resumed = unsafe { ResumeThread(thread.get()) };
        if resumed == u32::MAX {
            let error = last_error();
            job.terminate();
            return Err(format!("failed to resume Git Bash process: {error}"));
        }

        drop(thread);
        drop(stdin_handle);
        drop(write_handle);

        Ok(RawChild {
            process,
            pipe_read: read_handle,
        })
    }

    fn wide_os(text: &OsStr) -> Vec<u16> {
        text.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn build_command_line(bash_path: &Path, command: &str) -> Vec<u16> {
        let program = bash_path.to_string_lossy();
        let line = format!(
            "{} --noprofile --norc -c {}",
            quote_windows_arg(&program),
            quote_windows_arg(command)
        );
        line.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Quotes one argument using the Windows CRT/CommandLineToArgvW rules.
    fn quote_windows_arg(argument: &str) -> String {
        if argument.is_empty() {
            return "\"\"".to_owned();
        }
        let needs_quotes = argument
            .chars()
            .any(|ch| matches!(ch, ' ' | '\t' | '"' | '\n' | '\r'));
        if !needs_quotes {
            return argument.to_owned();
        }

        let mut quoted = String::with_capacity(argument.len() + 2);
        quoted.push('"');
        let mut backslashes = 0usize;
        for ch in argument.chars() {
            match ch {
                '\\' => backslashes += 1,
                '"' => {
                    for _ in 0..(backslashes * 2 + 1) {
                        quoted.push('\\');
                    }
                    quoted.push('"');
                    backslashes = 0;
                }
                _ => {
                    for _ in 0..backslashes {
                        quoted.push('\\');
                    }
                    backslashes = 0;
                    quoted.push(ch);
                }
            }
        }
        for _ in 0..(backslashes * 2) {
            quoted.push('\\');
        }
        quoted.push('"');
        quoted
    }

    fn build_environment_block(env: &[(OsString, OsString)]) -> Vec<u16> {
        let mut entries: Vec<&(OsString, OsString)> = env.iter().collect();
        entries.sort_by(|left, right| {
            left.0
                .to_string_lossy()
                .to_ascii_uppercase()
                .cmp(&right.0.to_string_lossy().to_ascii_uppercase())
        });

        let mut block = Vec::new();
        for (key, value) in entries {
            let key_wide: Vec<u16> = key.encode_wide().collect();
            if key_wide.is_empty() || key_wide.contains(&0) {
                continue;
            }
            block.extend(key_wide);
            block.push(b'=' as u16);
            block.extend(value.encode_wide());
            block.push(0);
        }
        if block.is_empty() {
            block.push(0);
        }
        block.push(0);
        block
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn incremental_decoder_handles_split_multibyte_characters() {
            let bytes = "你好🙂ok".as_bytes();
            let mut decoder = Utf8StreamDecoder::new();
            let mut decoded = String::new();
            for chunk in bytes.chunks(1) {
                decoded.push_str(&decoder.push(chunk));
            }
            decoded.push_str(&decoder.finish());
            assert_eq!(decoded, "你好🙂ok");
        }

        #[test]
        fn incremental_decoder_replaces_invalid_bytes_and_flushes_incomplete_tail() {
            let mut decoder = Utf8StreamDecoder::new();
            assert_eq!(decoder.push(&[0xff]), "\u{FFFD}");
            assert_eq!(decoder.push(&[0xe4, 0xbd]), "");
            assert_eq!(decoder.finish(), "\u{FFFD}");
        }

        #[test]
        fn quotes_arguments_per_windows_rules() {
            assert_eq!(quote_windows_arg("plain"), "plain");
            assert_eq!(quote_windows_arg(""), "\"\"");
            assert_eq!(quote_windows_arg("a b"), "\"a b\"");
            assert_eq!(quote_windows_arg("a\"b"), "\"a\\\"b\"");
            assert_eq!(
                quote_windows_arg(r"C:\Program Files\Git\"),
                "\"C:\\Program Files\\Git\\\\\""
            );
            assert_eq!(quote_windows_arg("echo \"hi\""), "\"echo \\\"hi\\\"\"");
        }

        #[test]
        fn environment_block_is_sorted_and_double_null_terminated() {
            let env = vec![
                (OsString::from("ZED"), OsString::from("1")),
                (OsString::from("ALPHA"), OsString::from("two")),
            ];
            let block = build_environment_block(&env);
            let text: Vec<u16> = "ALPHA=two\0ZED=1\0\0".encode_utf16().collect();
            assert_eq!(block, text);

            let empty = build_environment_block(&[]);
            assert_eq!(empty, vec![0, 0]);
        }

        #[test]
        fn build_command_line_uses_git_bash_flags_and_quotes_command() {
            let line = build_command_line(
                Path::new(r"C:\Program Files\Git\bin\bash.exe"),
                "echo \"hi\"",
            );
            let text = String::from_utf16_lossy(&line[..line.len() - 1]);
            let expected = "\"C:\\Program Files\\Git\\bin\\bash.exe\" --noprofile --norc -c \"echo \\\"hi\\\"\"";
            assert_eq!(text, expected);
        }
    }
}
