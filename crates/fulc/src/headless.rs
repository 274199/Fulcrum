//! Temporary headless developer client using the same Host command/event interface as the TUI.

use crate::args::Args;
use agent_protocol::{
    ApprovalDecision, AssistantFinishReason, CompletionStatus, ErrorCategory, HostCommand,
    HostEvent, RequestId, SessionTitleStatus, SubmitMode, ToolName, ToolResultBody, ToolRunStatus,
    UsageSource,
};
use anyhow::{Context, Result, anyhow, bail};
use fulcrum_host::config::{Config, LoadOptions, LoadedConfig};
use fulcrum_host::host::{HostHandle, HostSettings, spawn_host};
use fulcrum_host::model::{ModelClient, ModelClientOptions};
use fulcrum_host::tools::discover_git_bash;
use std::collections::HashSet;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};

pub const BIN_NAME: &str = "fulc-headless";
const READY_TIMEOUT: Duration = Duration::from_secs(5);

pub async fn run(args: Args) -> Result<()> {
    let invocation_dir =
        std::env::current_dir().context("failed to determine current directory")?;
    let env_api_key = std::env::var("FULCRUM_API_KEY").ok();
    let loaded = Config::load(&LoadOptions {
        invocation_dir,
        cwd: args.cwd,
        config: args.config,
        env_api_key,
        user_config_dir: None,
    })
    .context("failed to load configuration")?;

    let log_path =
        crate::logging::init_logging(&[loaded.config.model.api_key.expose_secret().to_owned()])
            .context("failed to initialize logging")?;
    tracing::info!(log = %log_path.display(), "logging initialized");

    // Preflight Git Bash and model client construction before HostReady, mirroring the requirement
    // that fatal configuration/environment errors are reported before entering the interactive UI.
    discover_git_bash(&loaded.config.runtime).context("Git Bash preflight failed")?;
    let model_client =
        ModelClient::from_config(&loaded.config.model, ModelClientOptions::default())
            .context("failed to initialize model client")?;

    let settings = HostSettings {
        project_root: loaded.project_root.clone(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        model_name: loaded.config.model.model.clone(),
        context_window: loaded.config.model.context_window,
        model_client: Arc::new(model_client),
        agent: loaded.config.agent.clone(),
        runtime: loaded.config.runtime.clone(),
        tools: loaded.config.tools.clone(),
    };

    let mut host = spawn_host(settings);
    let ready = tokio::time::timeout(READY_TIMEOUT, host.recv())
        .await
        .map_err(|_| anyhow!("host did not become ready within {READY_TIMEOUT:?}"))?;

    let event_info = match ready {
        Some(HostEvent::HostReady { host }) => host,
        Some(other) => bail!("expected host_ready, got {}", other.kind()),
        None => bail!("host stopped before becoming ready"),
    };
    print_ready(&event_info, &loaded);

    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();
    let mut state = HeadlessState::new();

    loop {
        tokio::select! {
            event = host.recv() => {
                match event {
                    Some(event) => render_event(event, &mut state),
                    None => break,
                }
            }
            line = lines.next_line(), if !state.stdin_closed => {
                match line {
                    Ok(Some(line)) => handle_line(&line, &mut state, &host).await?,
                    Ok(None) => {
                        state.stdin_closed = true;
                        if !state.shutdown_requested {
                            state.shutdown_requested = true;
                            let _ = host.send(HostCommand::Shutdown).await;
                        }
                    }
                    Err(error) => {
                        state.stdin_closed = true;
                        state.ensure_line_break();
                        emit_line(&format!("[stdin error] {error}"));
                        if !state.shutdown_requested {
                            state.shutdown_requested = true;
                            let _ = host.send(HostCommand::Shutdown).await;
                        }
                    }
                }
            }
            _ = tokio::signal::ctrl_c() => {
                if state.shutdown_requested {
                    tracing::debug!("Ctrl+C received while shutdown is already in progress");
                } else if state.turn_active {
                    state.ensure_line_break();
                    emit_line("[interrupt] requested");
                    let request_id = state.next_request_id();
                    let _ = host.send(HostCommand::Interrupt { request_id }).await;
                } else {
                    state.shutdown_requested = true;
                    state.ensure_line_break();
                    emit_line("[exit] Ctrl+C");
                    let _ = host.send(HostCommand::Shutdown).await;
                }
            }
        }
    }

    host.wait().await.context("host task failed")
}

struct HeadlessState {
    pending_approval: Option<agent_protocol::ApprovalId>,
    turn_active: bool,
    shutdown_requested: bool,
    stdin_closed: bool,
    next_request: u64,
    line_open: bool,
    streamed_tools: HashSet<agent_protocol::ToolCallId>,
}

impl HeadlessState {
    fn new() -> Self {
        Self {
            pending_approval: None,
            turn_active: false,
            shutdown_requested: false,
            stdin_closed: false,
            next_request: 0,
            line_open: false,
            streamed_tools: HashSet::new(),
        }
    }

    fn next_request_id(&mut self) -> RequestId {
        self.next_request += 1;
        RequestId::new(format!("headless-req-{}", self.next_request))
    }

    fn ensure_line_break(&mut self) {
        if self.line_open {
            emit_stdout("\n");
            self.line_open = false;
        }
    }
}

async fn handle_line(line: &str, state: &mut HeadlessState, host: &HostHandle) -> Result<()> {
    let trimmed = line.trim();

    if let Some(approval_id) = state.pending_approval.clone() {
        let confirm = trimmed.eq_ignore_ascii_case("y") || trimmed.eq_ignore_ascii_case("yes");
        let decision = if confirm {
            ApprovalDecision::Confirm
        } else {
            ApprovalDecision::Cancel
        };
        host.send(HostCommand::ResolveApproval {
            approval_id,
            decision,
        })
        .await
        .context("failed to send approval decision")?;
        return Ok(());
    }

    if state.shutdown_requested {
        return Ok(());
    }

    if trimmed.is_empty() {
        return Ok(());
    }

    if trimmed.eq_ignore_ascii_case("quit")
        || trimmed.eq_ignore_ascii_case("exit")
        || trimmed == "/quit"
    {
        state.shutdown_requested = true;
        state.ensure_line_break();
        host.send(HostCommand::Shutdown)
            .await
            .context("failed to send shutdown")?;
        return Ok(());
    }

    if trimmed.eq_ignore_ascii_case("/retry") {
        let request_id = state.next_request_id();
        host.send(HostCommand::Retry {
            request_id,
            turn_id: None,
        })
        .await
        .context("failed to send retry")?;
        return Ok(());
    }

    if trimmed.eq_ignore_ascii_case("/new") {
        let request_id = state.next_request_id();
        host.send(HostCommand::NewSession { request_id })
            .await
            .context("failed to send new session")?;
        return Ok(());
    }

    if let Some(rest) = trimmed.strip_prefix("/queue") {
        if rest.is_empty() || rest.chars().next().is_some_and(char::is_whitespace) {
            let text = rest.trim_start();
            if text.is_empty() {
                state.ensure_line_break();
                emit_line("[queue] usage: /queue <text>");
                return Ok(());
            }
            let request_id = state.next_request_id();
            host.send(HostCommand::SubmitInput {
                request_id,
                text: text.to_owned(),
                mode: SubmitMode::Queue,
            })
            .await
            .context("failed to queue input")?;
            return Ok(());
        }
    }

    let request_id = state.next_request_id();
    host.send(HostCommand::SubmitInput {
        request_id,
        text: line.to_owned(),
        mode: SubmitMode::SendOrSteer,
    })
    .await
    .context("failed to submit input")?;
    Ok(())
}

fn render_event(event: HostEvent, state: &mut HeadlessState) {
    match event {
        HostEvent::HostReady { .. } | HostEvent::InputAccepted { .. } => {}
        HostEvent::SessionTitleUpdated { title } => {
            if title.status == SessionTitleStatus::Ready {
                if let Some(text) = title.text {
                    state.ensure_line_break();
                    emit_line(&format!("[session] {text}"));
                }
            }
        }
        HostEvent::TurnStarted { .. } => {
            state.turn_active = true;
            state.ensure_line_break();
        }
        HostEvent::AssistantStarted { .. } => {}
        HostEvent::AssistantDelta { delta, .. } => {
            if !delta.is_empty() {
                emit_stdout(&delta);
                state.line_open = !delta.ends_with('\n');
            }
        }
        HostEvent::AssistantFinished {
            reason,
            duration_ms,
            tokens_per_second,
            ..
        } => {
            state.ensure_line_break();
            let reason = match reason {
                AssistantFinishReason::Completed => "completed",
                AssistantFinishReason::Interrupted => "interrupted",
                AssistantFinishReason::Failed => "failed",
            };
            let mut line = format!("[assistant] {reason} in {duration_ms} ms");
            if let Some(tps) = tokens_per_second {
                line.push_str(&format!(" · {tps:.1} tok/s"));
            }
            emit_line(&line);
        }
        HostEvent::ToolCallStarted {
            tool_name, summary, ..
        } => {
            state.ensure_line_break();
            emit_line(&format!("[tool] {}: {summary}", tool_name_label(tool_name)));
        }
        HostEvent::ToolOutput {
            tool_call_id,
            chunk,
            ..
        } => {
            if !chunk.is_empty() {
                state.streamed_tools.insert(tool_call_id);
                emit_stdout(&chunk);
                state.line_open = !chunk.ends_with('\n');
            }
        }
        HostEvent::ToolFinished { result, .. } => {
            state.ensure_line_break();
            let status = match result.status {
                ToolRunStatus::Success => "success",
                ToolRunStatus::Error => "error",
                ToolRunStatus::Cancelled => "cancelled",
                ToolRunStatus::TimedOut => "timed_out",
            };
            let mut details = String::new();
            if let Some(code) = result.stats.exit_code {
                details.push_str(&format!(", exit {code}"));
            }
            if result.stats.timed_out {
                details.push_str(", timed out");
            }
            if result.stats.truncated {
                details.push_str(", truncated");
            }
            let mut line = format!(
                "[tool done] {}: {status}{details}",
                tool_name_label(result.tool_name)
            );
            if let Some(error) = &result.error {
                line.push_str(&format!(" — {error}"));
            }
            emit_line(&line);

            if result.tool_name == ToolName::Shell {
                // ToolOutput normally streams the output; fall back to the final body only when
                // no live chunk reached this client (for example under backpressure).
                if !state.streamed_tools.remove(&result.tool_call_id)
                    && let ToolResultBody::Shell { output, .. } = &result.body
                {
                    emit_tool_preview(output);
                }
            } else if result.status == ToolRunStatus::Success {
                let content = match &result.body {
                    ToolResultBody::Read { content, .. } | ToolResultBody::Text { content } => {
                        Some(content.as_str())
                    }
                    _ => None,
                };
                if let Some(content) = content {
                    emit_tool_preview(content);
                }
            }
        }
        HostEvent::ContextUpdated { context } => {
            state.ensure_line_break();
            let line = match context.source {
                UsageSource::Reported => {
                    let mut line = format!("[context] {} tokens", context.tokens);
                    if let Some(percent) = context.used_percent {
                        line.push_str(&format!(" ({percent:.1}% used)"));
                    }
                    if let Some(cached) = context.cached_tokens {
                        line.push_str(&format!(", {cached} cached"));
                    }
                    line
                }
                UsageSource::Estimated => {
                    format!("[context] ≈ {} tokens (est.)", context.tokens)
                }
            };
            emit_line(&line);
        }
        HostEvent::ApprovalRequested { request } => {
            state.ensure_line_break();
            emit_line(&format!("[approval] {}", request.reason));
            emit_line(&format!("command: {}", request.command));
            emit_line("Type 'y' + Enter to confirm; anything else cancels.");
            state.pending_approval = Some(request.approval_id);
        }
        HostEvent::ApprovalResolved {
            approval_id,
            decision,
        } => {
            state.ensure_line_break();
            if state.pending_approval.as_ref() == Some(&approval_id) {
                state.pending_approval = None;
            }
            emit_line(&format!(
                "[approval] {}",
                match decision {
                    ApprovalDecision::Confirm => "confirmed",
                    ApprovalDecision::Cancel => "cancelled",
                }
            ));
        }
        HostEvent::TurnCancelled { .. } => {
            state.ensure_line_break();
            emit_line("[turn] cancelled");
        }
        HostEvent::Completed {
            status,
            session_id: _,
            turn_id: _,
        } => {
            state.ensure_line_break();
            state.turn_active = false;
            state.pending_approval = None;
            emit_line(&format!("[completed: {}]", completion_label(status)));
        }
        HostEvent::Error { error } => {
            state.ensure_line_break();
            emit_line(&format!(
                "[error:{}] {}",
                error_category_label(error.category),
                error.message
            ));
            if let Some(details) = error.details {
                emit_line(&format!("  {details}"));
            }
        }
        other => {
            tracing::debug!(event = other.kind(), "headless event is not rendered yet");
        }
    }
}

fn emit_tool_preview(content: &str) {
    const MAX_PREVIEW_LINES: usize = 20;
    const MAX_PREVIEW_CHARS: usize = 2_000;
    if content.trim().is_empty() {
        return;
    }
    let mut printed_chars = 0usize;
    let lines: Vec<&str> = content.lines().collect();
    for line in lines.iter().take(MAX_PREVIEW_LINES) {
        if printed_chars >= MAX_PREVIEW_CHARS {
            break;
        }
        let remaining = MAX_PREVIEW_CHARS - printed_chars;
        let preview: String = line.chars().take(remaining).collect();
        printed_chars += preview.chars().count();
        emit_line(&format!("  {preview}"));
    }
    if lines.len() > MAX_PREVIEW_LINES || printed_chars >= MAX_PREVIEW_CHARS {
        emit_line("  …");
    }
}

fn tool_name_label(tool: ToolName) -> &'static str {
    match tool {
        ToolName::Read => "read",
        ToolName::Glob => "glob",
        ToolName::Grep => "grep",
        ToolName::Edit => "edit",
        ToolName::Write => "write",
        ToolName::Patch => "patch",
        ToolName::Shell => "shell",
    }
}

fn completion_label(status: CompletionStatus) -> &'static str {
    match status {
        CompletionStatus::Completed => "completed",
        CompletionStatus::Cancelled => "cancelled",
        CompletionStatus::Failed => "failed",
        CompletionStatus::MaxIterations => "max_iterations",
    }
}

fn error_category_label(category: ErrorCategory) -> &'static str {
    match category {
        ErrorCategory::Config => "config",
        ErrorCategory::Auth => "auth",
        ErrorCategory::RateLimit => "rate_limit",
        ErrorCategory::Network => "network",
        ErrorCategory::Protocol => "protocol",
        ErrorCategory::ContextLengthExceeded => "context_length_exceeded",
        ErrorCategory::Internal => "internal",
    }
}

fn print_ready(info: &agent_protocol::HostInfo, loaded: &LoadedConfig) {
    emit_line("host_ready");
    emit_line(&format!("  version: {}", info.version));
    emit_line(&format!("  protocol_version: {}", info.protocol_version));
    emit_line(&format!("  model: {}", info.model));
    emit_line(&format!("  context_window: {}", info.context_window));
    emit_line(&format!("  cwd: {}", info.cwd));
    emit_line(&format!(
        "  config: {} ({})",
        friendly_path(loaded.source.path()),
        loaded.source.kind()
    ));
    emit_line("");
    emit_line(
        "Headless developer client (temporary; replaced by the TUI). Type a prompt and press Enter.",
    );
    emit_line(
        "Commands: /retry replays the last user turn; /queue <text> queues input; /new resets the session; quit or EOF exits.",
    );
    emit_line(
        "While a turn is running, normal input steers it; Ctrl+C interrupts the current turn.",
    );
    emit_line(
        "Note: destructive shell commands ask for 'y' confirmation; any other answer cancels.",
    );
}

fn friendly_path(path: &Path) -> String {
    let text = path.display().to_string();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

fn emit_stdout(text: &str) {
    let mut stdout = io::stdout().lock();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.flush();
}

fn emit_line(text: &str) {
    let mut stdout = io::stdout().lock();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.write_all(b"\n");
    let _ = stdout.flush();
}
