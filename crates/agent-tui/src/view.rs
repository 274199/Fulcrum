//! T0 contract probe plus the T1 static Home/Session skeleton renderer.
//! T1 components use only semantic theme tokens and never hardcode colors.

use crate::glyphs;
use crate::layout::{
    HomeLayout, Layout, LayoutOptions, SessionLayout, compute_layout, too_small_message,
};
use crate::model::{Screen, TranscriptEntry, UiState};
use crate::theme::{InteractionState, ThemeRenderer};
use agent_protocol::{
    CompletionStatus, ContextView, ErrorCategory, FileChangeStatus, SessionTitleStatus, TodoStatus,
    ToolName, UsageSource,
};
use ratatui::Frame;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Wrap};
use std::time::{Duration, Instant};

pub const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

#[derive(Debug, Clone, Default)]
pub struct ViewContext<'a> {
    pub prompt_text: &'a str,
    pub leader_pending: bool,
    pub now: Option<Instant>,
}

pub fn spinner_glyph(elapsed: Duration) -> &'static str {
    let frame = (elapsed.as_millis() / 100) as usize % SPINNER_FRAMES.len();
    SPINNER_FRAMES[frame]
}

pub fn render_snapshot(state: &UiState, width: u16, height: u16) -> String {
    let lines = snapshot_lines(state);
    render_lines_to_snapshot(&lines, width, height)
}

fn render_lines_to_snapshot(lines: &[String], width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test backend terminal");
    terminal
        .draw(|frame| {
            let area = frame.area();
            frame.render_widget(Paragraph::new(lines.join("\n")), area);
        })
        .expect("draw snapshot");
    buffer_to_snapshot(terminal.backend().buffer(), width, height)
}

fn buffer_to_snapshot(buffer: &Buffer, width: u16, height: u16) -> String {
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

/// Render the static skeleton into a TestBackend and return its text snapshot.
pub fn render_app_snapshot(
    state: &UiState,
    theme: &ThemeRenderer,
    width: u16,
    height: u16,
    options: &LayoutOptions,
) -> String {
    render_app_snapshot_with_context(
        state,
        theme,
        width,
        height,
        options,
        &ViewContext::default(),
    )
}

pub fn render_app_snapshot_with_context(
    state: &UiState,
    theme: &ThemeRenderer,
    width: u16,
    height: u16,
    options: &LayoutOptions,
    context: &ViewContext<'_>,
) -> String {
    let buffer = render_app_buffer_with_context(state, theme, width, height, options, context);
    buffer_to_snapshot(&buffer, width, height)
}

pub fn render_app_buffer(
    state: &UiState,
    theme: &ThemeRenderer,
    width: u16,
    height: u16,
    options: &LayoutOptions,
) -> Buffer {
    render_app_buffer_with_context(
        state,
        theme,
        width,
        height,
        options,
        &ViewContext::default(),
    )
}

pub fn render_app_buffer_with_context(
    state: &UiState,
    theme: &ThemeRenderer,
    width: u16,
    height: u16,
    options: &LayoutOptions,
    context: &ViewContext<'_>,
) -> Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test backend terminal");
    terminal
        .draw(|frame| render_app_with_context(frame, state, theme, options, context))
        .expect("draw app snapshot");
    terminal.backend().buffer().clone()
}

pub fn render_app(
    frame: &mut Frame<'_>,
    state: &UiState,
    theme: &ThemeRenderer,
    options: &LayoutOptions,
) {
    render_app_with_context(frame, state, theme, options, &ViewContext::default());
}

pub fn render_app_with_context(
    frame: &mut Frame<'_>,
    state: &UiState,
    theme: &ThemeRenderer,
    options: &LayoutOptions,
    context: &ViewContext<'_>,
) {
    let area = frame.area();
    let layout = compute_layout(area, state.screen, options);
    let base_style = Style::default().bg(theme.color("background.base", None));
    frame.render_widget(Block::default().style(base_style), area);
    match layout {
        Layout::TooSmall { area } => {
            let style = Style::default().fg(theme.color("text.feedback.warning", None));
            frame.render_widget(
                Paragraph::new(too_small_message())
                    .style(style)
                    .alignment(Alignment::Center),
                area,
            );
        }
        Layout::Home(home) => draw_home(frame, state, theme, &home, context),
        Layout::Session(session) => draw_session(frame, state, theme, &session, context),
    }
}

fn style_fg(theme: &ThemeRenderer, path: &str) -> Style {
    Style::default().fg(theme.color(path, None))
}

fn style_fg_state(theme: &ThemeRenderer, path: &str, state: InteractionState) -> Style {
    Style::default().fg(theme.color(path, Some(state)))
}

fn style_bg(theme: &ThemeRenderer, path: &str) -> Style {
    Style::default().bg(theme.color(path, None))
}

fn draw_home(
    frame: &mut Frame<'_>,
    state: &UiState,
    theme: &ThemeRenderer,
    home: &HomeLayout,
    context: &ViewContext<'_>,
) {
    let version = state
        .host
        .as_ref()
        .map(|host| host.version.as_str())
        .unwrap_or("0.1.0");
    let mut logo_lines = vec![Line::from(Span::styled(
        glyphs::WORDMARK,
        style_fg(theme, "text.base").add_modifier(Modifier::BOLD),
    ))];
    if !home.hide_decorations {
        logo_lines.push(Line::from(Span::styled(
            format!("minimal coding agent · v{version}"),
            style_fg(theme, "text.muted"),
        )));
    }
    frame.render_widget(
        Paragraph::new(logo_lines).alignment(Alignment::Center),
        home.logo,
    );

    draw_prompt_box(
        frame,
        state,
        theme,
        home.prompt,
        "描述你要完成的开发任务……",
        true,
        context,
    );

    let hints = if context.leader_pending {
        "Ctrl+X …"
    } else if home.compact {
        "Enter send · Ctrl+P commands"
    } else {
        "Enter send · Shift+Enter newline · Ctrl+P commands"
    };
    frame.render_widget(
        Paragraph::new(Span::styled(hints, style_fg(theme, "text.muted"))),
        home.hints,
    );
    let cwd = state
        .host
        .as_ref()
        .map(|host| host.cwd.as_str())
        .unwrap_or("~");
    frame.render_widget(
        Paragraph::new(Span::styled(cwd, style_fg(theme, "text.muted"))),
        home.cwd,
    );
}

fn draw_session(
    frame: &mut Frame<'_>,
    state: &UiState,
    theme: &ThemeRenderer,
    session: &SessionLayout,
    context: &ViewContext<'_>,
) {
    draw_transcript(frame, state, theme, session.transcript);
    draw_prompt_box(
        frame,
        state,
        theme,
        session.prompt,
        "输入任务……",
        false,
        context,
    );
    draw_hints(frame, state, theme, session, context);
    draw_status_bar(frame, state, theme, session);
    if let Some(sidebar) = session.sidebar {
        draw_sidebar(frame, state, theme, sidebar, session.hide_decorations);
    }
}

fn draw_transcript(frame: &mut Frame<'_>, state: &UiState, theme: &ThemeRenderer, area: Rect) {
    let mut lines = Vec::new();
    for entry in &state.transcript {
        match entry {
            TranscriptEntry::User { text } => {
                lines.push(Line::from(vec![
                    Span::styled(
                        "User",
                        style_fg(theme, "text.base").add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(" "),
                    Span::styled(flatten(text), style_fg(theme, "text.base")),
                ]));
                lines.push(Line::from(""));
            }
            TranscriptEntry::Assistant {
                text,
                status,
                duration_ms,
                tokens_per_second,
                ..
            } => {
                let style = match status {
                    crate::model::AssistantStatus::Failed
                    | crate::model::AssistantStatus::Interrupted => {
                        style_fg(theme, "text.feedback.error")
                    }
                    _ => style_fg(theme, "text.base"),
                };
                lines.push(Line::from(Span::styled(
                    "Assistant",
                    style_fg(theme, "text.muted").add_modifier(Modifier::BOLD),
                )));
                for line in text.lines() {
                    lines.push(Line::from(Span::styled(line.to_owned(), style)));
                }
                if let Some(duration) = duration_ms {
                    let model = state
                        .host
                        .as_ref()
                        .map(|host| host.model.as_str())
                        .unwrap_or("model");
                    let mut footer = format!("agent · {model} · {:.1}s", *duration as f64 / 1000.0);
                    if let Some(tps) = tokens_per_second {
                        footer.push_str(&format!(" · {tps:.1} tok/s"));
                    }
                    if matches!(status, crate::model::AssistantStatus::Interrupted) {
                        footer.push_str(" · interrupted");
                    }
                    lines.push(Line::from(Span::styled(
                        footer,
                        style_fg(theme, "text.muted"),
                    )));
                }
                lines.push(Line::from(""));
            }
            TranscriptEntry::Tool {
                tool_name,
                summary,
                status,
                ..
            } => {
                let status_style = match status {
                    crate::model::ToolBlockStatus::Success => {
                        style_fg(theme, "text.feedback.success")
                    }
                    crate::model::ToolBlockStatus::Error
                    | crate::model::ToolBlockStatus::TimedOut => {
                        style_fg(theme, "text.feedback.error")
                    }
                    crate::model::ToolBlockStatus::Running => style_fg(theme, "text.feedback.info"),
                    crate::model::ToolBlockStatus::Cancelled => style_fg(theme, "text.faint"),
                };
                let accent = match status {
                    crate::model::ToolBlockStatus::Running => style_fg(theme, "text.feedback.info"),
                    crate::model::ToolBlockStatus::Error
                    | crate::model::ToolBlockStatus::TimedOut => {
                        style_fg(theme, "text.feedback.error")
                    }
                    _ => style_fg(theme, "border.base"),
                };
                lines.push(Line::from(vec![
                    Span::styled(glyphs::TOOL_BAR, accent),
                    Span::styled(
                        format!(" {} ", tool_name_label(*tool_name)),
                        style_fg(theme, "text.base"),
                    ),
                    Span::styled(summary.clone(), style_fg(theme, "text.muted")),
                    Span::raw(" "),
                    Span::styled(status.label(), status_style),
                ]));
            }
            TranscriptEntry::Error { error } => {
                lines.push(Line::from(Span::styled(
                    format!(
                        "error[{}]: {}",
                        error_category_label(error.category),
                        error.message
                    ),
                    style_fg(theme, "text.feedback.error"),
                )));
            }
        }
    }
    if let Some(approval) = &state.approval {
        lines.push(Line::from(Span::styled(
            format!("Confirm destructive command: {}", approval.command),
            style_fg(theme, "text.feedback.warning"),
        )));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(Style::default())
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn draw_prompt_box(
    frame: &mut Frame<'_>,
    state: &UiState,
    theme: &ThemeRenderer,
    area: Rect,
    placeholder: &str,
    home: bool,
    context: &ViewContext<'_>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let accent_style = style_fg_state(theme, "text.formfield", InteractionState::Focused);
    let border_style = style_fg(theme, "border.base");
    let width = usize::from(area.width);
    let inner_width = width.saturating_sub(4);

    let model = state
        .host
        .as_ref()
        .map(|host| host.model.as_str())
        .unwrap_or("model");
    let mut metadata = prompt_metadata(state, model, inner_width);
    if state.active_turn.is_some() {
        let elapsed = context
            .now
            .and_then(|now| {
                state
                    .turn_started_at
                    .map(|start| now.saturating_duration_since(start))
            })
            .unwrap_or_default();
        let status = format!(
            "{} Working… {:.1}s",
            spinner_glyph(elapsed),
            elapsed.as_secs_f64()
        );
        metadata.push_str("    ");
        metadata.push_str(&status);
    }
    if !state.queue.is_empty() {
        metadata.push_str(&format!("    {} queued", state.queue.len()));
    }
    let input_text = if context.prompt_text.is_empty() {
        placeholder
    } else {
        context.prompt_text
    };
    let top_border = format!(
        "{} {}{}{}",
        glyphs::PROMPT_ACCENT,
        glyphs::PROMPT_CORNER,
        glyphs::PROMPT_HORIZONTAL.repeat(width.saturating_sub(4)),
        glyphs::PROMPT_CORNER_END
    );
    let bottom_border = format!(
        "{} {}{}{}",
        glyphs::PROMPT_ACCENT,
        glyphs::PROMPT_CORNER_BOTTOM,
        glyphs::PROMPT_HORIZONTAL.repeat(width.saturating_sub(4)),
        glyphs::PROMPT_CORNER_BOTTOM_END
    );
    let mut lines = vec![
        Line::from(Span::styled(top_border, border_style)),
        Line::from(vec![
            Span::styled(
                format!("{} {}", glyphs::PROMPT_ACCENT, glyphs::PROMPT_VERTICAL),
                accent_style,
            ),
            Span::styled(
                format!(" {} {input_text}", glyphs::PROMPT_CARET),
                if home && context.prompt_text.is_empty() {
                    style_fg(theme, "text.muted")
                } else {
                    style_fg(theme, "text.base")
                },
            ),
        ]),
    ];
    if area.height >= 3 {
        lines.push(Line::from(vec![
            Span::styled(
                format!("{} {}", glyphs::PROMPT_ACCENT, glyphs::PROMPT_VERTICAL),
                border_style,
            ),
            Span::styled(format!(" {metadata}"), style_fg(theme, "text.muted")),
        ]));
    }
    if area.height >= 4 {
        lines.push(Line::from(Span::styled(bottom_border, border_style)));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn prompt_metadata(state: &UiState, model: &str, _inner_width: usize) -> String {
    let left = format!("{model} · auto");
    let right = match &state.context {
        Some(context) => match context.source {
            UsageSource::Reported => {
                let mut text = format!(
                    "{}/{}",
                    compact_tokens(context.tokens),
                    compact_tokens(context.context_window)
                );
                if let Some(percent) = context.used_percent {
                    text.push_str(&format!(" {percent:.0}%"));
                }
                if let Some(cost) = context.cost_usd {
                    text.push_str(&format!(" · ${cost:.2}"));
                }
                text
            }
            UsageSource::Estimated => {
                format!("≈ {} (est.)", compact_tokens(context.tokens))
            }
        },
        None => String::new(),
    };
    if right.is_empty() {
        left
    } else {
        format!("{left}    {right}")
    }
}

fn draw_hints(
    frame: &mut Frame<'_>,
    state: &UiState,
    theme: &ThemeRenderer,
    session: &SessionLayout,
    context: &ViewContext<'_>,
) {
    let running = state.active_turn.is_some();
    let text = if context.leader_pending {
        "Ctrl+X …"
    } else {
        match (running, session.compact_hints) {
            (true, true) => "Enter steer · Esc interrupt",
            (true, false) => "Enter steer · Ctrl+X Enter queue · Esc interrupt",
            (false, true) => "Enter send · Ctrl+P commands",
            (false, false) => "Enter send · Shift+Enter newline · @ files · / commands",
        }
    };
    frame.render_widget(
        Paragraph::new(Span::styled(text, style_fg(theme, "text.muted"))),
        session.hints,
    );
}

fn draw_status_bar(
    frame: &mut Frame<'_>,
    state: &UiState,
    theme: &ThemeRenderer,
    session: &SessionLayout,
) {
    let cwd = state
        .host
        .as_ref()
        .map(|host| host.cwd.as_str())
        .unwrap_or("~");
    let right = if session.compact_hints {
        "Ctrl+P"
    } else {
        "Ctrl+P commands · Ctrl+X b sidebar · ? help"
    };
    let line = Line::from(vec![
        Span::styled(cwd.to_owned(), style_fg(theme, "text.muted")),
        Span::raw("  "),
        Span::styled(right.to_owned(), style_fg(theme, "text.muted")),
    ]);
    frame.render_widget(Paragraph::new(line), session.status_bar);
}

fn draw_sidebar(
    frame: &mut Frame<'_>,
    state: &UiState,
    theme: &ThemeRenderer,
    area: Rect,
    hide_decorations: bool,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    frame.render_widget(
        Block::default().style(style_bg(theme, "background.raised.base")),
        area,
    );
    let padding = 2u16.min(area.width.saturating_sub(1) / 2);
    let inner = Rect::new(
        area.x + padding,
        area.y,
        area.width.saturating_sub(padding * 2).max(1),
        area.height,
    );
    let mut lines = Vec::new();
    let title = state
        .title
        .as_ref()
        .and_then(|title| title.text.as_deref())
        .unwrap_or("New session");
    lines.push(Line::from(Span::styled(
        title.to_owned(),
        style_fg(theme, "text.base").add_modifier(Modifier::BOLD),
    )));
    if let Some(title) = &state.title
        && title.status != SessionTitleStatus::Ready
    {
        lines.push(Line::from(Span::styled(
            match title.status {
                SessionTitleStatus::Pending => "title pending",
                SessionTitleStatus::Generating => "generating title…",
                SessionTitleStatus::Ready => "",
            },
            style_fg(theme, "text.muted"),
        )));
    }
    lines.push(Line::from(""));

    lines.push(Line::from(Span::styled(
        "Context",
        style_fg(theme, "text.base").add_modifier(Modifier::BOLD),
    )));
    if let Some(context) = &state.context {
        lines.extend(context_sidebar_lines(context, theme));
    } else {
        lines.push(Line::from(Span::styled(
            "no usage yet",
            style_fg(theme, "text.muted"),
        )));
    }
    lines.push(Line::from(""));

    lines.push(Line::from(Span::styled(
        "Todo",
        style_fg(theme, "text.base").add_modifier(Modifier::BOLD),
    )));
    if state.todos.is_empty() {
        lines.push(Line::from(Span::styled(
            "no todos",
            style_fg(theme, "text.muted"),
        )));
    } else {
        for todo in state
            .todos
            .iter()
            .take(if hide_decorations { 2 } else { 6 })
        {
            let (glyph, style) = match todo.status {
                TodoStatus::Pending => (glyphs::TODO_PENDING, style_fg(theme, "text.muted")),
                TodoStatus::InProgress => (
                    glyphs::TODO_IN_PROGRESS,
                    style_fg(theme, "text.feedback.warning"),
                ),
                TodoStatus::Completed => (glyphs::TODO_COMPLETED, style_fg(theme, "text.faint")),
                TodoStatus::Cancelled => (glyphs::TODO_CANCELLED, style_fg(theme, "text.faint")),
            };
            lines.push(Line::from(vec![
                Span::styled(format!("{glyph} "), style),
                Span::styled(todo.text.clone(), style),
            ]));
        }
    }
    lines.push(Line::from(""));

    if !state.files.is_empty() {
        lines.push(Line::from(Span::styled(
            "Modified Files",
            style_fg(theme, "text.base").add_modifier(Modifier::BOLD),
        )));
        for file in state
            .files
            .iter()
            .take(if hide_decorations { 2 } else { 8 })
        {
            let (status, status_style) = match file.status {
                FileChangeStatus::Added => ("A", style_fg(theme, "diff.text.added")),
                FileChangeStatus::Modified => ("M", style_fg(theme, "text.feedback.info")),
                FileChangeStatus::Deleted => ("D", style_fg(theme, "diff.text.removed")),
            };
            lines.push(Line::from(vec![
                Span::styled(format!("{status} "), status_style),
                Span::styled(file.path.clone(), style_fg(theme, "text.base")),
                Span::styled(
                    format!(" +{}", file.added_lines),
                    style_fg(theme, "diff.text.added"),
                ),
                Span::styled(
                    format!(" -{}", file.removed_lines),
                    style_fg(theme, "diff.text.removed"),
                ),
            ]));
        }
    }

    let bottom_height = 1.min(inner.height);
    let top_height = inner.height.saturating_sub(bottom_height);
    let top = Rect::new(inner.x, inner.y, inner.width, top_height);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), top);
    if bottom_height > 0 {
        let cwd = state
            .host
            .as_ref()
            .map(|host| host.cwd.as_str())
            .unwrap_or("~");
        let bottom = Rect::new(inner.x, inner.y + top_height, inner.width, 1);
        frame.render_widget(
            Paragraph::new(Span::styled(cwd.to_owned(), style_fg(theme, "text.muted"))),
            bottom,
        );
    }
}

fn context_sidebar_lines(context: &ContextView, theme: &ThemeRenderer) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    match context.source {
        UsageSource::Reported => {
            lines.push(Line::from(Span::styled(
                format!("{} tokens", context.tokens),
                style_fg(theme, "text.muted"),
            )));
            let mut percent_style = style_fg(theme, "text.muted");
            if let Some(percent) = context.used_percent {
                if percent >= 95.0 {
                    percent_style = style_fg(theme, "text.feedback.error");
                } else if percent >= 80.0 {
                    percent_style = style_fg(theme, "text.feedback.warning");
                }
                lines.push(Line::from(Span::styled(
                    format!("{percent:.1}% used"),
                    percent_style,
                )));
            }
            if let Some(cached) = context.cached_tokens {
                lines.push(Line::from(Span::styled(
                    format!("{cached} cached"),
                    style_fg(theme, "text.muted"),
                )));
            }
            if let Some(cost) = context.cost_usd {
                lines.push(Line::from(Span::styled(
                    format!("${cost:.2} spent"),
                    style_fg(theme, "text.muted"),
                )));
            }
        }
        UsageSource::Estimated => {
            lines.push(Line::from(Span::styled(
                format!("≈ {} tokens (est.)", context.tokens),
                style_fg(theme, "text.muted"),
            )));
        }
    }
    lines
}

fn compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.0}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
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
