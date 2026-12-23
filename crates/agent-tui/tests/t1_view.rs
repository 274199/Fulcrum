use agent_protocol::{
    AssistantFinishReason, CompletionStatus, ContextView, FileChangeStatus, FileChangeView,
    HostEvent, HostInfo, MessageId, PROTOCOL_VERSION, SessionId, SessionTitleStatus,
    SessionTitleView, TodoItem, TodoStatus, ToolCallId, ToolName, ToolResultBody, ToolResultView,
    ToolRunStatus, ToolStats, TurnId, UsageSource,
};
use agent_tui::UiState;
use agent_tui::layout::LayoutOptions;
use agent_tui::testing::ScriptedHarness;
use agent_tui::theme::{ColorCapability, ThemeFile, ThemeRenderer, ThemeVariant};
use agent_tui::view::{render_app_buffer, render_app_snapshot};
use ratatui::style::Color;
use std::fs;
use std::path::Path;

const BREAKPOINTS: &[(u16, u16)] = &[
    (60, 16),
    (80, 24),
    (86, 24),
    (100, 30),
    (107, 30),
    (108, 30),
    (120, 40),
    (200, 60),
];

fn renderer(variant: ThemeVariant, capability: ColorCapability) -> ThemeRenderer {
    let file = ThemeFile::builtin_opencode().expect("builtin theme");
    ThemeRenderer::new(file.resolve(variant).expect("theme resolves"), capability)
}

fn host_ready() -> HostEvent {
    HostEvent::HostReady {
        host: HostInfo {
            version: "0.1.0".to_owned(),
            protocol_version: PROTOCOL_VERSION,
            cwd: "~/code/fulcrum".to_owned(),
            model: "deepseek-v4.1-flash-1214".to_owned(),
            context_window: 1_048_576,
        },
    }
}

fn sample_home_state() -> UiState {
    let mut harness = ScriptedHarness::new();
    harness.apply_event(host_ready()).expect("host ready");
    harness.state
}

fn sample_session_state() -> UiState {
    let mut harness = ScriptedHarness::new();
    let session_id = SessionId::new("session-1");
    let turn_id = TurnId::new("turn-1");
    let message_id = MessageId::new("turn-1-m1");
    let events = vec![
        host_ready(),
        HostEvent::SessionTitleUpdated {
            title: SessionTitleView {
                text: Some("Add project notes".to_owned()),
                status: SessionTitleStatus::Ready,
            },
        },
        HostEvent::TurnStarted {
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
        },
        HostEvent::AssistantStarted {
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
            message_id: message_id.clone(),
        },
        HostEvent::AssistantDelta {
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
            message_id: message_id.clone(),
            delta: "我先检查项目结构。".to_owned(),
        },
        HostEvent::ToolCallStarted {
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
            tool_call_id: ToolCallId::new("call-shell-1"),
            tool_name: ToolName::Shell,
            summary: "$ cargo test".to_owned(),
        },
        HostEvent::ToolFinished {
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
            result: ToolResultView {
                tool_call_id: ToolCallId::new("call-shell-1"),
                tool_name: ToolName::Shell,
                status: ToolRunStatus::Success,
                duration_ms: 230,
                summary: "12 tests passed".to_owned(),
                stats: ToolStats::default(),
                body: ToolResultBody::Shell {
                    exit_code: Some(0),
                    output: "12 tests passed\n".to_owned(),
                    timed_out: false,
                    truncated: false,
                    wall_time_seconds: 0.23,
                },
                error: None,
            },
        },
        HostEvent::ContextUpdated {
            context: ContextView {
                tokens: 42_000,
                used_percent: Some(33.0),
                source: UsageSource::Reported,
                context_window: 1_048_576,
                cached_tokens: Some(40_000),
                cost_usd: Some(0.12),
            },
        },
        HostEvent::TodoUpdated {
            items: vec![
                TodoItem {
                    text: "理解现有结构".to_owned(),
                    status: TodoStatus::Completed,
                },
                TodoItem {
                    text: "设计实现方案".to_owned(),
                    status: TodoStatus::InProgress,
                },
                TodoItem {
                    text: "实现功能".to_owned(),
                    status: TodoStatus::Pending,
                },
            ],
        },
        HostEvent::FileChangesUpdated {
            files: vec![
                FileChangeView {
                    path: "src/main.rs".to_owned(),
                    status: FileChangeStatus::Modified,
                    added_lines: 12,
                    removed_lines: 4,
                },
                FileChangeView {
                    path: "src/feature.rs".to_owned(),
                    status: FileChangeStatus::Added,
                    added_lines: 80,
                    removed_lines: 0,
                },
            ],
        },
        HostEvent::AssistantFinished {
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
            message_id,
            reason: AssistantFinishReason::Completed,
            duration_ms: 12_300,
            tokens_per_second: Some(80.0),
        },
        HostEvent::Completed {
            session_id,
            turn_id,
            status: CompletionStatus::Completed,
        },
    ];
    harness
        .state
        .record_user_message("请为项目增加说明并运行测试");
    for event in events {
        harness.apply_event(event).expect("sample event");
    }
    harness.state
}

fn assert_snapshot(name: &str, actual: &str) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("snapshots");
    let path = dir.join(format!("{name}.snap"));
    if std::env::var_os("UPDATE_T1_SNAPSHOTS").is_some() {
        fs::create_dir_all(&dir).expect("snapshot dir");
        fs::write(&path, actual).expect("write snapshot");
        return;
    }
    let expected = fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "missing snapshot {}: {error}\nactual:\n{actual}",
            path.display()
        )
    });
    assert_eq!(
        actual,
        expected.trim_end_matches('\n'),
        "snapshot {name} mismatch"
    );
}

#[test]
fn home_and_session_snapshots_cover_all_breakpoints() {
    let dark = renderer(ThemeVariant::Dark, ColorCapability::TrueColor);
    let options = LayoutOptions::default();

    let home = render_app_snapshot(&sample_home_state(), &dark, 80, 24, &options);
    assert_snapshot("t1_home_80x24", &home);

    let session_state = sample_session_state();
    for &(width, height) in BREAKPOINTS {
        let snapshot = render_app_snapshot(&session_state, &dark, width, height, &options);
        let name = format!("t1_session_{width}x{height}");
        assert_snapshot(&name, &snapshot);
        let lines: Vec<&str> = snapshot.lines().collect();
        assert!(lines.len() <= usize::from(height), "{name}");
        for line in &lines {
            assert!(
                line.chars().count() <= usize::from(width),
                "{name}: line too wide: {line:?}"
            );
        }
        assert!(!snapshot.trim().is_empty(), "{name}");
        assert!(snapshot.contains('❯'), "{name}");
        if width >= 108 {
            assert!(snapshot.contains("Context"), "{name}");
            assert!(snapshot.contains("Todo"), "{name}");
            assert!(snapshot.contains("Modified Files"), "{name}");
            assert!(snapshot.contains("Add project notes"), "{name}");
        }
    }
}

#[test]
fn light_and_dark_and_color_capabilities_render_consistently() {
    let state = sample_session_state();
    let options = LayoutOptions::default();

    let dark_renderer = renderer(ThemeVariant::Dark, ColorCapability::TrueColor);
    let light_renderer = renderer(ThemeVariant::Light, ColorCapability::TrueColor);
    let dark_buffer = render_app_buffer(&state, &dark_renderer, 120, 40, &options);
    let light_buffer = render_app_buffer(&state, &light_renderer, 120, 40, &options);
    let dark_colors = buffer_colors(&dark_buffer);
    let light_colors = buffer_colors(&light_buffer);
    assert!(dark_colors.contains(&Color::Rgb(0xff, 0xff, 0xff)));
    assert!(dark_colors.contains(&Color::Rgb(0x08, 0x08, 0x08)));
    assert!(light_colors.contains(&Color::Rgb(0x10, 0x10, 0x10)));
    assert!(light_colors.contains(&Color::Rgb(0xff, 0xff, 0xff)));
    assert_ne!(dark_colors, light_colors);

    let ansi256 = renderer(ThemeVariant::Dark, ColorCapability::Ansi256);
    let ansi256_buffer = render_app_buffer(&state, &ansi256, 120, 40, &options);
    let ansi256_colors = buffer_colors(&ansi256_buffer);
    assert!(
        !ansi256_colors
            .iter()
            .any(|color| matches!(color, Color::Rgb(..))),
        "256-color output must not contain RGB: {ansi256_colors:?}"
    );
    assert!(
        ansi256_colors
            .iter()
            .any(|color| matches!(color, Color::Indexed(_)))
    );

    let ansi16 = renderer(ThemeVariant::Dark, ColorCapability::Ansi16);
    let ansi16_buffer = render_app_buffer(&state, &ansi16, 120, 40, &options);
    let ansi16_colors = buffer_colors(&ansi16_buffer);
    assert!(
        !ansi16_colors
            .iter()
            .any(|color| matches!(color, Color::Rgb(..) | Color::Indexed(_))),
        "16-color output must use only ANSI colors: {ansi16_colors:?}"
    );

    let no_color = renderer(ThemeVariant::Dark, ColorCapability::NoColor);
    let no_color_buffer = render_app_buffer(&state, &no_color, 120, 40, &options);
    let no_color_colors = buffer_colors(&no_color_buffer);
    assert_eq!(no_color_colors, vec![Color::Reset]);
    assert!(render_app_snapshot(&state, &no_color, 120, 40, &options).contains("Context"));
}

#[test]
fn context_thresholds_select_warning_and_error_tokens() {
    let options = LayoutOptions::default();
    let dark = renderer(ThemeVariant::Dark, ColorCapability::TrueColor);
    for (percent, expected, absent) in [
        (33.0, None, Some(Color::Rgb(0xf5, 0xa7, 0x42))),
        (85.0, Some(Color::Rgb(0xf5, 0xa7, 0x42)), None),
        (96.0, Some(Color::Rgb(0xef, 0x6c, 0x6c)), None),
    ] {
        let mut state = UiState::new();
        state.host = Some(HostInfo {
            version: "0.1.0".to_owned(),
            protocol_version: PROTOCOL_VERSION,
            cwd: "~/code/fulcrum".to_owned(),
            model: "test-model".to_owned(),
            context_window: 128_000,
        });
        state.screen = agent_tui::Screen::Session;
        state.context = Some(ContextView {
            tokens: 100,
            used_percent: Some(percent),
            source: UsageSource::Reported,
            context_window: 128_000,
            cached_tokens: None,
            cost_usd: None,
        });
        let buffer = render_app_buffer(&state, &dark, 120, 40, &options);
        let colors = buffer_colors(&buffer);
        if let Some(expected) = expected {
            assert!(
                colors.contains(&expected),
                "{percent}% missing {expected:?}"
            );
        }
        if let Some(absent) = absent {
            assert!(
                !colors.contains(&absent),
                "{percent}% should not use warning"
            );
        }
    }
}

#[test]
fn too_small_layout_renders_resize_hint() {
    let dark = renderer(ThemeVariant::Dark, ColorCapability::TrueColor);
    let snapshot = render_app_snapshot(
        &sample_session_state(),
        &dark,
        50,
        10,
        &LayoutOptions::default(),
    );
    assert!(snapshot.contains("Terminal too small"));
    assert!(snapshot.contains("60×16"));
}

#[test]
fn resize_changes_layout_and_sidebar_visibility() {
    let dark = renderer(ThemeVariant::Dark, ColorCapability::TrueColor);
    let state = sample_session_state();
    let wide = render_app_snapshot(&state, &dark, 120, 40, &LayoutOptions::default());
    let narrow = render_app_snapshot(&state, &dark, 80, 24, &LayoutOptions::default());
    assert!(wide.contains("Context"));
    assert!(!narrow.contains("Context"));
    assert_ne!(wide, narrow);
}

#[test]
fn view_source_does_not_hardcode_colors() {
    let source = include_str!("../src/view.rs");
    assert!(
        !source.contains("Color::"),
        "TUI components must take colors from semantic theme tokens"
    );
}

fn buffer_colors(buffer: &ratatui::buffer::Buffer) -> Vec<Color> {
    let mut colors = Vec::new();
    for cell in buffer.content() {
        for color in [cell.fg, cell.bg] {
            if !colors.contains(&color) {
                colors.push(color);
            }
        }
    }
    colors
}
