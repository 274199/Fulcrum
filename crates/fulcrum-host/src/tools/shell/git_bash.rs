//! Git Bash discovery and validation.

use crate::config::RuntimeConfig;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use thiserror::Error;

#[derive(Debug, Clone, Default)]
pub struct BashEnvironment {
    pub fulcrum_bash: Option<OsString>,
    pub program_files: Option<OsString>,
    pub local_app_data: Option<OsString>,
    pub path: Option<OsString>,
    pub system_root: Option<OsString>,
}

impl BashEnvironment {
    pub fn from_process() -> Self {
        Self {
            fulcrum_bash: std::env::var_os("FULCRUM_BASH"),
            program_files: std::env::var_os("ProgramFiles"),
            local_app_data: std::env::var_os("LOCALAPPDATA"),
            path: std::env::var_os("PATH"),
            system_root: std::env::var_os("SystemRoot"),
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum BashDiscoveryError {
    #[error("configured {origin} is not a valid Git Bash at {path:?}: {reason}")]
    InvalidConfigured {
        origin: &'static str,
        path: PathBuf,
        reason: String,
    },

    #[error("Git Bash not found; checked: {checked}")]
    NotFound { checked: String },
}

/// Discovers and validates Git Bash using the current process environment.
///
/// Precedence: `runtime.bash_path` > `FULCRUM_BASH` > `%ProgramFiles%\\Git\\bin\\bash.exe` >
/// `%LOCALAPPDATA%\\Programs\\Git\\bin\\bash.exe` > `bash.exe` on `PATH`.
/// Explicit configuration/environment values fail closed; automatic candidates are tried in
/// order and invalid ones are skipped.
pub fn discover_git_bash(runtime: &RuntimeConfig) -> Result<PathBuf, BashDiscoveryError> {
    let environment = BashEnvironment::from_process();
    discover_with(runtime, &environment, &validate_git_bash)
}

fn discover_with<F>(
    runtime: &RuntimeConfig,
    environment: &BashEnvironment,
    validate: &F,
) -> Result<PathBuf, BashDiscoveryError>
where
    F: Fn(&Path) -> Result<(), String>,
{
    if !runtime.bash_path.trim().is_empty() {
        let path = PathBuf::from(&runtime.bash_path);
        validate_configured("runtime.bash_path", &path, validate)?;
        return Ok(path);
    }

    if let Some(value) = environment.fulcrum_bash.as_deref() {
        if !value.to_string_lossy().trim().is_empty() {
            let path = PathBuf::from(value);
            validate_configured("FULCRUM_BASH", &path, validate)?;
            return Ok(path);
        }
    }

    let mut seen = Vec::new();
    let mut checked = Vec::new();

    if let Some(program_files) = environment.program_files.as_deref() {
        let candidate = PathBuf::from(program_files)
            .join("Git")
            .join("bin")
            .join("bash.exe");
        if let Some(found) =
            try_candidate(&candidate, environment, validate, &mut seen, &mut checked)
        {
            return Ok(found);
        }
    }

    if let Some(local_app_data) = environment.local_app_data.as_deref() {
        let candidate = PathBuf::from(local_app_data)
            .join("Programs")
            .join("Git")
            .join("bin")
            .join("bash.exe");
        if let Some(found) =
            try_candidate(&candidate, environment, validate, &mut seen, &mut checked)
        {
            return Ok(found);
        }
    }

    if let Some(path_value) = environment.path.as_deref() {
        for directory in std::env::split_paths(path_value) {
            if directory.as_os_str().is_empty() {
                continue;
            }
            let directory = strip_path_quotes(&directory);
            let candidate = directory.join("bash.exe");
            if let Some(found) =
                try_candidate(&candidate, environment, validate, &mut seen, &mut checked)
            {
                return Ok(found);
            }
        }
    }

    if checked.is_empty() {
        checked.push("no bash.exe found at standard paths or on PATH".to_owned());
    }
    Err(BashDiscoveryError::NotFound {
        checked: checked.join("; "),
    })
}

fn validate_configured<F>(
    origin: &'static str,
    path: &Path,
    validate: &F,
) -> Result<(), BashDiscoveryError>
where
    F: Fn(&Path) -> Result<(), String>,
{
    if is_system32_placeholder(path) {
        return Err(BashDiscoveryError::InvalidConfigured {
            origin,
            path: path.to_path_buf(),
            reason: "System32 bash.exe is a WSL placeholder, not Git Bash".to_owned(),
        });
    }
    let reason = if !path.is_file() {
        Some("file not found".to_owned())
    } else {
        validate(path).err()
    };
    match reason {
        Some(reason) => Err(BashDiscoveryError::InvalidConfigured {
            origin,
            path: path.to_path_buf(),
            reason,
        }),
        None => Ok(()),
    }
}

fn try_candidate<F>(
    candidate: &Path,
    environment: &BashEnvironment,
    validate: &F,
    seen: &mut Vec<String>,
    checked: &mut Vec<String>,
) -> Option<PathBuf>
where
    F: Fn(&Path) -> Result<(), String>,
{
    let _ = environment;
    let key = candidate
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    if seen.contains(&key) {
        return None;
    }
    seen.push(key);

    if is_system32_placeholder(candidate) {
        checked.push(format!(
            "{} (System32 WSL placeholder excluded)",
            candidate.display()
        ));
        return None;
    }
    if !candidate.is_file() {
        return None;
    }
    match validate(candidate) {
        Ok(()) => Some(candidate.to_path_buf()),
        Err(reason) => {
            checked.push(format!("{} ({reason})", candidate.display()));
            None
        }
    }
}

fn strip_path_quotes(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    let trimmed = text.trim().trim_matches('"');
    PathBuf::from(trimmed)
}

fn is_system32_placeholder(path: &Path) -> bool {
    path.components().any(|component| match component {
        Component::Normal(name) => {
            let name = name.to_string_lossy();
            name.eq_ignore_ascii_case("system32") || name.eq_ignore_ascii_case("syswow64")
        }
        _ => false,
    })
}

/// Runs the validation commands (`--version` and `-c "uname -s"`) against a candidate binary.
pub fn validate_git_bash(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err("file not found".to_owned());
    }

    let version = run_validation_command(path, &["--version"])?;
    let version_text = format!(
        "{}{}",
        String::from_utf8_lossy(&version.stdout),
        String::from_utf8_lossy(&version.stderr)
    );
    if !version.status.success() {
        return Err(format!("--version exited with {}", version.status));
    }
    if !version_text.to_ascii_lowercase().contains("bash") {
        return Err("--version output does not look like bash".to_owned());
    }

    let uname = run_validation_command(path, &["-c", "uname -s"])?;
    if !uname.status.success() {
        return Err(format!("uname -s exited with {}", uname.status));
    }
    let uname_text = String::from_utf8_lossy(&uname.stdout).to_ascii_uppercase();
    if !uname_text.contains("MINGW") && !uname_text.contains("MSYS") {
        return Err(format!(
            "uname -s did not report MINGW/MSYS (got {:?})",
            String::from_utf8_lossy(&uname.stdout).trim()
        ));
    }

    Ok(())
}

struct ValidationOutput {
    status: std::process::ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn run_validation_command(path: &Path, args: &[&str]) -> Result<ValidationOutput, String> {
    let mut command = Command::new(path);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command
        .output()
        .map_err(|error| format!("failed to run {}: {error}", path.display()))?;
    Ok(ValidationOutput {
        status: output.status,
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime_with_bash_path(path: &str) -> RuntimeConfig {
        RuntimeConfig {
            bash_path: path.to_owned(),
            default_timeout_seconds: 120,
            max_timeout_seconds: 600,
            max_capture_bytes: 1_048_576,
            max_model_output_bytes: 65_536,
        }
    }

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create dirs");
        }
        std::fs::write(path, b"placeholder").expect("write placeholder");
    }

    #[test]
    fn configured_path_wins_and_fails_closed_when_invalid() {
        let temp = tempfile::tempdir().expect("tempdir");
        let configured = temp.path().join("custom-bash.exe");
        touch(&configured);
        let env = BashEnvironment {
            fulcrum_bash: Some(OsString::from(temp.path().join("env-bash.exe"))),
            ..BashEnvironment::default()
        };

        let runtime = runtime_with_bash_path(configured.to_str().expect("utf8"));
        let found = discover_with(&runtime, &env, &|_| Ok(())).expect("configured path");
        assert_eq!(found, configured);

        let invalid = temp.path().join("missing-bash.exe");
        let runtime = runtime_with_bash_path(invalid.to_str().expect("utf8"));
        let error = discover_with(&runtime, &env, &|_| Ok(()))
            .expect_err("invalid configured path must not fall back");
        assert!(
            matches!(
                error,
                BashDiscoveryError::InvalidConfigured {
                    origin: "runtime.bash_path",
                    ..
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn environment_override_precedes_standard_paths() {
        let temp = tempfile::tempdir().expect("tempdir");
        let env_bash = temp.path().join("env-bash.exe");
        let pf_bash = temp.path().join("pf/Git/bin/bash.exe");
        touch(&env_bash);
        touch(&pf_bash);
        let env = BashEnvironment {
            fulcrum_bash: Some(env_bash.clone().into_os_string()),
            program_files: Some(temp.path().join("pf").into_os_string()),
            ..BashEnvironment::default()
        };
        let runtime = runtime_with_bash_path("");

        let found = discover_with(&runtime, &env, &|_| Ok(())).expect("env bash");
        assert_eq!(found, env_bash);
    }

    #[test]
    fn auto_discovery_prefers_program_files_then_local_app_data_then_path() {
        let temp = tempfile::tempdir().expect("tempdir");
        let pf_bash = temp.path().join("pf/Git/bin/bash.exe");
        let lad_bash = temp.path().join("lad/Programs/Git/bin/bash.exe");
        let path_bash = temp.path().join("pathdir/bash.exe");
        touch(&pf_bash);
        touch(&lad_bash);
        touch(&path_bash);

        let mut env = BashEnvironment {
            program_files: Some(temp.path().join("pf").into_os_string()),
            local_app_data: Some(temp.path().join("lad").into_os_string()),
            path: Some(OsString::from(
                temp.path()
                    .join("pathdir")
                    .as_os_str()
                    .to_string_lossy()
                    .into_owned(),
            )),
            ..BashEnvironment::default()
        };
        let runtime = runtime_with_bash_path("");
        assert_eq!(
            discover_with(&runtime, &env, &|_| Ok(())).expect("program files"),
            pf_bash
        );

        std::fs::remove_file(&pf_bash).expect("remove pf bash");
        assert_eq!(
            discover_with(&runtime, &env, &|_| Ok(())).expect("local app data"),
            lad_bash
        );

        std::fs::remove_file(&lad_bash).expect("remove lad bash");
        env.program_files = None;
        env.local_app_data = None;
        assert_eq!(
            discover_with(&runtime, &env, &|_| Ok(())).expect("path"),
            path_bash
        );
    }

    #[test]
    fn system32_placeholder_is_skipped_or_rejected() {
        let temp = tempfile::tempdir().expect("tempdir");
        let system32 = temp.path().join("Windows/System32/bash.exe");
        let path_bash = temp.path().join("pathdir/bash.exe");
        touch(&system32);
        touch(&path_bash);

        let env = BashEnvironment {
            path: Some(OsString::from(format!(
                "{};{}",
                temp.path().join("Windows/System32").display(),
                temp.path().join("pathdir").display()
            ))),
            ..BashEnvironment::default()
        };
        let runtime = runtime_with_bash_path("");

        let validated = std::cell::RefCell::new(Vec::new());
        let found = discover_with(&runtime, &env, &|path| {
            validated.borrow_mut().push(path.to_path_buf());
            Ok(())
        })
        .expect("should skip System32 placeholder");
        assert_eq!(found, path_bash);
        assert_eq!(validated.borrow().as_slice(), &[path_bash]);

        let runtime = runtime_with_bash_path(system32.to_str().expect("utf8"));
        let error = discover_with(&runtime, &BashEnvironment::default(), &|_| Ok(()))
            .expect_err("explicit System32 path must fail");
        assert!(
            matches!(error, BashDiscoveryError::InvalidConfigured { .. }),
            "{error}"
        );
    }

    #[test]
    fn invalid_auto_candidates_are_skipped_and_failure_lists_checked_paths() {
        let temp = tempfile::tempdir().expect("tempdir");
        let pf_bash = temp.path().join("pf/Git/bin/bash.exe");
        touch(&pf_bash);
        let env = BashEnvironment {
            program_files: Some(temp.path().join("pf").into_os_string()),
            ..BashEnvironment::default()
        };
        let runtime = runtime_with_bash_path("");

        let error = discover_with(&runtime, &env, &|_| Err("uname reports Linux".to_owned()))
            .expect_err("invalid candidate must be reported");
        let BashDiscoveryError::NotFound { checked } = error else {
            panic!("expected NotFound, got {error}");
        };
        assert!(checked.contains("pf"), "{checked}");
        assert!(checked.contains("uname reports Linux"), "{checked}");
    }

    #[cfg(windows)]
    #[test]
    fn discovers_and_validates_the_real_git_bash() {
        let runtime = runtime_with_bash_path("");
        let path = discover_git_bash(&runtime).expect("Git Bash should be discoverable");
        assert!(path.is_file());
        validate_git_bash(&path).expect("real Git Bash should validate as MINGW/MSYS");
    }
}
