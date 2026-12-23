use agent_protocol::{
    ApprovalDecision, AssistantFinishReason, CompletionStatus, ErrorCategory, HostCommand,
    HostEvent, RequestId, SessionTitleStatus, SubmitMode, TodoItem, TodoStatus, ToolName,
    ToolResultBody, ToolRunStatus, TurnId, UsageSource,
};
use fulcrum_host::config::{AgentConfig, RuntimeConfig, ToolsConfig};
use fulcrum_host::host::{HostHandle, HostSettings, spawn_host};
use fulcrum_host::model::{ModelClient, ModelClientOptions, ModelTimeouts, RetryPolicy};
use fulcrum_host::prompt::SYSTEM_PROMPT;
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

fn settings(
    server: &MockServer,
    root: &Path,
    max_iterations: u32,
    context_window: u64,
) -> HostSettings {
    let client = ModelClient::new(
        &format!("{}/v1", server.uri()),
        SecretString::new("sk-test-secret-key"),
        "test-model",
        ModelClientOptions {
            timeouts: ModelTimeouts {
                connect: Duration::from_secs(2),
                idle: Duration::from_secs(2),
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
        context_window,
        model_client: Arc::new(client),
        agent: AgentConfig { max_iterations },
        runtime: runtime_config(),
        tools: tools_config(),
    }
}

async fn start_host(settings: HostSettings) -> HostHandle {
    let mut host = spawn_host(settings);
    let first = tokio::time::timeout(EVENT_TIMEOUT, host.recv())
        .await
        .expect("host ready timeout")
        .expect("host ready event");
    assert!(matches!(first, HostEvent::HostReady { .. }), "{first:?}");
    host
}

async fn submit(host: &HostHandle, text: &str) {
    host.send(HostCommand::SubmitInput {
        request_id: RequestId::from("req-1"),
        text: text.to_owned(),
        mode: SubmitMode::SendOrSteer,
    })
    .await
    .expect("submit input");
}

async fn wait_for(
    host: &mut HostHandle,
    events: &mut Vec<HostEvent>,
    predicate: impl Fn(&HostEvent) -> bool,
) -> HostEvent {
    let deadline = Instant::now() + EVENT_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for event; got {events:?}"
        );
        let event = tokio::time::timeout(remaining, host.recv())
            .await
            .expect("timed out waiting for event")
            .expect("host closed before expected event");
        let matched = predicate(&event);
        events.push(event.clone());
        if matched {
            return event;
        }
    }
}

async fn wait_for_completed(host: &mut HostHandle, events: &mut Vec<HostEvent>) -> HostEvent {
    wait_for(host, events, |event| {
        matches!(event, HostEvent::Completed { .. })
    })
    .await
}

#[tokio::test]
async fn queued_input_runs_after_the_active_turn() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(sse_response(text_sse("first", None)).set_delay(Duration::from_millis(250)))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(sse_response(text_sse("second", None)))
        .mount(&server)
        .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 4, 128_000)).await;
    submit(&host, "first prompt").await;
    let mut events = Vec::new();
    wait_for(&mut host, &mut events, |e| {
        matches!(e, HostEvent::TurnStarted { .. })
    })
    .await;
    host.send(HostCommand::SubmitInput {
        request_id: RequestId::from("req-queued"),
        text: "queued prompt".to_owned(),
        mode: SubmitMode::Queue,
    })
    .await
    .expect("queue input");
    wait_for(
        &mut host,
        &mut events,
        |e| matches!(e, HostEvent::QueuedInputsUpdated { items } if items.len() == 1),
    )
    .await;
    wait_for(&mut host, &mut events, |e| {
        matches!(e, HostEvent::Completed { .. })
    })
    .await;
    wait_for(&mut host, &mut events, |e| {
        matches!(e, HostEvent::Completed { .. })
    })
    .await;
    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 2);
    assert_eq!(
        bodies[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rfind(|m| m["role"] == "user")
            .unwrap()["content"],
        "queued prompt"
    );
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn steer_is_inserted_before_the_next_model_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(
            sse_response(text_sse("intermediate", None)).set_delay(Duration::from_millis(250)),
        )
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(sse_response(text_sse("final", None)))
        .mount(&server)
        .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 4, 128_000)).await;
    submit(&host, "original prompt").await;
    let mut events = Vec::new();
    wait_for(&mut host, &mut events, |e| {
        matches!(e, HostEvent::TurnStarted { .. })
    })
    .await;
    host.send(HostCommand::SubmitInput {
        request_id: RequestId::from("req-steer"),
        text: "steering instruction".to_owned(),
        mode: SubmitMode::SendOrSteer,
    })
    .await
    .expect("steer input");
    wait_for(&mut host, &mut events, |e| matches!(e, HostEvent::InputAccepted { request_id, .. } if request_id.as_str() == "req-steer")).await;
    wait_for_completed(&mut host, &mut events).await;
    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 2);
    let users: Vec<&str> = bodies[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .filter_map(|m| m["content"].as_str())
        .collect();
    assert_eq!(users, vec!["original prompt", "steering instruction"]);
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn retry_replays_only_the_last_user_turn() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(ResponseTemplate::new(500).set_body_string("temporary failure"))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(sse_response(text_sse("recovered", None)))
        .mount(&server)
        .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 4, 128_000)).await;
    submit(&host, "retry me").await;
    let mut events = Vec::new();
    wait_for_completed(&mut host, &mut events).await;
    host.send(HostCommand::Retry {
        request_id: RequestId::from("req-retry"),
        turn_id: None,
    })
    .await
    .expect("retry");
    wait_for_completed(&mut host, &mut events).await;
    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 2);
    let users: Vec<&str> = bodies[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .filter_map(|m| m["content"].as_str())
        .collect();
    assert_eq!(users, vec!["retry me"]);
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn steer_at_turn_completion_is_not_lost() {
    let server = MockServer::start().await;
    mount_sse_script(
        &server,
        vec![text_sse("done", None), text_sse("next", None)],
    )
    .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 4, 128_000)).await;
    submit(&host, "first").await;
    let mut events = Vec::new();
    wait_for_completed(&mut host, &mut events).await;
    host.send(HostCommand::SubmitInput {
        request_id: RequestId::from("edge-steer"),
        text: "sent at completion".to_owned(),
        mode: SubmitMode::SendOrSteer,
    })
    .await
    .expect("steer at boundary");
    wait_for_completed(&mut host, &mut events).await;
    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 2);
    assert!(
        bodies[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "user" && m["content"] == "sent at completion")
    );
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn retry_rejects_a_stale_turn_id() {
    let server = MockServer::start().await;
    mount_sse_script(&server, vec![text_sse("done", None)]).await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 4, 128_000)).await;
    submit(&host, "first").await;
    let mut events = Vec::new();
    wait_for_completed(&mut host, &mut events).await;
    host.send(HostCommand::Retry {
        request_id: RequestId::from("retry-stale"),
        turn_id: Some(TurnId::from("turn-old")),
    })
    .await
    .expect("retry command");
    let error = wait_for(&mut host, &mut events, |event| matches!(event, HostEvent::Error { error } if error.message.contains("most recently completed"))).await;
    assert!(matches!(error, HostEvent::Error { .. }));
    assert_eq!(request_bodies(&server).await.len(), 1);
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn multiple_queued_inputs_run_in_fifo_order() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(sse_response(text_sse("first", None)).set_delay(Duration::from_millis(800)))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(sse_response(text_sse("second", None)))
        .up_to_n_times(1)
        .with_priority(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(sse_response(text_sse("third", None)))
        .with_priority(3)
        .mount(&server)
        .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 4, 128_000)).await;
    submit(&host, "first prompt").await;
    let mut events = Vec::new();
    wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::TurnStarted { .. })
    })
    .await;

    host.send(HostCommand::SubmitInput {
        request_id: RequestId::from("req-q1"),
        text: "queued one".to_owned(),
        mode: SubmitMode::Queue,
    })
    .await
    .expect("queue first");
    wait_for(
        &mut host,
        &mut events,
        |event| matches!(event, HostEvent::QueuedInputsUpdated { items } if items.len() == 1 && items[0].text == "queued one"),
    )
    .await;
    host.send(HostCommand::SubmitInput {
        request_id: RequestId::from("req-q2"),
        text: "queued two".to_owned(),
        mode: SubmitMode::Queue,
    })
    .await
    .expect("queue second");
    wait_for(
        &mut host,
        &mut events,
        |event| matches!(event, HostEvent::QueuedInputsUpdated { items } if items.len() == 2 && items[1].text == "queued two"),
    )
    .await;

    wait_for_completed(&mut host, &mut events).await;
    wait_for_completed(&mut host, &mut events).await;
    wait_for_completed(&mut host, &mut events).await;

    let accepted: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            HostEvent::InputAccepted {
                request_id,
                mode: SubmitMode::Queue,
            } => Some(request_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(accepted, vec!["req-q1", "req-q2"]);
    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 3);
    for (body, expected) in bodies[1..].iter().zip(["queued one", "queued two"]) {
        let last_user = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rfind(|message| message["role"] == "user")
            .unwrap();
        assert_eq!(last_user["content"], expected);
    }
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn interrupt_cancels_active_turn_but_keeps_queued_inputs() {
    let server = MockServer::start().await;
    mount_sse_script(
        &server,
        vec![
            tool_call_sse(
                "",
                &[(
                    "call_sleep",
                    "shell",
                    "{\"command\":\"sleep 10\",\"timeout\":20000}",
                )],
            ),
            text_sse("queued answer", None),
        ],
    )
    .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 5, 2_000)).await;
    submit(&host, "first").await;
    let mut events = Vec::new();
    wait_for(&mut host, &mut events, |event| {
        matches!(
            event,
            HostEvent::ToolCallStarted {
                tool_name: ToolName::Shell,
                ..
            }
        )
    })
    .await;
    host.send(HostCommand::SubmitInput {
        request_id: RequestId::from("req-queued"),
        text: "queued after interrupt".to_owned(),
        mode: SubmitMode::Queue,
    })
    .await
    .expect("queue input");
    wait_for(
        &mut host,
        &mut events,
        |event| matches!(event, HostEvent::QueuedInputsUpdated { items } if items.len() == 1),
    )
    .await;
    host.send(HostCommand::Interrupt {
        request_id: RequestId::from("interrupt-1"),
    })
    .await
    .expect("interrupt");

    let first = wait_for_completed(&mut host, &mut events).await;
    assert!(matches!(
        first,
        HostEvent::Completed {
            status: CompletionStatus::Cancelled,
            ..
        }
    ));
    let second = wait_for_completed(&mut host, &mut events).await;
    assert!(matches!(
        second,
        HostEvent::Completed {
            status: CompletionStatus::Completed,
            ..
        }
    ));
    let turn_starts = events
        .iter()
        .filter(|event| matches!(event, HostEvent::TurnStarted { .. }))
        .count();
    assert_eq!(turn_starts, 2);

    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 2);
    let users: Vec<&str> = bodies[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "user")
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert_eq!(users, vec!["first", "queued after interrupt"]);
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn failed_turn_still_runs_queued_input() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(
            ResponseTemplate::new(500)
                .set_body_string("temporary failure")
                .set_delay(Duration::from_millis(500)),
        )
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(sse_response(text_sse("recovered", None)))
        .with_priority(2)
        .mount(&server)
        .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 4, 128_000)).await;
    submit(&host, "first").await;
    let mut events = Vec::new();
    wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::TurnStarted { .. })
    })
    .await;
    host.send(HostCommand::SubmitInput {
        request_id: RequestId::from("req-queued"),
        text: "queued after failure".to_owned(),
        mode: SubmitMode::Queue,
    })
    .await
    .expect("queue input");
    wait_for(
        &mut host,
        &mut events,
        |event| matches!(event, HostEvent::QueuedInputsUpdated { items } if items.len() == 1),
    )
    .await;

    let first = wait_for_completed(&mut host, &mut events).await;
    assert!(matches!(
        first,
        HostEvent::Completed {
            status: CompletionStatus::Failed,
            ..
        }
    ));
    let second = wait_for_completed(&mut host, &mut events).await;
    assert!(matches!(
        second,
        HostEvent::Completed {
            status: CompletionStatus::Completed,
            ..
        }
    ));
    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 2);
    let last_user = bodies[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|message| message["role"] == "user")
        .unwrap();
    assert_eq!(last_user["content"], "queued after failure");
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn shutdown_cancels_active_turn_and_drops_queued_inputs() {
    let server = MockServer::start().await;
    mount_sse_script(
        &server,
        vec![tool_call_sse(
            "",
            &[(
                "call_sleep",
                "shell",
                "{\"command\":\"sleep 10\",\"timeout\":20000}",
            )],
        )],
    )
    .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 5, 2_000)).await;
    submit(&host, "first").await;
    let mut events = Vec::new();
    wait_for(&mut host, &mut events, |event| {
        matches!(
            event,
            HostEvent::ToolCallStarted {
                tool_name: ToolName::Shell,
                ..
            }
        )
    })
    .await;
    host.send(HostCommand::SubmitInput {
        request_id: RequestId::from("req-queued"),
        text: "queued before shutdown".to_owned(),
        mode: SubmitMode::Queue,
    })
    .await
    .expect("queue input");
    wait_for(
        &mut host,
        &mut events,
        |event| matches!(event, HostEvent::QueuedInputsUpdated { items } if items.len() == 1),
    )
    .await;
    host.send(HostCommand::Shutdown)
        .await
        .expect("shutdown command");

    while let Some(event) = tokio::time::timeout(EVENT_TIMEOUT, host.recv())
        .await
        .expect("host should stop promptly")
    {
        events.push(event);
    }
    assert!(events.iter().any(|event| matches!(
        event,
        HostEvent::Completed {
            status: CompletionStatus::Cancelled,
            ..
        }
    )));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, HostEvent::TurnStarted { .. }))
            .count(),
        1,
        "queued input must not start after shutdown"
    );
    assert_eq!(request_bodies(&server).await.len(), 1);
    assert!(host.wait().await.is_ok());
}

#[tokio::test]
async fn new_session_cancels_active_turn_clears_queue_and_history() {
    let server = MockServer::start().await;
    mount_sse_script(
        &server,
        vec![
            tool_call_sse(
                "",
                &[(
                    "call_sleep",
                    "shell",
                    "{\"command\":\"sleep 10\",\"timeout\":20000}",
                )],
            ),
            text_sse("fresh answer", None),
        ],
    )
    .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 5, 2_000)).await;
    submit(&host, "old prompt").await;
    let mut events = Vec::new();
    wait_for(&mut host, &mut events, |event| {
        matches!(
            event,
            HostEvent::ToolCallStarted {
                tool_name: ToolName::Shell,
                ..
            }
        )
    })
    .await;
    host.send(HostCommand::SubmitInput {
        request_id: RequestId::from("req-queued"),
        text: "queued before reset".to_owned(),
        mode: SubmitMode::Queue,
    })
    .await
    .expect("queue input");
    wait_for(
        &mut host,
        &mut events,
        |event| matches!(event, HostEvent::QueuedInputsUpdated { items } if items.len() == 1),
    )
    .await;
    host.send(HostCommand::NewSession {
        request_id: RequestId::from("req-reset"),
    })
    .await
    .expect("new session");
    wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::SessionReset { request_id } if request_id.as_str() == "req-reset")
    })
    .await;
    wait_for(
        &mut host,
        &mut events,
        |event| matches!(event, HostEvent::QueuedInputsUpdated { items } if items.is_empty()),
    )
    .await;

    let cancelled_index = events
        .iter()
        .position(|event| {
            matches!(
                event,
                HostEvent::Completed {
                    status: CompletionStatus::Cancelled,
                    ..
                }
            )
        })
        .expect("cancelled turn completion");
    let reset_index = events
        .iter()
        .position(|event| matches!(event, HostEvent::SessionReset { .. }))
        .expect("session reset");
    assert!(
        cancelled_index < reset_index,
        "SessionReset must follow cancelled turn completion"
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, HostEvent::TurnStarted { .. }))
            .count(),
        1,
        "queued input must be dropped by NewSession"
    );

    submit(&host, "fresh prompt").await;
    let mut fresh_events = Vec::new();
    wait_for_completed(&mut host, &mut fresh_events).await;
    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 2);
    let users: Vec<&str> = bodies[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "user")
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert_eq!(users, vec!["fresh prompt"]);
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn retry_without_user_input_is_rejected() {
    let server = MockServer::start().await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 4, 128_000)).await;
    let mut events = Vec::new();
    host.send(HostCommand::Retry {
        request_id: RequestId::from("req-retry-empty"),
        turn_id: None,
    })
    .await
    .expect("retry");
    wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::Error { error } if error.message.contains("no user input to retry"))
    })
    .await;
    assert_eq!(request_bodies(&server).await.len(), 0);
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn retry_while_turn_is_running_is_rejected() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(sse_response(text_sse("first", None)).set_delay(Duration::from_millis(500)))
        .with_priority(1)
        .mount(&server)
        .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 4, 128_000)).await;
    submit(&host, "first").await;
    let mut events = Vec::new();
    wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::TurnStarted { .. })
    })
    .await;
    host.send(HostCommand::Retry {
        request_id: RequestId::from("req-retry-active"),
        turn_id: None,
    })
    .await
    .expect("retry");
    wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::Error { error } if error.message.contains("cannot retry while a turn is running"))
    })
    .await;
    wait_for_completed(&mut host, &mut events).await;
    assert_eq!(request_bodies(&server).await.len(), 1);
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn steer_during_tool_execution_is_injected_in_order() {
    let server = MockServer::start().await;
    mount_sse_script(
        &server,
        vec![
            tool_call_sse(
                "",
                &[(
                    "call_sleep",
                    "shell",
                    "{\"command\":\"sleep 2\",\"timeout\":5000}",
                )],
            ),
            text_sse("done", None),
        ],
    )
    .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 5, 2_000)).await;
    submit(&host, "original prompt").await;
    let mut events = Vec::new();
    wait_for(&mut host, &mut events, |event| {
        matches!(
            event,
            HostEvent::ToolCallStarted {
                tool_name: ToolName::Shell,
                ..
            }
        )
    })
    .await;
    for (request_id, text) in [("req-s1", "first steer"), ("req-s2", "second steer")] {
        host.send(HostCommand::SubmitInput {
            request_id: RequestId::from(request_id),
            text: text.to_owned(),
            mode: SubmitMode::SendOrSteer,
        })
        .await
        .expect("steer");
        wait_for(&mut host, &mut events, |event| {
            matches!(event, HostEvent::InputAccepted { request_id: id, .. } if id.as_str() == request_id)
        })
        .await;
    }
    wait_for_completed(&mut host, &mut events).await;

    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 2);
    let messages = bodies[1]["messages"].as_array().unwrap();
    let roles: Vec<&str> = messages
        .iter()
        .filter_map(|message| message["role"].as_str())
        .collect();
    assert_eq!(
        roles,
        vec!["system", "user", "assistant", "tool", "user", "user"]
    );
    let users: Vec<&str> = messages
        .iter()
        .filter(|message| message["role"] == "user")
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert_eq!(
        users,
        vec!["original prompt", "first steer", "second steer"]
    );
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn interrupt_during_approval_resolves_cancel_and_cancels_turn() {
    let server = MockServer::start().await;
    mount_sse_script(
        &server,
        vec![tool_call_sse(
            "",
            &[(
                "call_force",
                "shell",
                "{\"command\":\"git push --force\",\"timeout\":5000}",
            )],
        )],
    )
    .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 5, 2_000)).await;
    submit(&host, "force push").await;
    let mut events = Vec::new();
    let approval_id = match wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::ApprovalRequested { .. })
    })
    .await
    {
        HostEvent::ApprovalRequested { request } => request.approval_id,
        other => panic!("unexpected event: {other:?}"),
    };
    host.send(HostCommand::Interrupt {
        request_id: RequestId::from("interrupt-approval"),
    })
    .await
    .expect("interrupt");
    let completed = wait_for_completed(&mut host, &mut events).await;
    assert!(matches!(
        completed,
        HostEvent::Completed {
            status: CompletionStatus::Cancelled,
            ..
        }
    ));
    assert!(events.iter().any(|event| matches!(
        event,
        HostEvent::ApprovalResolved {
            approval_id: id,
            decision: ApprovalDecision::Cancel
        } if *id == approval_id
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        HostEvent::ToolFinished { result, .. }
            if result.tool_name == ToolName::Shell
                && (result.status == ToolRunStatus::Cancelled
                    || result.error.as_deref() == Some("permission denied by user"))
    )));
    assert_eq!(request_bodies(&server).await.len(), 1);
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn shutdown_during_approval_resolves_cancel_and_exits() {
    let server = MockServer::start().await;
    mount_sse_script(
        &server,
        vec![tool_call_sse(
            "",
            &[(
                "call_force",
                "shell",
                "{\"command\":\"git push --force\",\"timeout\":5000}",
            )],
        )],
    )
    .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 5, 2_000)).await;
    submit(&host, "force push").await;
    let mut events = Vec::new();
    let approval_id = match wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::ApprovalRequested { .. })
    })
    .await
    {
        HostEvent::ApprovalRequested { request } => request.approval_id,
        other => panic!("unexpected event: {other:?}"),
    };
    host.send(HostCommand::Shutdown)
        .await
        .expect("shutdown command");
    while let Some(event) = tokio::time::timeout(EVENT_TIMEOUT, host.recv())
        .await
        .expect("host should stop promptly")
    {
        events.push(event);
    }
    assert!(events.iter().any(|event| matches!(
        event,
        HostEvent::ApprovalResolved {
            approval_id: id,
            decision: ApprovalDecision::Cancel
        } if *id == approval_id
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        HostEvent::Completed {
            status: CompletionStatus::Cancelled,
            ..
        }
    )));
    assert!(host.wait().await.is_ok());
}

#[tokio::test]
async fn new_session_during_approval_resolves_cancel_and_resets() {
    let server = MockServer::start().await;
    mount_sse_script(
        &server,
        vec![tool_call_sse(
            "",
            &[(
                "call_force",
                "shell",
                "{\"command\":\"git push --force\",\"timeout\":5000}",
            )],
        )],
    )
    .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = start_host(settings(&server, temp.path(), 5, 2_000)).await;
    submit(&host, "force push").await;
    let mut events = Vec::new();
    let approval_id = match wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::ApprovalRequested { .. })
    })
    .await
    {
        HostEvent::ApprovalRequested { request } => request.approval_id,
        other => panic!("unexpected event: {other:?}"),
    };
    host.send(HostCommand::NewSession {
        request_id: RequestId::from("req-reset-approval"),
    })
    .await
    .expect("new session");
    wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::SessionReset { request_id } if request_id.as_str() == "req-reset-approval")
    })
    .await;
    assert!(events.iter().any(|event| matches!(
        event,
        HostEvent::ApprovalResolved {
            approval_id: id,
            decision: ApprovalDecision::Cancel
        } if *id == approval_id
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        HostEvent::Completed {
            status: CompletionStatus::Cancelled,
            ..
        }
    )));
    assert!(host.shutdown().await.is_ok());
}

fn event_kinds(events: &[HostEvent]) -> Vec<&'static str> {
    events.iter().map(HostEvent::kind).collect()
}

fn text_sse(text: &str, usage: Option<Value>) -> String {
    let mut chunks = vec![
        json!({"choices": [{"index": 0, "delta": {"content": text}, "finish_reason": null}]}),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
    ];
    if let Some(usage) = usage {
        chunks.push(json!({"choices": [], "usage": usage}));
    }
    sse_from_chunks(&chunks)
}

fn tool_call_sse(text: &str, calls: &[(&str, &str, &str)]) -> String {
    let tool_calls: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(index, (id, name, arguments))| {
            json!({
                "index": index,
                "id": id,
                "type": "function",
                "function": {"name": name, "arguments": arguments}
            })
        })
        .collect();
    let mut delta = json!({"tool_calls": tool_calls});
    if !text.is_empty() {
        delta["content"] = json!(text);
    }
    let chunks = vec![
        json!({"choices": [{"index": 0, "delta": delta, "finish_reason": null}]}),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}),
    ];
    sse_from_chunks(&chunks)
}

fn sse_from_chunks(chunks: &[Value]) -> String {
    let mut body = String::new();
    for chunk in chunks {
        body.push_str("data: ");
        body.push_str(&chunk.to_string());
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    body
}

fn sse_response(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(body)
}

async fn mount_sse_script(server: &MockServer, bodies: Vec<String>) {
    for (index, body) in bodies.into_iter().enumerate() {
        Mock::given(method("POST"))
            .and(path(ENDPOINT))
            .respond_with(sse_response(body))
            .up_to_n_times(1)
            .with_priority((index + 1) as u8)
            .mount(server)
            .await;
    }
}

async fn request_bodies(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .expect("received requests")
        .into_iter()
        .map(|request| serde_json::from_slice(&request.body).expect("request body should be JSON"))
        .collect()
}

fn tool_message_contents(body: &Value) -> Vec<&str> {
    body["messages"]
        .as_array()
        .expect("messages array")
        .iter()
        .filter(|message| message["role"] == "tool")
        .filter_map(|message| message["content"].as_str())
        .collect()
}

#[tokio::test]
async fn text_turn_emits_events_and_reported_context() {
    let server = MockServer::start().await;
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("FULCRUM.md"), "project convention marker").expect("write");
    let usage = json!({
        "prompt_tokens": 100,
        "completion_tokens": 5,
        "total_tokens": 105,
        "prompt_tokens_details": {"cached_tokens": 80}
    });
    mount_sse_script(&server, vec![text_sse("Hello world", Some(usage))]).await;
    let mut host = start_host(settings(&server, temp.path(), 3, 1_000)).await;

    submit(&host, "Fix the bug").await;
    let mut events = Vec::new();
    let completed = wait_for_completed(&mut host, &mut events).await;

    assert_eq!(
        event_kinds(&events),
        vec![
            "input_accepted",
            "session_title_updated",
            "turn_started",
            "assistant_started",
            "assistant_delta",
            "context_updated",
            "assistant_finished",
            "completed"
        ]
    );
    assert!(matches!(
        &events[1],
        HostEvent::SessionTitleUpdated { title }
            if title.status == SessionTitleStatus::Ready && title.text.as_deref() == Some("Fix the bug")
    ));
    assert!(matches!(
        &events[4],
        HostEvent::AssistantDelta { delta, .. } if delta == "Hello world"
    ));
    assert!(matches!(
        &events[5],
        HostEvent::ContextUpdated { context }
            if context.tokens == 105
                && context.source == UsageSource::Reported
                && context.used_percent.is_some_and(|p| (p - 10.5).abs() < 0.001)
                && context.cached_tokens == Some(80)
                && context.cost_usd.is_none()
    ));
    assert!(matches!(
        &events[6],
        HostEvent::AssistantFinished {
            reason: AssistantFinishReason::Completed,
            duration_ms: _,
            tokens_per_second: Some(tps),
            ..
        } if *tps > 0.0
    ));
    assert!(matches!(
        completed,
        HostEvent::Completed {
            status: CompletionStatus::Completed,
            ..
        }
    ));

    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 1);
    let body = &bodies[0];
    assert_eq!(body["model"], "test-model");
    assert_eq!(body["stream"], true);
    assert_eq!(body["stream_options"]["include_usage"], true);
    let tool_names: Vec<&str> = body["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    assert_eq!(
        tool_names,
        vec!["read", "glob", "grep", "edit", "write", "patch", "shell"]
    );
    let messages = body["messages"].as_array().expect("messages");
    assert_eq!(messages[0]["role"], "system");
    let system = messages[0]["content"].as_str().expect("system text");
    assert!(system.starts_with(SYSTEM_PROMPT));
    assert!(system.contains("project convention marker"));
    assert!(system.contains("- cwd: "));
    assert_eq!(messages[1]["role"], "user");
    assert_eq!(messages[1]["content"], "Fix the bug");

    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn missing_usage_emits_estimated_context_without_percentage() {
    let server = MockServer::start().await;
    let temp = tempfile::tempdir().expect("tempdir");
    mount_sse_script(&server, vec![text_sse("answer", None)]).await;
    let mut host = start_host(settings(&server, temp.path(), 3, 1_000)).await;

    submit(&host, "question").await;
    let mut events = Vec::new();
    wait_for_completed(&mut host, &mut events).await;

    let context = events
        .iter()
        .find_map(|event| match event {
            HostEvent::ContextUpdated { context } => Some(context),
            _ => None,
        })
        .expect("context event");
    assert_eq!(context.source, UsageSource::Estimated);
    assert!(context.tokens > 0);
    assert_eq!(context.used_percent, None);
    assert_eq!(context.cached_tokens, None);
    assert!(events.iter().any(|event| matches!(
        event,
        HostEvent::AssistantFinished {
            reason: AssistantFinishReason::Completed,
            tokens_per_second: None,
            ..
        }
    )));
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn tool_call_round_executes_read_and_commits_history_for_next_request() {
    let server = MockServer::start().await;
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("hello.txt"), "hello\n").expect("write fixture");
    mount_sse_script(
        &server,
        vec![
            tool_call_sse(
                "I will read.",
                &[("call_1", "read", "{\"path\":\"hello.txt\"}")],
            ),
            text_sse("Done.", None),
        ],
    )
    .await;
    let mut host = start_host(settings(&server, temp.path(), 5, 2_000)).await;

    submit(&host, "read hello.txt").await;
    let mut events = Vec::new();
    wait_for_completed(&mut host, &mut events).await;

    assert_eq!(
        event_kinds(&events),
        vec![
            "input_accepted",
            "session_title_updated",
            "turn_started",
            "assistant_started",
            "assistant_delta",
            "context_updated",
            "tool_call_started",
            "tool_finished",
            "assistant_finished",
            "assistant_started",
            "assistant_delta",
            "context_updated",
            "assistant_finished",
            "completed"
        ]
    );
    assert!(matches!(
        &events[6],
        HostEvent::ToolCallStarted { tool_name: ToolName::Read, summary, .. }
            if summary == "hello.txt"
    ));
    assert!(matches!(
        &events[7],
        HostEvent::ToolFinished { result, .. }
            if result.status == ToolRunStatus::Success
                && result.tool_name == ToolName::Read
                && matches!(&result.body, ToolResultBody::Read { content, .. } if content == "1: hello")
    ));

    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 2);
    let messages = bodies[1]["messages"].as_array().expect("messages");
    let roles: Vec<&str> = messages
        .iter()
        .filter_map(|message| message["role"].as_str())
        .collect();
    assert_eq!(roles, vec!["system", "user", "assistant", "tool"]);

    let assistant = &messages[2];
    assert_eq!(assistant["content"], "I will read.");
    let calls = assistant["tool_calls"].as_array().expect("tool_calls");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["id"], "call_1");
    assert_eq!(calls[0]["function"]["name"], "read");
    assert_eq!(
        calls[0]["function"]["arguments"],
        "{\"path\":\"hello.txt\"}"
    );

    let tool = &messages[3];
    assert_eq!(tool["tool_call_id"], "call_1");
    assert_eq!(tool["content"], "1: hello");

    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn invalid_arguments_and_unknown_tools_become_tool_errors_and_turn_continues() {
    let server = MockServer::start().await;
    let temp = tempfile::tempdir().expect("tempdir");
    mount_sse_script(
        &server,
        vec![
            tool_call_sse(
                "",
                &[
                    ("call_bad", "read", "{not json"),
                    ("call_unknown", "todowrite", "{\"todos\":[]}"),
                ],
            ),
            text_sse("Recovered.", None),
        ],
    )
    .await;
    let mut host = start_host(settings(&server, temp.path(), 5, 2_000)).await;

    submit(&host, "try bad tools").await;
    let mut events = Vec::new();
    wait_for_completed(&mut host, &mut events).await;

    let tool_events: Vec<&HostEvent> = events
        .iter()
        .filter(|event| {
            matches!(
                event,
                HostEvent::ToolCallStarted { .. } | HostEvent::ToolFinished { .. }
            )
        })
        .collect();
    assert_eq!(tool_events.len(), 2);
    assert!(matches!(
        tool_events[0],
        HostEvent::ToolCallStarted {
            tool_name: ToolName::Read,
            ..
        }
    ));
    assert!(matches!(
        tool_events[1],
        HostEvent::ToolFinished { result, .. }
            if result.status == ToolRunStatus::Error
                && result.error.as_deref().is_some_and(|e| e.starts_with("invalid arguments for tool \"read\""))
    ));
    // Unknown tool names have no ToolName enum variant, so only the read tool emits protocol events.

    assert!(matches!(
        events.last(),
        Some(HostEvent::Completed {
            status: CompletionStatus::Completed,
            ..
        })
    ));
    let bodies = request_bodies(&server).await;
    let tools = tool_message_contents(&bodies[1]);
    assert_eq!(tools.len(), 2);
    assert!(
        tools[0].starts_with("invalid arguments for tool \"read\""),
        "{}",
        tools[0]
    );
    assert_eq!(tools[1], "unknown tool: todowrite");
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn max_iterations_stops_after_committing_tool_round() {
    let server = MockServer::start().await;
    let temp = tempfile::tempdir().expect("tempdir");
    mount_sse_script(
        &server,
        vec![tool_call_sse(
            "",
            &[(
                "call_write",
                "write",
                "{\"path\":\"out.txt\",\"content\":\"written\\n\"}",
            )],
        )],
    )
    .await;
    let mut host = start_host(settings(&server, temp.path(), 1, 2_000)).await;

    submit(&host, "write file").await;
    let mut events = Vec::new();
    let completed = wait_for_completed(&mut host, &mut events).await;

    assert!(matches!(
        completed,
        HostEvent::Completed {
            status: CompletionStatus::MaxIterations,
            ..
        }
    ));
    assert_eq!(
        std::fs::read_to_string(temp.path().join("out.txt")).expect("written file"),
        "written\n"
    );
    let completed_count = events
        .iter()
        .filter(|event| matches!(event, HostEvent::Completed { .. }))
        .count();
    assert_eq!(completed_count, 1);
    assert!(events.iter().any(|event| matches!(
        event,
        HostEvent::ToolFinished { result, .. } if result.status == ToolRunStatus::Success
    )));
    assert_eq!(
        request_bodies(&server).await.len(),
        1,
        "must not request another model round"
    );
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn cancellation_during_shell_discards_incomplete_round_and_keeps_history_legal() {
    let server = MockServer::start().await;
    let temp = tempfile::tempdir().expect("tempdir");
    mount_sse_script(
        &server,
        vec![
            tool_call_sse(
                "",
                &[(
                    "call_sleep",
                    "shell",
                    "{\"command\":\"sleep 10\",\"timeout\":20000}",
                )],
            ),
            text_sse("Second turn answer", None),
        ],
    )
    .await;
    let mut host = start_host(settings(&server, temp.path(), 5, 2_000)).await;

    submit(&host, "run a long command").await;
    let mut events = Vec::new();
    wait_for(&mut host, &mut events, |event| {
        matches!(
            event,
            HostEvent::ToolCallStarted {
                tool_name: ToolName::Shell,
                ..
            }
        )
    })
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let started = Instant::now();
    host.send(HostCommand::Interrupt {
        request_id: RequestId::from("interrupt-1"),
    })
    .await
    .expect("interrupt");
    let completed = wait_for_completed(&mut host, &mut events).await;
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "cancel took {:?}",
        started.elapsed()
    );
    assert!(matches!(
        completed,
        HostEvent::Completed {
            status: CompletionStatus::Cancelled,
            ..
        }
    ));
    assert!(events.iter().any(|event| matches!(
        event,
        HostEvent::ToolFinished { result, .. }
            if result.status == ToolRunStatus::Cancelled
                && result.tool_name == ToolName::Shell
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        HostEvent::AssistantFinished {
            reason: AssistantFinishReason::Interrupted,
            tokens_per_second: None,
            ..
        }
    )));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, HostEvent::TurnCancelled { .. }))
    );
    assert_eq!(request_bodies(&server).await.len(), 1);

    // A following turn must not see the discarded assistant tool_calls/tool messages.
    submit(&host, "a fresh prompt").await;
    let mut second_events = Vec::new();
    wait_for_completed(&mut host, &mut second_events).await;
    assert!(second_events.iter().any(|event| matches!(
        event,
        HostEvent::Completed {
            status: CompletionStatus::Completed,
            ..
        }
    )));

    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 2);
    let messages = bodies[1]["messages"].as_array().expect("messages");
    let roles: Vec<&str> = messages
        .iter()
        .filter_map(|message| message["role"].as_str())
        .collect();
    assert_eq!(roles, vec!["system", "user", "user"]);
    assert_eq!(messages[1]["content"], "run a long command");
    assert_eq!(messages[2]["content"], "a fresh prompt");
    assert!(
        messages
            .iter()
            .all(|message| message.get("tool_calls").is_none())
    );
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn destructive_shell_command_can_be_confirmed() {
    let server = MockServer::start().await;
    let temp = tempfile::tempdir().expect("tempdir");
    mount_sse_script(
        &server,
        vec![
            tool_call_sse(
                "",
                &[(
                    "call_force",
                    "shell",
                    "{\"command\":\"git push --force\",\"timeout\":5000}",
                )],
            ),
            text_sse("Approved and continued.", None),
        ],
    )
    .await;
    let mut host = start_host(settings(&server, temp.path(), 5, 2_000)).await;

    submit(&host, "force push").await;
    let mut events = Vec::new();
    let approval = wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::ApprovalRequested { .. })
    })
    .await;
    let (approval_id, session_id, turn_id, tool_call_id) = match approval {
        HostEvent::ApprovalRequested { request } => {
            assert_eq!(request.command, "git push --force");
            assert!(
                request.reason.contains("force-pushing"),
                "{}",
                request.reason
            );
            (
                request.approval_id,
                request.session_id,
                request.turn_id,
                request.tool_call_id,
            )
        }
        other => panic!("unexpected event: {other:?}"),
    };
    assert!(!session_id.as_str().is_empty());
    assert!(!turn_id.as_str().is_empty());
    assert!(!tool_call_id.as_str().is_empty());

    host.send(HostCommand::ResolveApproval {
        approval_id: approval_id.clone(),
        decision: ApprovalDecision::Confirm,
    })
    .await
    .expect("resolve approval");
    wait_for_completed(&mut host, &mut events).await;

    assert!(events.iter().any(|event| matches!(
        event,
        HostEvent::ApprovalResolved {
            approval_id: id,
            decision: ApprovalDecision::Confirm
        } if *id == approval_id
    )));
    let shell_result = events
        .iter()
        .find_map(|event| match event {
            HostEvent::ToolFinished { result, .. } if result.tool_name == ToolName::Shell => {
                Some(result)
            }
            _ => None,
        })
        .expect("shell result");
    assert_eq!(
        shell_result.status,
        ToolRunStatus::Success,
        "{shell_result:?}"
    );
    assert_eq!(shell_result.stats.exit_code, Some(128));

    let bodies = request_bodies(&server).await;
    let tool_contents = tool_message_contents(&bodies[1]);
    assert_eq!(tool_contents.len(), 1);
    let shell_payload: Value = serde_json::from_str(tool_contents[0]).expect("shell JSON");
    assert_eq!(shell_payload["exitCode"], 128);
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn destructive_shell_command_cancel_returns_permission_denied_and_continues() {
    let server = MockServer::start().await;
    let temp = tempfile::tempdir().expect("tempdir");
    mount_sse_script(
        &server,
        vec![
            tool_call_sse(
                "",
                &[(
                    "call_force",
                    "shell",
                    "{\"command\":\"git push --force\",\"timeout\":5000}",
                )],
            ),
            text_sse("I will not run it.", None),
        ],
    )
    .await;
    let mut host = start_host(settings(&server, temp.path(), 5, 2_000)).await;

    submit(&host, "force push").await;
    let mut events = Vec::new();
    let approval_id = match wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::ApprovalRequested { .. })
    })
    .await
    {
        HostEvent::ApprovalRequested { request } => request.approval_id,
        other => panic!("unexpected event: {other:?}"),
    };

    host.send(HostCommand::ResolveApproval {
        approval_id,
        decision: ApprovalDecision::Cancel,
    })
    .await
    .expect("resolve approval");
    wait_for_completed(&mut host, &mut events).await;

    let shell_result = events
        .iter()
        .find_map(|event| match event {
            HostEvent::ToolFinished { result, .. } if result.tool_name == ToolName::Shell => {
                Some(result)
            }
            _ => None,
        })
        .expect("shell result");
    assert_eq!(
        shell_result.status,
        ToolRunStatus::Error,
        "{shell_result:?}"
    );
    assert_eq!(
        shell_result.error.as_deref(),
        Some("permission denied by user")
    );
    assert!(events.iter().any(|event| matches!(
        event,
        HostEvent::Completed {
            status: CompletionStatus::Completed,
            ..
        }
    )));

    let bodies = request_bodies(&server).await;
    let tool_contents = tool_message_contents(&bodies[1]);
    let payload: Value = serde_json::from_str(tool_contents[0]).expect("shell JSON");
    assert_eq!(payload["exitCode"], Value::Null);
    assert_eq!(payload["error"], "permission denied by user");
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn auth_and_context_errors_fail_the_turn_with_classified_errors() {
    let server = MockServer::start().await;
    let temp = tempfile::tempdir().expect("tempdir");
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(
            ResponseTemplate::new(401)
                .insert_header("content-type", "application/json")
                .set_body_string(json!({"error": {"message": "bad key"}}).to_string()),
        )
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(
            ResponseTemplate::new(400)
                .insert_header("content-type", "application/json")
                .set_body_string(
                    json!({
                        "error": {
                            "message": "This model's maximum context length is 128000 tokens",
                            "type": "invalid_request_error",
                            "code": "context_length_exceeded"
                        }
                    })
                    .to_string(),
                ),
        )
        .with_priority(2)
        .mount(&server)
        .await;
    let mut host = start_host(settings(&server, temp.path(), 3, 1_000)).await;

    submit(&host, "first").await;
    let mut events = Vec::new();
    let completed = wait_for_completed(&mut host, &mut events).await;
    assert!(matches!(
        completed,
        HostEvent::Completed {
            status: CompletionStatus::Failed,
            ..
        }
    ));
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, HostEvent::AssistantStarted { .. }))
    );
    assert!(events.iter().any(|event| matches!(
        event,
        HostEvent::Error { error }
            if error.category == ErrorCategory::Auth && error.message == "bad key" && !error.retryable
    )));

    submit(&host, "second").await;
    let mut second_events = Vec::new();
    wait_for_completed(&mut host, &mut second_events).await;
    assert!(second_events.iter().any(|event| matches!(
        event,
        HostEvent::Error { error }
            if error.category == ErrorCategory::ContextLengthExceeded
                && error.message.contains("上下文已满")
                && error.details.as_deref().is_some_and(|details| details.contains("maximum context length"))
    )));
    assert!(second_events.iter().any(|event| matches!(
        event,
        HostEvent::Completed {
            status: CompletionStatus::Failed,
            ..
        }
    )));
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn follow_up_turn_persists_history_and_prefers_fulcrum_md_instructions() {
    let server = MockServer::start().await;
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        temp.path().join("FULCRUM.md"),
        "Rule: use FULCRUM instructions",
    )
    .expect("write");
    std::fs::write(
        temp.path().join("AGENTS.md"),
        "Rule: use AGENTS instructions",
    )
    .expect("write");
    mount_sse_script(
        &server,
        vec![
            text_sse("First answer", None),
            text_sse("Second answer", None),
        ],
    )
    .await;
    let mut host = start_host(settings(&server, temp.path(), 5, 2_000)).await;

    submit(&host, "first prompt").await;
    let mut events = Vec::new();
    wait_for_completed(&mut host, &mut events).await;

    submit(&host, "second prompt").await;
    let mut second_events = Vec::new();
    wait_for_completed(&mut host, &mut second_events).await;

    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 2);
    let second = &bodies[1];
    let messages = second["messages"].as_array().expect("messages");
    let roles: Vec<&str> = messages
        .iter()
        .filter_map(|message| message["role"].as_str())
        .collect();
    assert_eq!(roles, vec!["system", "user", "assistant", "user"]);
    let system = messages[0]["content"].as_str().expect("system text");
    assert!(system.contains("## Project instructions (FULCRUM.md)"));
    assert!(system.contains("Rule: use FULCRUM instructions"));
    assert!(!system.contains("Rule: use AGENTS instructions"));
    assert_eq!(messages[1]["content"], "first prompt");
    assert_eq!(messages[2]["content"], "First answer");
    assert_eq!(messages[3]["content"], "second prompt");
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn shell_tool_streams_tool_output_before_tool_finished() {
    let server = MockServer::start().await;
    let temp = tempfile::tempdir().expect("tempdir");
    mount_sse_script(
        &server,
        vec![
            tool_call_sse(
                "",
                &[(
                    "call_stream",
                    "shell",
                    "{\"command\":\"echo streamed-output\",\"timeout\":5000}",
                )],
            ),
            text_sse("streamed done", None),
        ],
    )
    .await;
    let mut host = start_host(settings(&server, temp.path(), 5, 2_000)).await;

    submit(&host, "print output").await;
    let mut events = Vec::new();
    wait_for_completed(&mut host, &mut events).await;

    let started = events
        .iter()
        .position(|event| {
            matches!(
                event,
                HostEvent::ToolCallStarted {
                    tool_name: ToolName::Shell,
                    ..
                }
            )
        })
        .expect("tool started");
    let first_output = events
        .iter()
        .position(|event| {
            matches!(
                event,
                HostEvent::ToolOutput { tool_call_id, .. } if tool_call_id.as_str() == "call_stream"
            )
        })
        .expect("streamed tool output");
    let finished = events
        .iter()
        .position(|event| {
            matches!(
                event,
                HostEvent::ToolFinished { result, .. }
                    if result.tool_name == ToolName::Shell
                        && result.tool_call_id.as_str() == "call_stream"
            )
        })
        .expect("tool finished");
    assert!(
        started < first_output && first_output < finished,
        "{events:?}"
    );

    let streamed: String = events
        .iter()
        .filter_map(|event| match event {
            HostEvent::ToolOutput {
                tool_call_id,
                chunk,
            } if tool_call_id.as_str() == "call_stream" => Some(chunk.as_str()),
            _ => None,
        })
        .collect();
    assert!(streamed.contains("streamed-output"), "{streamed:?}");

    let final_output = events
        .iter()
        .find_map(|event| match event {
            HostEvent::ToolFinished { result, .. } if result.tool_name == ToolName::Shell => {
                match &result.body {
                    ToolResultBody::Shell { output, .. } => Some(output.as_str()),
                    _ => None,
                }
            }
            _ => None,
        })
        .expect("shell body");
    assert!(final_output.contains("streamed-output"), "{final_output:?}");
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn todo_updated_comes_from_latest_checklist_and_resets_with_session() {
    let server = MockServer::start().await;
    let temp = tempfile::tempdir().expect("tempdir");
    mount_sse_script(
        &server,
        vec![
            text_sse("Plan:\n- [ ] inspect\n- [x] implement", None),
            text_sse("No checklist in this answer.", None),
            text_sse("- [~] verify\n- [-] deploy", None),
        ],
    )
    .await;
    let mut host = start_host(settings(&server, temp.path(), 5, 2_000)).await;

    submit(&host, "plan the work").await;
    let mut events = Vec::new();
    wait_for_completed(&mut host, &mut events).await;
    assert!(events.iter().any(|event| matches!(
        event,
        HostEvent::TodoUpdated { items }
            if *items == vec![
                TodoItem { text: "inspect".to_owned(), status: TodoStatus::Pending },
                TodoItem { text: "implement".to_owned(), status: TodoStatus::Completed },
            ]
    )));

    submit(&host, "follow up").await;
    let mut follow_up = Vec::new();
    wait_for_completed(&mut host, &mut follow_up).await;
    assert!(
        follow_up
            .iter()
            .all(|event| !matches!(event, HostEvent::TodoUpdated { .. })),
        "a message without a checklist must retain the previous todo state: {follow_up:?}"
    );

    submit(&host, "update plan").await;
    let mut updated = Vec::new();
    wait_for_completed(&mut host, &mut updated).await;
    assert!(updated.iter().any(|event| matches!(
        event,
        HostEvent::TodoUpdated { items }
            if *items == vec![
                TodoItem { text: "verify".to_owned(), status: TodoStatus::InProgress },
                TodoItem { text: "deploy".to_owned(), status: TodoStatus::Cancelled },
            ]
    )));

    let request_id = RequestId::from("req-new-session-todos");
    host.send(HostCommand::NewSession {
        request_id: request_id.clone(),
    })
    .await
    .expect("new session");
    let mut reset_events = Vec::new();
    wait_for(
        &mut host,
        &mut reset_events,
        |event| matches!(event, HostEvent::TodoUpdated { items } if items.is_empty()),
    )
    .await;
    assert!(reset_events.iter().any(|event| matches!(
        event,
        HostEvent::SessionReset { request_id: id } if *id == request_id
    )));
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn acceptance_scenario_uses_all_seven_tools_in_one_session() {
    let server = MockServer::start().await;
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("hello.txt"), "hello\n").expect("write hello");
    let patch_args = json!({
        "patchText": "*** Begin Patch\n*** Add File: patch.txt\n+patched\n*** End Patch"
    })
    .to_string();
    mount_sse_script(
        &server,
        vec![
            tool_call_sse(
                "",
                &[
                    ("call_read", "read", "{\"path\":\"hello.txt\"}"),
                    ("call_glob", "glob", "{\"pattern\":\"**/*.txt\"}"),
                    (
                        "call_grep",
                        "grep",
                        "{\"pattern\":\"hello\",\"path\":\".\"}",
                    ),
                ],
            ),
            tool_call_sse(
                "",
                &[
                    (
                        "call_edit",
                        "edit",
                        "{\"path\":\"hello.txt\",\"oldString\":\"hello\",\"newString\":\"world\"}",
                    ),
                    (
                        "call_write",
                        "write",
                        "{\"path\":\"new.txt\",\"content\":\"new\\n\"}",
                    ),
                ],
            ),
            tool_call_sse(
                "",
                &[
                    ("call_patch", "patch", patch_args.as_str()),
                    (
                        "call_shell",
                        "shell",
                        "{\"command\":\"echo shell-ok\",\"timeout\":5000}",
                    ),
                ],
            ),
            text_sse("All seven tools completed.", None),
        ],
    )
    .await;
    let mut host = start_host(settings(&server, temp.path(), 8, 4_000)).await;

    submit(&host, "exercise all tools").await;
    let mut events = Vec::new();
    wait_for_completed(&mut host, &mut events).await;

    assert!(matches!(
        events.last(),
        Some(HostEvent::Completed {
            status: CompletionStatus::Completed,
            ..
        })
    ));
    let mut successful_tools = Vec::new();
    for event in &events {
        if let HostEvent::ToolFinished { result, .. } = event {
            if result.status == ToolRunStatus::Success
                && !successful_tools.contains(&result.tool_name)
            {
                successful_tools.push(result.tool_name);
            }
        }
    }
    for tool in [
        ToolName::Read,
        ToolName::Glob,
        ToolName::Grep,
        ToolName::Edit,
        ToolName::Write,
        ToolName::Patch,
        ToolName::Shell,
    ] {
        assert!(
            successful_tools.contains(&tool),
            "missing success for {tool:?}"
        );
    }
    let streamed: String = events
        .iter()
        .filter_map(|event| match event {
            HostEvent::ToolOutput { chunk, .. } => Some(chunk.as_str()),
            _ => None,
        })
        .collect();
    assert!(streamed.contains("shell-ok"), "{streamed:?}");
    assert_eq!(
        std::fs::read_to_string(temp.path().join("hello.txt")).expect("hello"),
        "world\n"
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("new.txt")).expect("new"),
        "new\n"
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("patch.txt")).expect("patch"),
        "patched\n"
    );
    assert!(host.shutdown().await.is_ok());
}
