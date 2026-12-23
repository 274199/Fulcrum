//! T2 real-Host scenario: TuiApp key handling + protocol reduction over a real Host actor.
//!
//! The model endpoint is a local wiremock server; this exercises the actual Host turn, steer,
//! queue and interrupt semantics without needing a real model key in the default test run.

use agent_protocol::{CompletionStatus, HostCommand, HostEvent, RequestId, SubmitMode};
use agent_tui::{SystemClock, TranscriptEntry, TuiApp};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use fulcrum_host::config::{AgentConfig, RuntimeConfig, ToolsConfig};
use fulcrum_host::host::{HostHandle, HostSettings, spawn_host};
use fulcrum_host::model::{ModelClient, ModelClientOptions, ModelTimeouts, RetryPolicy};
use fulcrum_host::redact::SecretString;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ENDPOINT: &str = "/v1/chat/completions";
const EVENT_TIMEOUT: Duration = Duration::from_secs(10);

fn tools_config() -> ToolsConfig {
    ToolsConfig {
        search_limit: 100,
        search_timeout_seconds: 30,
        read_max_lines: 2_000,
        read_max_bytes: 51_200,
        read_max_line_chars: 2_000,
    }
}

fn runtime_config() -> RuntimeConfig {
    RuntimeConfig {
        bash_path: String::new(),
        default_timeout_seconds: 10,
        max_timeout_seconds: 20,
        max_capture_bytes: 1_048_576,
        max_model_output_bytes: 65_536,
    }
}

fn settings(server: &MockServer, root: &Path, max_iterations: u32) -> HostSettings {
    let client = ModelClient::new(
        &format!("{}/v1", server.uri()),
        SecretString::new("sk-tui-test-secret"),
        "test-model",
        ModelClientOptions {
            timeouts: ModelTimeouts {
                connect: Duration::from_secs(2),
                idle: Duration::from_secs(10),
            },
            retry: RetryPolicy {
                max_retries: 0,
                base_delay: Duration::from_millis(1),
            },
        },
    )
    .expect("model client");

    HostSettings {
        project_root: root.to_path_buf(),
        version: "0.1.0-test".to_owned(),
        model_name: "test-model".to_owned(),
        context_window: 128_000,
        model_client: Arc::new(client),
        agent: AgentConfig { max_iterations },
        runtime: runtime_config(),
        tools: tools_config(),
    }
}

fn text_sse(text: &str) -> String {
    let chunks = [
        json!({"choices": [{"index": 0, "delta": {"content": text}, "finish_reason": null}]}),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
        json!({"choices": [], "usage": {
            "prompt_tokens": 12,
            "completion_tokens": 3,
            "total_tokens": 15
        }}),
    ];
    let mut body = String::new();
    for chunk in chunks {
        body.push_str(&format!("data: {chunk}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    body
}

fn sse_response(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(body)
}

async fn mount_script(server: &MockServer, responses: Vec<(String, Duration)>) {
    for (index, (body, delay)) in responses.into_iter().enumerate() {
        Mock::given(method("POST"))
            .and(path(ENDPOINT))
            .respond_with(sse_response(body).set_delay(delay))
            .up_to_n_times(1)
            .with_priority((index + 1) as u8)
            .mount(server)
            .await;
    }
}

async fn wait_for_requests(server: &MockServer, expected: usize) {
    let deadline = Instant::now() + EVENT_TIMEOUT;
    loop {
        let received = server
            .received_requests()
            .await
            .map(|requests| requests.len())
            .unwrap_or(0);
        if received >= expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {expected} model requests; received {received}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn request_bodies(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .expect("received requests")
        .into_iter()
        .map(|request| serde_json::from_slice(&request.body).expect("request JSON"))
        .collect()
}

fn user_messages(body: &Value) -> Vec<&str> {
    body["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter(|message| message["role"] == "user")
        .filter_map(|message| message["content"].as_str())
        .collect()
}

fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

fn type_text(app: &mut TuiApp, text: &str) {
    for character in text.chars() {
        let commands = app.handle_key(
            key(KeyCode::Char(character), KeyModifiers::NONE),
            Instant::now(),
        );
        assert!(commands.is_empty(), "typing must not emit commands");
    }
}

fn press_enter(app: &mut TuiApp) -> Vec<HostCommand> {
    app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE), Instant::now())
}

fn press_escape(app: &mut TuiApp) -> Vec<HostCommand> {
    app.handle_key(key(KeyCode::Esc, KeyModifiers::NONE), Instant::now())
}

async fn start_app(settings: HostSettings) -> (HostHandle, TuiApp) {
    let mut host = spawn_host(settings);
    let ready = tokio::time::timeout(EVENT_TIMEOUT, host.recv())
        .await
        .expect("host ready timeout")
        .expect("host ready event");
    assert!(matches!(ready, HostEvent::HostReady { .. }));
    let mut app = TuiApp::new();
    app.apply_event(ready, Instant::now(), &SystemClock)
        .expect("host ready reduction");
    (host, app)
}

async fn send_command(host: &HostHandle, command: HostCommand) {
    host.send(command).await.expect("send host command");
}

async fn pump_until(
    host: &mut HostHandle,
    app: &mut TuiApp,
    seen: &mut Vec<HostEvent>,
    predicate: impl Fn(&HostEvent) -> bool,
) -> HostEvent {
    let deadline = Instant::now() + EVENT_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for event; seen {seen:?}"
        );
        let event = tokio::time::timeout(remaining, host.recv())
            .await
            .expect("timed out waiting for host event")
            .expect("host closed before expected event");
        let matched = predicate(&event);
        app.apply_event(event.clone(), Instant::now(), &SystemClock)
            .expect("reduce host event");
        seen.push(event.clone());
        if matched {
            return event;
        }
    }
}

fn assistant_texts(app: &TuiApp) -> Vec<&str> {
    app.state
        .transcript
        .iter()
        .filter_map(|entry| match entry {
            TranscriptEntry::Assistant { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn user_texts(app: &TuiApp) -> Vec<&str> {
    app.state
        .transcript
        .iter()
        .filter_map(|entry| match entry {
            TranscriptEntry::User { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn tui_streams_steers_queues_and_completes_through_real_host() {
    let server = MockServer::start().await;
    mount_script(
        &server,
        vec![
            (text_sse("streamed draft"), Duration::from_millis(1_500)),
            (text_sse("steered answer"), Duration::from_millis(0)),
            (text_sse("queued answer"), Duration::from_millis(0)),
        ],
    )
    .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    std::fs::create_dir_all(&root).expect("create project");
    let (mut host, mut app) = start_app(settings(&server, &root, 4)).await;
    let mut seen = Vec::new();

    type_text(&mut app, "first prompt");
    let command = press_enter(&mut app);
    assert_eq!(command.len(), 1, "submit must emit one command");
    send_command(&host, command[0].clone()).await;
    assert_eq!(app.prompt_text(), "");

    pump_until(&mut host, &mut app, &mut seen, |event| {
        matches!(event, HostEvent::TurnStarted { .. })
    })
    .await;
    wait_for_requests(&server, 1).await;

    // Running turn: Enter steers without waiting for completion.
    type_text(&mut app, "steer instruction");
    let command = press_enter(&mut app);
    let steer_request = match &command[..] {
        [
            HostCommand::SubmitInput {
                request_id,
                text,
                mode: SubmitMode::SendOrSteer,
            },
        ] => {
            assert_eq!(text, "steer instruction");
            request_id.clone()
        }
        other => panic!("unexpected steer command: {other:?}"),
    };
    send_command(&host, command[0].clone()).await;
    pump_until(&mut host, &mut app, &mut seen, |event| {
        matches!(
            event,
            HostEvent::InputAccepted { request_id, .. } if *request_id == steer_request
        )
    })
    .await;
    assert!(user_texts(&app).contains(&"steer instruction"));

    // Running turn: Ctrl+X then Enter queues the next prompt.
    type_text(&mut app, "queued prompt");
    assert!(
        app.handle_key(
            key(KeyCode::Char('x'), KeyModifiers::CONTROL),
            Instant::now()
        )
        .is_empty()
    );
    assert!(app.leader_pending(Instant::now()));
    let command = press_enter(&mut app);
    let queue_request = match &command[..] {
        [
            HostCommand::SubmitInput {
                request_id,
                text,
                mode: SubmitMode::Queue,
            },
        ] => {
            assert_eq!(text, "queued prompt");
            request_id.clone()
        }
        other => panic!("unexpected queue command: {other:?}"),
    };
    send_command(&host, command[0].clone()).await;
    pump_until(
        &mut host,
        &mut app,
        &mut seen,
        |event| matches!(event, HostEvent::QueuedInputsUpdated { items } if items.len() == 1),
    )
    .await;
    assert_eq!(app.state.queue.len(), 1);

    let mut completed = seen
        .iter()
        .filter(|event| matches!(event, HostEvent::Completed { .. }))
        .count();
    while completed < 2 {
        let event = pump_until(&mut host, &mut app, &mut seen, |event| {
            matches!(event, HostEvent::Completed { .. })
        })
        .await;
        assert!(matches!(
            event,
            HostEvent::Completed {
                status: CompletionStatus::Completed,
                ..
            }
        ));
        completed += 1;
    }

    assert_eq!(
        user_texts(&app),
        vec!["first prompt", "steer instruction", "queued prompt"]
    );
    assert_eq!(
        assistant_texts(&app),
        vec!["streamed draft", "steered answer", "queued answer"]
    );
    assert!(app.state.queue.is_empty());
    assert!(app.state.active_turn.is_none());
    assert!(
        seen.iter().any(|event| matches!(
            event,
            HostEvent::InputAccepted { request_id, mode: SubmitMode::Queue } if *request_id == queue_request
        )),
        "queued input must be accepted when its turn starts"
    );

    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 3);
    assert_eq!(user_messages(&bodies[0]), vec!["first prompt"]);
    assert_eq!(
        user_messages(&bodies[1]),
        vec!["first prompt", "steer instruction"]
    );
    assert_eq!(user_messages(&bodies[2]).last(), Some(&"queued prompt"));

    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn tui_escape_interrupts_running_turn_and_preserves_queue_through_real_host() {
    let server = MockServer::start().await;
    mount_script(
        &server,
        vec![
            (text_sse("should be cancelled"), Duration::from_secs(5)),
            (text_sse("after interrupt answer"), Duration::from_millis(0)),
        ],
    )
    .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    std::fs::create_dir_all(&root).expect("create project");
    let (mut host, mut app) = start_app(settings(&server, &root, 4)).await;
    let mut seen = Vec::new();

    type_text(&mut app, "long task");
    let command = press_enter(&mut app);
    send_command(&host, command[0].clone()).await;
    pump_until(&mut host, &mut app, &mut seen, |event| {
        matches!(event, HostEvent::TurnStarted { .. })
    })
    .await;
    assert!(app.state.active_turn.is_some());
    wait_for_requests(&server, 1).await;

    type_text(&mut app, "after interrupt");
    assert!(
        app.handle_key(
            key(KeyCode::Char('x'), KeyModifiers::CONTROL),
            Instant::now()
        )
        .is_empty()
    );
    let command = press_enter(&mut app);
    assert!(matches!(
        command.as_slice(),
        [HostCommand::SubmitInput {
            mode: SubmitMode::Queue,
            ..
        }]
    ));
    send_command(&host, command[0].clone()).await;
    pump_until(
        &mut host,
        &mut app,
        &mut seen,
        |event| matches!(event, HostEvent::QueuedInputsUpdated { items } if items.len() == 1),
    )
    .await;

    let interrupt_started = Instant::now();
    let command = press_escape(&mut app);
    let interrupt_request = match &command[..] {
        [HostCommand::Interrupt { request_id }] => request_id.clone(),
        other => panic!("unexpected interrupt command: {other:?}"),
    };
    assert_eq!(interrupt_request, RequestId::new("tui-req-3"));
    send_command(&host, command[0].clone()).await;

    let cancelled = pump_until(&mut host, &mut app, &mut seen, |event| {
        matches!(event, HostEvent::Completed { .. })
    })
    .await;
    assert!(
        interrupt_started.elapsed() < Duration::from_secs(3),
        "interrupt cancellation took too long"
    );
    assert!(matches!(
        cancelled,
        HostEvent::Completed {
            status: CompletionStatus::Cancelled,
            ..
        }
    ));

    let completed = pump_until(&mut host, &mut app, &mut seen, |event| {
        matches!(event, HostEvent::Completed { .. })
    })
    .await;
    assert!(matches!(
        completed,
        HostEvent::Completed {
            status: CompletionStatus::Completed,
            ..
        }
    ));

    assert_eq!(user_texts(&app), vec!["long task", "after interrupt"]);
    assert_eq!(assistant_texts(&app), vec!["after interrupt answer"]);
    assert!(app.state.queue.is_empty());
    assert!(app.state.active_turn.is_none());
    assert!(matches!(
        seen.iter().find(|event| matches!(event, HostEvent::QueuedInputsUpdated { items } if items.len() == 1)),
        Some(HostEvent::QueuedInputsUpdated { items }) if items[0].text == "after interrupt"
    ));

    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 2);
    assert_eq!(
        user_messages(&bodies[1]).last(),
        Some(&"after interrupt"),
        "queued input must survive interrupt and start the next turn"
    );

    assert!(host.shutdown().await.is_ok());
}
