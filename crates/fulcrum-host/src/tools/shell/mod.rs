//! `shell` tool: run a command in Git Bash with a Windows Job Object and bounded output.

pub(crate) mod destructive;
pub(crate) mod git_bash;
mod process;

use super::{
    ApprovalOutcome, ApprovalPrompt, ToolContext, ToolError, ToolStatus, invalid_arguments,
    parse_args, truncate_model_output,
};
use git_bash::discover_git_bash;
use process::{ProcessOutcome, ProcessRequest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::time::Instant;

pub(crate) const NAME: &str = "shell";
pub(crate) const DESCRIPTION: &str = "Run a command through Git Bash in the project root or a specified working directory. \
Commands run with the current user's full permissions without a sandbox; stdin is closed and v1 has no background tasks. \
Returns structured JSON with exitCode, merged output, timedOut, truncated, and wallTimeSeconds. Clearly destructive commands require user confirmation.";

/// Environment variables removed from the child process before launch.
const SENSITIVE_ENV_KEYS: &[&str] = &[
    "FULCRUM_API_KEY",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "AZURE_OPENAI_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "DEEPSEEK_API_KEY",
    "DASHSCOPE_API_KEY",
    "OPENROUTER_API_KEY",
    "MISTRAL_API_KEY",
];

pub(crate) struct ShellOutcome {
    pub status: ToolStatus,
    pub content: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ShellArgs {
    command: String,
    #[serde(default)]
    workdir: Option<String>,
    /// Milliseconds. Defaults to runtime.default_timeout_seconds and is capped by runtime.max_timeout_seconds.
    #[serde(default)]
    timeout: Option<u64>,
}

pub(crate) fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "command": {
                "type": "string",
                "description": "Shell command text passed to bash -c. stdin is closed; interactive commands will read EOF."
            },
            "workdir": {
                "type": "string",
                "description": "Working directory. Relative paths resolve against the project root; absolute paths and '..' are allowed. Defaults to the project root."
            },
            "timeout": {
                "type": "integer",
                "minimum": 1,
                "description": "Timeout in milliseconds. Defaults to runtime.default_timeout_seconds and is capped at runtime.max_timeout_seconds."
            }
        },
        "required": ["command"],
        "additionalProperties": false
    })
}

pub(crate) async fn execute(
    arguments: Value,
    ctx: &ToolContext,
) -> Result<ShellOutcome, ToolError> {
    execute_with_env(arguments, ctx, std::env::vars_os().collect()).await
}

async fn execute_with_env(
    arguments: Value,
    ctx: &ToolContext,
    environment: Vec<(OsString, OsString)>,
) -> Result<ShellOutcome, ToolError> {
    let args: ShellArgs = parse_args(NAME, arguments)?;
    if args.command.trim().is_empty() {
        return Err(invalid_arguments(NAME, "command must not be empty"));
    }
    if args.timeout == Some(0) {
        return Err(invalid_arguments(NAME, "timeout must be greater than 0"));
    }
    if args.workdir.as_deref() == Some("") {
        return Err(invalid_arguments(NAME, "workdir must not be empty"));
    }

    let runtime = ctx
        .runtime()
        .cloned()
        .ok_or_else(|| ToolError::failed("shell runtime configuration is unavailable"))?;
    let model_output_limit = runtime.max_model_output_bytes.max(1);

    let default_timeout_ms = runtime.default_timeout_seconds.saturating_mul(1_000);
    let max_timeout_ms = runtime.max_timeout_seconds.saturating_mul(1_000);
    let requested_timeout_ms = args.timeout.unwrap_or(default_timeout_ms);
    let timeout_clamped = requested_timeout_ms > max_timeout_ms;
    let timeout_ms = requested_timeout_ms.min(max_timeout_ms);
    let clamped_flag = timeout_clamped.then_some(true);

    let selected_workdir = match args.workdir.as_deref() {
        Some(raw) => ctx.resolve_path(raw),
        None => ctx.project_root().to_path_buf(),
    };
    let workdir = match validate_workdir(&selected_workdir) {
        Ok(path) => path,
        Err(message) => {
            return Ok(prelaunch_error_outcome(
                ToolStatus::Error,
                message,
                model_output_limit,
                clamped_flag,
                Instant::now(),
            ));
        }
    };

    if ctx.is_cancelled() {
        return Ok(cancelled_outcome(
            model_output_limit,
            clamped_flag,
            Duration::ZERO,
        ));
    }

    if let Some(found) = destructive::detect_destructive(&args.command, ctx.project_root()) {
        tracing::warn!(
            rule = found.rule,
            "shell command matched destructive approval rule"
        );
        let allowed = match ctx.approval_handler() {
            Some(handler) => {
                let prompt = ApprovalPrompt {
                    rule: found.rule,
                    command: args.command.clone(),
                    reason: found.reason,
                };
                let approval = handler.request_approval(prompt);
                tokio::select! {
                    _ = ctx.cancellation_token().cancelled() => {
                        return Ok(cancelled_outcome(
                            model_output_limit,
                            clamped_flag,
                            Duration::ZERO,
                        ));
                    }
                    outcome = approval => outcome,
                }
            }
            None => ApprovalOutcome::Denied,
        };
        match allowed {
            ApprovalOutcome::Confirmed => {}
            ApprovalOutcome::Denied => {
                return Ok(prelaunch_error_outcome(
                    ToolStatus::Error,
                    "permission denied by user".to_owned(),
                    model_output_limit,
                    clamped_flag,
                    Instant::now(),
                ));
            }
        }
    }

    if ctx.is_cancelled() {
        return Ok(cancelled_outcome(
            model_output_limit,
            clamped_flag,
            Duration::ZERO,
        ));
    }

    let bash_path = match discover_git_bash(&runtime) {
        Ok(path) => path,
        Err(error) => {
            return Ok(prelaunch_error_outcome(
                ToolStatus::Error,
                format!("failed to locate Git Bash: {error}"),
                model_output_limit,
                clamped_flag,
                Instant::now(),
            ));
        }
    };

    let environment = sanitize_environment(environment);
    let outcome = process::run_process(ProcessRequest {
        bash_path,
        command: args.command,
        workdir,
        timeout: Duration::from_millis(timeout_ms),
        cancel: ctx.cancellation_token().clone(),
        env: environment,
        capture_limit: runtime.max_capture_bytes,
        output_handler: ctx.output_handler().cloned(),
    })
    .await;

    Ok(build_outcome(outcome, model_output_limit, clamped_flag))
}

fn validate_workdir(path: &Path) -> Result<PathBuf, String> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(strip_verbatim_prefix(path)),
        Ok(_) => Err(format!("workdir is not a directory: {}", path.display())),
        Err(error) => Err(format!("invalid workdir {}: {error}", path.display())),
    }
}

/// Git Bash/MSYS programs prefer ordinary `C:\...` or `\\server\share` working directories over
/// verbatim `\\?\` paths. Strip the prefix only for the child process.
fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.as_os_str().to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

fn sanitize_environment<I>(variables: I) -> Vec<(OsString, OsString)>
where
    I: IntoIterator<Item = (OsString, OsString)>,
{
    variables
        .into_iter()
        .filter(|(key, _)| !is_sensitive_env_key(&key.to_string_lossy()))
        .collect()
}

fn is_sensitive_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    SENSITIVE_ENV_KEYS
        .iter()
        .any(|sensitive| upper == *sensitive)
        || upper.ends_with("_API_KEY")
        || upper.ends_with("_AUTH_TOKEN")
}

fn prelaunch_error_outcome(
    status: ToolStatus,
    error: String,
    model_limit: usize,
    timeout_clamped: Option<bool>,
    started: Instant,
) -> ShellOutcome {
    let outcome = ProcessOutcome {
        exit_code: None,
        captured: Vec::new(),
        capture_truncated: false,
        timed_out: false,
        cancelled: status == ToolStatus::Cancelled,
        error: Some(error),
        wall_time: started.elapsed(),
    };
    ShellOutcome {
        status,
        content: render_json(&outcome, model_limit, timeout_clamped, status),
    }
}

fn cancelled_outcome(
    model_limit: usize,
    timeout_clamped: Option<bool>,
    wall_time: Duration,
) -> ShellOutcome {
    let outcome = ProcessOutcome {
        exit_code: None,
        captured: Vec::new(),
        capture_truncated: false,
        timed_out: false,
        cancelled: true,
        error: None,
        wall_time,
    };
    ShellOutcome {
        status: ToolStatus::Cancelled,
        content: render_json(
            &outcome,
            model_limit,
            timeout_clamped,
            ToolStatus::Cancelled,
        ),
    }
}

fn build_outcome(
    outcome: ProcessOutcome,
    model_limit: usize,
    timeout_clamped: Option<bool>,
) -> ShellOutcome {
    let status = if outcome.cancelled {
        ToolStatus::Cancelled
    } else if outcome.timed_out {
        ToolStatus::TimedOut
    } else if outcome.error.is_some() {
        ToolStatus::Error
    } else {
        ToolStatus::Success
    };
    let content = render_json(&outcome, model_limit, timeout_clamped, status);
    ShellOutcome { status, content }
}

#[derive(Serialize)]
struct ShellResultJson {
    #[serde(rename = "exitCode")]
    exit_code: Option<i32>,
    output: String,
    #[serde(rename = "timedOut")]
    timed_out: bool,
    truncated: bool,
    #[serde(rename = "wallTimeSeconds")]
    wall_time_seconds: f64,
    #[serde(rename = "timeoutClamped", skip_serializing_if = "Option::is_none")]
    timeout_clamped: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn render_json(
    outcome: &ProcessOutcome,
    model_limit: usize,
    timeout_clamped: Option<bool>,
    status: ToolStatus,
) -> String {
    let decoded_output = String::from_utf8_lossy(&outcome.captured).into_owned();
    let wall_time_seconds = (outcome.wall_time.as_secs_f64() * 1_000.0).round() / 1_000.0;

    let error = match status {
        ToolStatus::Cancelled => Some("cancelled".to_owned()),
        ToolStatus::Error => outcome
            .error
            .clone()
            .or_else(|| Some("shell command failed".to_owned())),
        ToolStatus::TimedOut | ToolStatus::Success => None,
    };
    let exit_code = if matches!(
        status,
        ToolStatus::TimedOut | ToolStatus::Cancelled | ToolStatus::Error
    ) && outcome.exit_code.is_none()
    {
        None
    } else {
        outcome.exit_code
    };

    let mut budget = model_limit;
    loop {
        let (output, model_truncated) = if decoded_output.len() <= budget {
            (decoded_output.clone(), false)
        } else if budget == 0 {
            (String::new(), !decoded_output.is_empty())
        } else {
            (truncate_model_output(&decoded_output, budget), true)
        };
        let result = ShellResultJson {
            exit_code,
            output,
            timed_out: outcome.timed_out,
            truncated: outcome.capture_truncated || model_truncated,
            wall_time_seconds,
            timeout_clamped,
            error: error.clone(),
        };
        let json = serde_json::to_string(&result).expect("shell result serialization cannot fail");
        if json.len() <= model_limit || budget == 0 {
            return json;
        }
        let excess = json.len() - model_limit;
        budget = budget.saturating_sub(excess.max(16));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_model_api_key_variables_case_insensitively() {
        let env = vec![
            (OsString::from("PATH"), OsString::from("/usr/bin")),
            (
                OsString::from("FULCRUM_API_KEY"),
                OsString::from("secret-a"),
            ),
            (OsString::from("openai_api_key"), OsString::from("secret-b")),
            (
                OsString::from("ANTHROPIC_API_KEY"),
                OsString::from("secret-c"),
            ),
            (
                OsString::from("DEEPSEEK_API_KEY"),
                OsString::from("secret-d"),
            ),
            (
                OsString::from("ZHIPUAI_API_KEY"),
                OsString::from("secret-e"),
            ),
            (
                OsString::from("ANTHROPIC_AUTH_TOKEN"),
                OsString::from("secret-f"),
            ),
            (OsString::from("HOME"), OsString::from("/home/test")),
            (OsString::from("SAFE_SETTING"), OsString::from("keep-me")),
        ];
        let sanitized = sanitize_environment(env);
        let keys: Vec<String> = sanitized
            .iter()
            .map(|(key, _)| key.to_string_lossy().into_owned())
            .collect();
        assert_eq!(keys, vec!["PATH", "HOME", "SAFE_SETTING"]);
    }

    #[tokio::test]
    async fn child_environment_removes_model_api_keys_in_real_process() {
        use crate::config::{RuntimeConfig, ToolsConfig};

        let temp = tempfile::tempdir().expect("tempdir");
        let runtime = RuntimeConfig {
            bash_path: String::new(),
            default_timeout_seconds: 10,
            max_timeout_seconds: 20,
            max_capture_bytes: 64 * 1024,
            max_model_output_bytes: 60 * 1024,
        };
        let tools = ToolsConfig {
            search_limit: 100,
            search_timeout_seconds: 30,
            read_max_lines: 2_000,
            read_max_bytes: 51_200,
            read_max_line_chars: 2_000,
        };
        let ctx = ToolContext::new(
            temp.path(),
            tools,
            runtime.max_model_output_bytes,
            tokio_util::sync::CancellationToken::new(),
        )
        .with_runtime(runtime);

        // Use a minimal controlled environment so the test never prints the real process
        // environment or its real credentials.
        let environment: Vec<(OsString, OsString)> = vec![
            (
                OsString::from("PATH"),
                std::env::var_os("PATH").unwrap_or_default(),
            ),
            (
                OsString::from("SYSTEMROOT"),
                std::env::var_os("SystemRoot").unwrap_or_default(),
            ),
            (OsString::from("SAFE_SETTING"), OsString::from("keep-me")),
            (
                OsString::from("FULCRUM_API_KEY"),
                OsString::from("sk-fulcrum-secret"),
            ),
            (
                OsString::from("OPENAI_API_KEY"),
                OsString::from("sk-openai-secret"),
            ),
            (
                OsString::from("ANTHROPIC_API_KEY"),
                OsString::from("sk-anthropic-secret"),
            ),
            (
                OsString::from("ZHIPUAI_API_KEY"),
                OsString::from("sk-zhipu-secret"),
            ),
            (
                OsString::from("ANTHROPIC_AUTH_TOKEN"),
                OsString::from("sk-anthropic-token"),
            ),
        ];
        let command = r#"for k in FULCRUM_API_KEY OPENAI_API_KEY ANTHROPIC_API_KEY ZHIPUAI_API_KEY ANTHROPIC_AUTH_TOKEN; do v="${!k}"; if [ -n "$v" ]; then echo "$k=SET"; else echo "$k=unset"; fi; done; echo "SAFE_SETTING=$SAFE_SETTING""#;

        let outcome = execute_with_env(
            json!({ "command": command, "timeout": 5_000 }),
            &ctx,
            environment,
        )
        .await
        .expect("shell execution");
        assert_eq!(outcome.status, ToolStatus::Success, "{}", outcome.content);

        let value: Value = serde_json::from_str(&outcome.content).expect("JSON result");
        assert_eq!(value["exitCode"], 0);
        assert_eq!(
            value["output"],
            "FULCRUM_API_KEY=unset\nOPENAI_API_KEY=unset\nANTHROPIC_API_KEY=unset\nZHIPUAI_API_KEY=unset\nANTHROPIC_AUTH_TOKEN=unset\nSAFE_SETTING=keep-me\n"
        );
    }
}
