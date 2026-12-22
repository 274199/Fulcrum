//! File logging with size-based rotation and log-boundary redaction.

use anyhow::{Context, Result, anyhow};
use fulcrum_host::redact::sanitize_log_text;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;

pub const DEFAULT_LOG_MAX_BYTES: u64 = 5 * 1024 * 1024;
pub const DEFAULT_LOG_ROLLING_FILES: usize = 3;

/// Resolves the user state directory for logs, honoring `FULCRUM_LOG_DIR` for tests and overrides.
pub fn default_log_dir() -> Option<PathBuf> {
    if let Ok(value) = std::env::var("FULCRUM_LOG_DIR") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    let base = directories::BaseDirs::new()?;
    #[cfg(windows)]
    {
        Some(base.data_local_dir().join("fulcrum"))
    }
    #[cfg(not(windows))]
    {
        Some(
            base.state_dir()
                .map(|path| path.join("fulcrum"))
                .unwrap_or_else(|| base.data_local_dir().join("fulcrum")),
        )
    }
}

/// Appends to a log file, rotating to `.1`..`.N` when the active file would exceed the limit.
pub struct RollingFileWriter {
    path: PathBuf,
    max_bytes: u64,
    keep_files: usize,
    file: Option<File>,
    size: u64,
}

impl RollingFileWriter {
    pub fn open(path: impl Into<PathBuf>, max_bytes: u64, keep_files: usize) -> io::Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let size = file.metadata()?.len();
        Ok(Self {
            path,
            max_bytes,
            keep_files,
            file: Some(file),
            size,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write_all_rolling(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if self.max_bytes > 0
            && self.size > 0
            && self.size.saturating_add(bytes.len() as u64) > self.max_bytes
        {
            self.rotate()?;
        }
        if let Some(file) = self.file.as_mut() {
            file.write_all(bytes)?;
            file.flush()?;
        }
        self.size = self.size.saturating_add(bytes.len() as u64);
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.as_mut() {
            file.flush()?;
        }
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.file.take();
        if self.keep_files == 0 {
            let file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&self.path)?;
            self.file = Some(file);
            self.size = 0;
            return Ok(());
        }
        let oldest = backup_path(&self.path, self.keep_files);
        let _ = fs::remove_file(&oldest);
        for index in (1..self.keep_files).rev() {
            let from = backup_path(&self.path, index);
            let to = backup_path(&self.path, index + 1);
            if from.exists() {
                let _ = fs::rename(&from, &to);
            }
        }
        let first = backup_path(&self.path, 1);
        let _ = fs::remove_file(&first);
        if self.path.exists() {
            fs::rename(&self.path, &first)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.file = Some(file);
        self.size = 0;
        Ok(())
    }
}

fn backup_path(path: &Path, index: usize) -> PathBuf {
    let mut name = path
        .file_name()
        .map(OsString::from)
        .unwrap_or_else(|| OsString::from("fulcrum.log"));
    name.push(format!(".{index}"));
    path.with_file_name(name)
}

struct WriterState {
    rolling: RollingFileWriter,
    pending: Vec<u8>,
    secrets: Vec<String>,
}

impl WriterState {
    fn flush_pending(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending);
        let text = String::from_utf8_lossy(&pending);
        let secrets: Vec<&str> = self.secrets.iter().map(String::as_str).collect();
        let sanitized = sanitize_log_text(&text, &secrets);
        let _ = self.rolling.write_all_rolling(sanitized.as_bytes());
    }

    fn write_chunk(&mut self, buf: &[u8]) -> io::Result<()> {
        self.pending.extend_from_slice(buf);
        while let Some(position) = self.pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=position).collect();
            let text = String::from_utf8_lossy(&line);
            let secrets: Vec<&str> = self.secrets.iter().map(String::as_str).collect();
            let sanitized = sanitize_log_text(&text, &secrets);
            self.rolling.write_all_rolling(sanitized.as_bytes())?;
        }
        Ok(())
    }
}

impl Drop for WriterState {
    fn drop(&mut self) {
        self.flush_pending();
        let _ = self.rolling.flush();
    }
}

/// Thread-safe writer that redacts each complete log line before rolling it to disk.
#[derive(Clone)]
pub struct LogWriter {
    inner: Arc<Mutex<WriterState>>,
}

impl LogWriter {
    pub fn new(rolling: RollingFileWriter, secrets: Vec<String>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(WriterState {
                rolling,
                pending: Vec::new(),
                secrets,
            })),
        }
    }
}

impl Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.write_chunk(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.flush_pending();
        state.rolling.flush()
    }
}

impl<'a> MakeWriter<'a> for LogWriter {
    type Writer = LogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Installs the global file logger. Returns the active log file path.
pub fn init_logging(secrets: &[String]) -> Result<PathBuf> {
    let directory = default_log_dir().context("cannot determine log directory")?;
    let path = directory.join("fulcrum.log");
    let rolling = RollingFileWriter::open(&path, DEFAULT_LOG_MAX_BYTES, DEFAULT_LOG_ROLLING_FILES)
        .with_context(|| format!("failed to open log file {}", path.display()))?;
    let writer = LogWriter::new(rolling, secrets.to_vec());
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .with_target(false)
        .with_ansi(false)
        .try_init()
        .map_err(|error| anyhow!("failed to initialize logging: {error}"))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn rolling_writer_rotates_and_keeps_configured_backups() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("fulcrum.log");
        let mut writer = RollingFileWriter::open(&path, 20, 3).expect("open writer");
        for index in 0..8 {
            let line = format!("line-{index:02}-abcdefgh\n");
            writer
                .write_all_rolling(line.as_bytes())
                .expect("write line");
        }
        writer.flush().expect("flush");
        assert!(path.exists());
        assert!(temp.path().join("fulcrum.log.1").exists());
        assert!(temp.path().join("fulcrum.log.2").exists());
        assert!(temp.path().join("fulcrum.log.3").exists());
        assert!(!temp.path().join("fulcrum.log.4").exists());
        let active = fs::read_to_string(&path).expect("read active");
        assert!(active.contains("line-07"), "{active}");
    }

    #[test]
    fn log_writer_redacts_secrets_and_sensitive_patterns() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("fulcrum.log");
        let rolling = RollingFileWriter::open(&path, 1024 * 1024, 3).expect("open writer");
        let mut writer = LogWriter::new(rolling, vec!["exact-secret-value".to_owned()]);
        writeln!(
            writer,
            "Authorization: Bearer sk-header-secret-123456 api_key = \"file-secret\" FULCRUM_API_KEY=env-secret exact=exact-secret-value"
        )
        .expect("write line");
        writer.flush().expect("flush");
        drop(writer);
        let text = fs::read_to_string(&path).expect("read log");
        assert!(text.contains("[REDACTED]"), "{text}");
        for secret in [
            "Authorization",
            "sk-header-secret",
            "file-secret",
            "env-secret",
            "exact-secret-value",
        ] {
            assert!(!text.contains(secret), "leaked {secret}: {text}");
        }
    }
}
