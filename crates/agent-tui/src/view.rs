//! Minimal T0 render probe. Full layout, theme and widgets arrive in T1+.

use crate::model::{Screen, TranscriptEntry, UiState};
use agent_protocol::{CompletionStatus, ErrorCategory, SessionTitleStatus, ToolName, UsageSource};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::widgets::Paragraph;

pub fn render_snapshot(state: &UiState, width: u16, height: u16) -> String {
    let lines = snapshot_lines(state);
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test backend terminal");
    terminal
        .draw(|frame| {
            let area = frame.area();
            frame.render_widget(Paragraph::new(lines.join("\n")), area);
        })
        .expect("draw snapshot");
    let buffer = terminal.backend().buffer();
    let mut output = Vec::with_capacity(height as usize);
    for y in 0..height {
        let mut line = String::new();
        for x in 0..width {
            line.push_str(buffer[(x, y)].symbol());
        }
        output.push(line.trim_end().to_owned());
    }
    while output.last().is_some_and(String::is_empty) {
        output.pop();
    }
    output.join("\n")
}

pub fn snapshot_lines(state: &UiState) -> Vec<String> {
    let mut lines = Vec::new();
    match &state.host {
        Some(host) => {
            lines.push(format!(
                "Fulcrum {} · protocol v{}",
                host.version, host.protocol_version
            ));
            lines.push(format!(
                "model: {} · context window: {}",
                host.model, host.context_window
            ));
            lines.push(format!("cwd: {}", host.cwd));
        }
        None => lines.push("Fulcrum T0 · waiting for host_ready".to_owned()),
    }
    lines.push(format!(
        "screen: {}",
        match state.screen {
            Screen::Home => "home",
            Screen::Session => "session",
        }
    ));
    let turn = state
        .active_turn
        .as_ref()
        .map(|turn| format!("running({})", turn.as_str()))
        .unwrap_or_else(|| "idle".to_owned());
    let completed = state
        .last_completion
        .map(completion_label)
        .unwrap_or("none");
    lines.push(format!("turn: {turn} · last completion: {completed}"));
    if let Some(title) = &state.title {
        lines.push(format!(
            "title: {} ({})",
            title.text.as_deref().unwrap_or("-"),
            title_status_label(title.status)
        ));
    }
    if let Some(context) = &state.context {
        lines.push(format!("context: {}", format_context(context)));
    }
    lines.push(format!(
        "queue: {} · todos: {} · files: {} · completions: {} · diffs: {}",
        state.queue.len(),
        state.todos.len(),
        state.files.len(),
        state
            .completions
            .as_ref()
            .map(|completions| completions.candidates.len())
            .unwrap_or(0),
        state.diffs.len()
    ));
    if let Some(approval) = &state.approval {
        lines.push(format!(
            "approval: {} · {}",
            approval.reason, approval.command
        ));
    }
    if let Some(error) = state.errors.last() {
        lines.push(format!(
            "error[{}]: {}",
            error_category_label(error.category),
            error.message
        ));
    }
    lines.push(format!("transcript: {}", state.transcript.len()));
    for entry in &state.transcript {
        match entry {
            TranscriptEntry::User { text } => {
                lines.push(format!("user: {}", flatten(text)));
            }
            TranscriptEntry::Assistant {
                text,
                status,
                duration_ms,
                tokens_per_second,
                ..
            } => {
                let mut line = format!("assistant[{}]: {}", status.label(), flatten(text));
                if let Some(duration) = duration_ms {
                    line.push_str(&format!(" ({duration} ms"));
                    if let Some(tps) = tokens_per_second {
                        line.push_str(&format!(" · {tps:.1} tok/s"));
                    }
                    line.push(')');
                }
                lines.push(line);
            }
            TranscriptEntry::Tool {
                tool_name,
                summary,
                status,
                streamed_output,
                result,
                ..
            } => {
                let output = result
                    .as_ref()
                    .and_then(|result| match &result.body {
                        agent_protocol::ToolResultBody::Shell { output, .. } => {
                            Some(output.as_str())
                        }
                        _ => None,
                    })
                    .unwrap_or(streamed_output);
                let tail = output
                    .lines()
                    .last()
                    .map(|line| format!(" → {}", flatten(line)))
                    .unwrap_or_default();
                lines.push(format!(
                    "tool {} [{}] {}: {}{tail}",
                    tool_name_label(*tool_name),
                    status.label(),
                    summary,
                    result
                        .as_ref()
                        .map(|result| result.summary.as_str())
                        .unwrap_or("")
                ));
            }
            TranscriptEntry::Error { error } => {
                lines.push(format!(
                    "error[{}]: {}",
                    error_category_label(error.category),
                    error.message
                ));
            }
        }
    }
    lines
}

fn flatten(text: &str) -> String {
    text.lines().collect::<Vec<_>>().join(" / ")
}

fn format_context(context: &agent_protocol::ContextView) -> String {
    match context.source {
        UsageSource::Reported => {
            let mut line = format!("{} tokens", context.tokens);
            if let Some(percent) = context.used_percent {
                line.push_str(&format!(" ({percent:.1}% used)"));
            }
            if let Some(cached) = context.cached_tokens {
                line.push_str(&format!(" · {cached} cached"));
            }
            if let Some(cost) = context.cost_usd {
                line.push_str(&format!(" · ${cost:.2}"));
            }
            line
        }
        UsageSource::Estimated => format!("~{} tokens (estimated)", context.tokens),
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

fn title_status_label(status: SessionTitleStatus) -> &'static str {
    match status {
        SessionTitleStatus::Pending => "pending",
        SessionTitleStatus::Generating => "generating",
        SessionTitleStatus::Ready => "ready",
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
