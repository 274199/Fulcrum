use agent_protocol::{
    AssistantFinishReason, CompletionStatus, HostCommand, HostEvent, HostInfo, MessageId,
    PROTOCOL_VERSION, QueuedInputView, RequestId, SessionId, SubmitMode, TurnId,
};
use agent_tui::layout::LayoutOptions;
use agent_tui::theme::{ColorCapability, ThemeFile, ThemeRenderer, ThemeVariant};
use agent_tui::view::{
    ViewContext, render_app_snapshot, render_app_snapshot_with_context, spinner_glyph,
};
use agent_tui::{Clock, LEADER_TIMEOUT, ManualClock, TuiApp};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

fn char_key(character: char) -> KeyEvent {
    key(KeyCode::Char(character), KeyModifiers::NONE)
}

fn host_ready() -> HostEvent {
    HostEvent::HostReady {
        host: HostInfo {
            version: "0.1.0".to_owned(),
            protocol_version: PROTOCOL_VERSION,
            cwd: "~/code/fulcrum".to_owned(),
            model: "test-model".to_owned(),
            context_window: 128_000,
        },
    }
}

fn type_text(app: &mut TuiApp, text: &str, now: Instant) {
    for character in text.chars() {
        let commands = app.handle_key(char_key(character), now);
        assert!(commands.is_empty());
    }
}

fn dark_truecolor() -> ThemeRenderer {
    let file = ThemeFile::builtin_opencode().expect("theme");
    ThemeRenderer::new(
        file.resolve(ThemeVariant::Dark).expect("dark"),
        ColorCapability::TrueColor,
    )
}

#[test]
fn basic_input_empty_submit_and_local_user_message() {
    let clock = ManualClock::new();
    let now = clock.now();
    let mut app = TuiApp::new();
    assert!(
        app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE), now)
            .is_empty()
    );
    type_text(&mut app, "   ", now);
    assert!(
        app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE), now)
            .is_empty()
    );
    assert_eq!(app.prompt_text(), "   ");

    app.prompt.clear();
    type_text(&mut app, "hello", now);
    assert_eq!(app.prompt_text(), "hello");
    let commands = app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE), now);
    assert_eq!(
        commands,
        vec![HostCommand::SubmitInput {
            request_id: RequestId::new("tui-req-1"),
            text: "hello".to_owned(),
            mode: SubmitMode::SendOrSteer,
        }]
    );
    assert_eq!(app.prompt_text(), "");
    assert!(app.state.transcript.is_empty());

    app.apply_event(host_ready(), now, &clock).expect("ready");
    let acknowledged = HostEvent::InputAccepted {
        request_id: RequestId::new("tui-req-1"),
        mode: SubmitMode::SendOrSteer,
    };
    app.apply_event(acknowledged, now, &clock)
        .expect("accepted");
    assert_eq!(app.state.transcript.len(), 1);
    match &app.state.transcript[0] {
        agent_tui::TranscriptEntry::User { text } => assert_eq!(text, "hello"),
        other => panic!("unexpected transcript entry: {other:?}"),
    }
}

#[test]
fn prompt_editing_and_running_input_are_preserved() {
    let clock = ManualClock::new();
    let now = clock.now();
    let mut app = TuiApp::new();
    app.apply_event(host_ready(), now, &clock).expect("ready");

    type_text(&mut app, "abc", now);
    app.handle_key(key(KeyCode::Backspace, KeyModifiers::NONE), now);
    app.handle_key(key(KeyCode::Left, KeyModifiers::NONE), now);
    app.handle_key(char_key('X'), now);
    assert_eq!(app.prompt_text(), "aXb");
    app.handle_key(key(KeyCode::Home, KeyModifiers::NONE), now);
    app.handle_key(key(KeyCode::Delete, KeyModifiers::NONE), now);
    assert_eq!(app.prompt_text(), "Xb");
    app.handle_key(key(KeyCode::End, KeyModifiers::NONE), now);
    type_text(&mut app, "c", now);
    assert_eq!(app.prompt_text(), "Xbc");
    app.prompt.clear();

    let session_id = SessionId::new("session-1");
    let turn_id = TurnId::new("turn-1");
    app.apply_event(
        HostEvent::TurnStarted {
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
        },
        now,
        &clock,
    )
    .expect("turn started");
    type_text(&mut app, "steer", now);
    assert_eq!(app.prompt_text(), "steer");
    let commands = app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE), now);
    assert_eq!(
        commands,
        vec![HostCommand::SubmitInput {
            request_id: RequestId::new("tui-req-1"),
            text: "steer".to_owned(),
            mode: SubmitMode::SendOrSteer,
        }]
    );
    assert_eq!(app.prompt_text(), "");

    type_text(&mut app, "still editable", now);
    assert_eq!(app.prompt_text(), "still editable");
    let interrupt = app.handle_key(key(KeyCode::Esc, KeyModifiers::NONE), now);
    assert_eq!(
        interrupt,
        vec![HostCommand::Interrupt {
            request_id: RequestId::new("tui-req-2"),
        }]
    );
    assert_eq!(app.prompt_text(), "still editable");

    app.apply_event(
        HostEvent::Completed {
            session_id,
            turn_id,
            status: CompletionStatus::Cancelled,
        },
        now,
        &clock,
    )
    .expect("completed");
    assert!(app.state.active_turn.is_none());
    let idle_escape = app.handle_key(key(KeyCode::Esc, KeyModifiers::NONE), now);
    assert!(idle_escape.is_empty());
    assert_eq!(app.prompt_text(), "");
}

#[test]
fn leader_queue_requires_running_turn_and_keeps_input_until_accepted() {
    let clock = ManualClock::new();
    let now = clock.now();
    let mut app = TuiApp::new();
    app.apply_event(host_ready(), now, &clock).expect("ready");
    let session_id = SessionId::new("session-1");
    let turn_id = TurnId::new("turn-1");
    app.apply_event(
        HostEvent::TurnStarted {
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
        },
        now,
        &clock,
    )
    .expect("turn started");

    type_text(&mut app, "queued", now);
    assert!(
        app.handle_key(key(KeyCode::Char('x'), KeyModifiers::CONTROL), now)
            .is_empty()
    );
    assert!(app.leader_pending(now));
    let commands = app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE), now);
    assert_eq!(
        commands,
        vec![HostCommand::SubmitInput {
            request_id: RequestId::new("tui-req-1"),
            text: "queued".to_owned(),
            mode: SubmitMode::Queue,
        }]
    );
    assert!(!app.leader_pending(now));
    assert_eq!(app.prompt_text(), "");
    assert!(app.state.transcript.is_empty());

    app.apply_event(
        HostEvent::QueuedInputsUpdated {
            items: vec![QueuedInputView {
                request_id: RequestId::new("tui-req-1"),
                text: "queued".to_owned(),
            }],
        },
        now,
        &clock,
    )
    .expect("queue update");
    assert_eq!(app.state.queue.len(), 1);
    assert!(app.state.transcript.is_empty());

    app.apply_event(
        HostEvent::InputAccepted {
            request_id: RequestId::new("tui-req-1"),
            mode: SubmitMode::Queue,
        },
        now,
        &clock,
    )
    .expect("queue accepted");
    assert_eq!(app.state.transcript.len(), 1);

    // Leader + Enter while idle does not emit a queue command.
    app.apply_event(
        HostEvent::Completed {
            session_id,
            turn_id,
            status: CompletionStatus::Completed,
        },
        now,
        &clock,
    )
    .expect("completed");
    type_text(&mut app, "idle", now);
    app.handle_key(key(KeyCode::Char('x'), KeyModifiers::CONTROL), now);
    assert!(
        app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE), now)
            .is_empty()
    );
    assert_eq!(app.prompt_text(), "idle");
}

#[test]
fn leader_timeout_and_shutdown_and_control_c_clear() {
    let clock = ManualClock::new();
    let now = clock.now();
    let mut app = TuiApp::new();
    app.apply_event(host_ready(), now, &clock).expect("ready");
    type_text(&mut app, "send", now);
    app.handle_key(key(KeyCode::Char('x'), KeyModifiers::CONTROL), now);
    assert!(app.leader_pending(now));
    let later = now + LEADER_TIMEOUT + Duration::from_millis(1);
    assert!(app.refresh_leader(later));
    assert!(!app.leader_pending(later));
    let commands = app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE), later);
    assert_eq!(
        commands,
        vec![HostCommand::SubmitInput {
            request_id: RequestId::new("tui-req-1"),
            text: "send".to_owned(),
            mode: SubmitMode::SendOrSteer,
        }]
    );

    type_text(&mut app, "quit", later);
    app.handle_key(key(KeyCode::Char('x'), KeyModifiers::CONTROL), later);
    let commands = app.handle_key(char_key('q'), later);
    assert_eq!(commands, vec![HostCommand::Shutdown]);
    assert!(app.should_quit);

    type_text(&mut app, "stale", later);
    app.handle_key(key(KeyCode::Char('x'), KeyModifiers::CONTROL), later);
    assert!(
        app.handle_key(key(KeyCode::Char('c'), KeyModifiers::CONTROL), later)
            .is_empty()
    );
    assert!(!app.leader_pending(later));
    assert_eq!(app.prompt_text(), "");

    type_text(&mut app, "draft", later);
    assert!(
        app.handle_key(key(KeyCode::Char('c'), KeyModifiers::CONTROL), later)
            .is_empty()
    );
    assert_eq!(app.prompt_text(), "");
}

#[test]
fn queued_input_is_not_lost_across_turn_completion_race() {
    let clock = ManualClock::new();
    let now = clock.now();
    let mut app = TuiApp::new();
    app.apply_event(host_ready(), now, &clock).expect("ready");
    let session_id = SessionId::new("session-1");
    let turn_id = TurnId::new("turn-1");
    app.apply_event(
        HostEvent::TurnStarted {
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
        },
        now,
        &clock,
    )
    .expect("turn started");

    type_text(&mut app, "later", now);
    app.handle_key(key(KeyCode::Char('x'), KeyModifiers::CONTROL), now);
    let commands = app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE), now);
    assert_eq!(commands.len(), 1);
    let request_id = match &commands[0] {
        HostCommand::SubmitInput {
            request_id,
            mode: SubmitMode::Queue,
            ..
        } => request_id.clone(),
        other => panic!("unexpected command: {other:?}"),
    };
    // Host reports the active turn completed before dequeuing the queued item.
    app.apply_event(
        HostEvent::Completed {
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
            status: CompletionStatus::Completed,
        },
        now,
        &clock,
    )
    .expect("completed");
    app.apply_event(
        HostEvent::QueuedInputsUpdated { items: vec![] },
        now,
        &clock,
    )
    .expect("dequeued");
    app.apply_event(
        HostEvent::InputAccepted {
            request_id,
            mode: SubmitMode::Queue,
        },
        now,
        &clock,
    )
    .expect("accepted after completion");
    let texts: Vec<_> = app
        .state
        .transcript
        .iter()
        .filter_map(|entry| match entry {
            agent_tui::TranscriptEntry::User { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["later"]);
}

#[test]
fn streaming_prompt_status_footer_and_leader_hint_render() {
    let clock = ManualClock::new();
    let start = clock.now();
    let mut app = TuiApp::new();
    app.apply_event(host_ready(), start, &clock).expect("ready");
    type_text(&mut app, "请执行任务", start);
    let _ = app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE), start);
    app.apply_event(
        HostEvent::InputAccepted {
            request_id: RequestId::new("tui-req-1"),
            mode: SubmitMode::SendOrSteer,
        },
        start,
        &clock,
    )
    .expect("accepted");
    let session_id = SessionId::new("session-1");
    let turn_id = TurnId::new("turn-1");
    app.apply_event(
        HostEvent::TurnStarted {
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
        },
        start,
        &clock,
    )
    .expect("turn started");
    let message_id = MessageId::new("turn-1-m1");
    app.apply_event(
        HostEvent::AssistantStarted {
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
            message_id: message_id.clone(),
        },
        start,
        &clock,
    )
    .expect("assistant started");
    app.apply_event(
        HostEvent::AssistantDelta {
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
            message_id: message_id.clone(),
            delta: "正在处理".to_owned(),
        },
        start,
        &clock,
    )
    .expect("delta");
    app.apply_event(
        HostEvent::QueuedInputsUpdated {
            items: vec![QueuedInputView {
                request_id: RequestId::new("tui-req-2"),
                text: "queued follow-up".to_owned(),
            }],
        },
        start,
        &clock,
    )
    .expect("queue");
    type_text(&mut app, "steer text", start);
    app.handle_key(key(KeyCode::Char('x'), KeyModifiers::CONTROL), start);
    let now = start + Duration::from_millis(1300);
    let context = ViewContext {
        prompt_text: app.prompt_text(),
        leader_pending: app.leader_pending(now),
        now: Some(now),
    };
    let snapshot = render_app_snapshot_with_context(
        &app.state,
        &dark_truecolor(),
        120,
        40,
        &LayoutOptions::default(),
        &context,
    );
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("snapshots")
        .join("t2_streaming_120x40.snap");
    if std::env::var_os("UPDATE_T2_SNAPSHOTS").is_some() {
        fs::create_dir_all(path.parent().unwrap()).expect("snapshot dir");
        fs::write(&path, &snapshot).expect("write snapshot");
    } else {
        let expected = fs::read_to_string(&path).expect("t2 snapshot");
        assert_eq!(snapshot, expected.trim_end_matches('\n'));
    }
    assert!(snapshot.contains("Working… 1.3s"));
    assert!(snapshot.contains("1 queued"));
    assert!(snapshot.contains("steer text"));
    assert!(snapshot.contains("Ctrl+X …"));
    assert!(snapshot.contains("正在处理") || snapshot.contains("正 在 处 理"));

    assert_eq!(spinner_glyph(Duration::from_millis(1300)), "⠸");

    // Complete the turn and verify the assistant footer includes duration and tps.
    app.apply_event(
        HostEvent::AssistantFinished {
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
            message_id,
            reason: AssistantFinishReason::Completed,
            duration_ms: 12_300,
            tokens_per_second: Some(80.0),
        },
        now,
        &clock,
    )
    .expect("finished");
    app.apply_event(
        HostEvent::Completed {
            session_id,
            turn_id,
            status: CompletionStatus::Completed,
        },
        now,
        &clock,
    )
    .expect("completed");
    let completed = render_app_snapshot_with_context(
        &app.state,
        &dark_truecolor(),
        120,
        40,
        &LayoutOptions::default(),
        &ViewContext {
            prompt_text: "",
            leader_pending: false,
            now: Some(now),
        },
    );
    assert!(completed.contains("agent · test-model · 12.3s · 80.0 tok/s"));
    // Keep the default-context renderer untouched for T1-style snapshots.
    let default_snapshot = render_app_snapshot(
        &app.state,
        &dark_truecolor(),
        120,
        40,
        &LayoutOptions::default(),
    );
    assert!(!default_snapshot.contains("Working…"));
}
