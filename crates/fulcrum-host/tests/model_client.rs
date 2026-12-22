use fulcrum_host::model::{
    ChatMessage, ModelClient, ModelClientOptions, ModelError, ModelRequest, ModelStreamEvent,
    ModelTimeouts, ModelToolCall, ModelUsage, ResponseAccumulator, RetryPolicy, ToolDefinition,
};
use fulcrum_host::redact::SecretString;
use serde_json::{Value, json};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TEST_KEY: &str = "sk-test-secret-key";
const ENDPOINT: &str = "/v1/chat/completions";

fn test_options() -> ModelClientOptions {
    ModelClientOptions {
        timeouts: ModelTimeouts {
            connect: Duration::from_secs(2),
            idle: Duration::from_secs(2),
        },
        retry: RetryPolicy {
            max_retries: 2,
            base_delay: Duration::from_millis(1),
        },
    }
}

fn client(server: &MockServer, options: ModelClientOptions) -> ModelClient {
    ModelClient::new(
        &format!("{}/v1", server.uri()),
        SecretString::new(TEST_KEY),
        "test-model",
        options,
    )
    .expect("client should build")
}

fn simple_request() -> ModelRequest {
    ModelRequest::new(vec![
        ChatMessage::system("You are a test."),
        ChatMessage::user("Hello"),
    ])
}

fn text_chunk(content: &str, finish_reason: Option<&str>) -> Value {
    json!({
        "choices": [{
            "index": 0,
            "delta": { "content": content },
            "finish_reason": finish_reason
        }]
    })
}

fn events_chunk(delta: Value, finish_reason: Option<&str>) -> Value {
    json!({
        "choices": [{
            "index": 0,
            "delta": delta,
            "finish_reason": finish_reason
        }]
    })
}

fn finish_chunk(reason: &str) -> Value {
    json!({
        "choices": [{
            "index": 0,
            "delta": {},
            "finish_reason": reason
        }]
    })
}

fn usage_chunk(prompt: u64, completion: u64, cached: Option<u64>) -> Value {
    let mut usage = json!({
        "prompt_tokens": prompt,
        "completion_tokens": completion,
        "total_tokens": prompt + completion
    });
    if let Some(cached) = cached {
        usage["prompt_tokens_details"] = json!({ "cached_tokens": cached });
    }
    json!({ "choices": [], "usage": usage })
}

fn sse(events: &[Value], include_done: bool) -> String {
    let mut body = String::new();
    for event in events {
        body.push_str("data: ");
        body.push_str(&event.to_string());
        body.push_str("\n\n");
    }
    if include_done {
        body.push_str("data: [DONE]\n\n");
    }
    body
}

fn sse_response(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(body)
}

fn json_error(status: u16, body: Value) -> ResponseTemplate {
    ResponseTemplate::new(status)
        .insert_header("content-type", "application/json")
        .set_body_string(body.to_string())
}

async fn mount_sse(server: &MockServer, body: String) {
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(sse_response(body))
        .mount(server)
        .await;
}

async fn request_count(server: &MockServer) -> usize {
    server
        .received_requests()
        .await
        .expect("wiremock should record requests")
        .len()
}

#[tokio::test]
async fn sends_streaming_request_with_messages_and_tools() {
    let server = MockServer::start().await;
    let expected_body = json!({
        "model": "test-model",
        "messages": [
            { "role": "system", "content": "You are a test." },
            { "role": "user", "content": "Hello" },
            {
                "role": "assistant",
                "content": "Checking",
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": { "name": "read", "arguments": "{\"path\":\"src/main.rs\"}" }
                }]
            },
            { "role": "tool", "content": "file contents", "tool_call_id": "call_1" }
        ],
        "tools": [{
            "type": "function",
            "function": {
                "name": "read",
                "description": "Read a file",
                "parameters": {
                    "type": "object",
                    "properties": { "path": { "type": "string" } },
                    "required": ["path"]
                }
            }
        }],
        "stream": true,
        "stream_options": { "include_usage": true }
    });

    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .and(header("authorization", format!("Bearer {TEST_KEY}")))
        .and(header("content-type", "application/json"))
        .and(header("accept", "text/event-stream"))
        .and(body_json(&expected_body))
        .respond_with(sse_response(sse(
            &[text_chunk("ok", None), finish_chunk("stop")],
            true,
        )))
        .mount(&server)
        .await;

    let request = ModelRequest::new(vec![
        ChatMessage::system("You are a test."),
        ChatMessage::user("Hello"),
        ChatMessage::assistant_tool_calls(
            Some("Checking".to_owned()),
            &[ModelToolCall {
                id: "call_1".to_owned(),
                name: "read".to_owned(),
                arguments: "{\"path\":\"src/main.rs\"}".to_owned(),
            }],
        ),
        ChatMessage::tool("call_1", "file contents"),
    ])
    .with_tools(vec![ToolDefinition::function(
        "read",
        "Read a file",
        json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"]
        }),
    )]);

    let stream = client(&server, test_options())
        .start_stream(&request, CancellationToken::new())
        .await
        .expect("request should match the wire contract");
    let response = stream.collect_response().await.expect("response");
    assert_eq!(response.text, "ok");
    assert_eq!(response.finish_reason.as_deref(), Some("stop"));
    assert_eq!(request_count(&server).await, 1);
}

#[tokio::test]
async fn omits_tools_when_request_has_none() {
    let server = MockServer::start().await;
    let expected_body = json!({
        "model": "test-model",
        "messages": [
            { "role": "system", "content": "You are a test." },
            { "role": "user", "content": "Hello" }
        ],
        "stream": true,
        "stream_options": { "include_usage": true }
    });

    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .and(body_json(&expected_body))
        .respond_with(sse_response(sse(
            &[text_chunk("hi", None), finish_chunk("stop")],
            true,
        )))
        .mount(&server)
        .await;

    let response = client(&server, test_options())
        .start_stream(&simple_request(), CancellationToken::new())
        .await
        .expect("request should match")
        .collect_response()
        .await
        .expect("response");
    assert_eq!(response.text, "hi");
}

#[tokio::test]
async fn assembles_unicode_text_usage_and_multiple_tool_calls() {
    let server = MockServer::start().await;
    let body = sse(
        &[
            text_chunk("你好，", None),
            text_chunk("世界", None),
            events_chunk(
                json!({
                    "tool_calls": [{
                        "index": 0,
                        "id": "call_",
                        "type": "function",
                        "function": { "name": "re", "arguments": "{\"path\":\"a" }
                    }]
                }),
                None,
            ),
            events_chunk(
                json!({
                    "tool_calls": [{
                        "index": 0,
                        "id": "a",
                        "function": { "name": "ad", "arguments": "\"}" }
                    }]
                }),
                None,
            ),
            events_chunk(
                json!({
                    "tool_calls": [{
                        "index": 1,
                        "id": "call_b",
                        "type": "function",
                        "function": { "name": "glob", "arguments": "{\"pattern\":\"*.rs\"}" }
                    }]
                }),
                None,
            ),
            finish_chunk("tool_calls"),
            usage_chunk(120, 30, Some(100)),
        ],
        true,
    );
    mount_sse(&server, body).await;

    let response = client(&server, test_options())
        .start_stream(&simple_request(), CancellationToken::new())
        .await
        .expect("stream")
        .collect_response()
        .await
        .expect("response");

    assert_eq!(response.text, "你好，世界");
    assert_eq!(response.finish_reason.as_deref(), Some("tool_calls"));
    assert_eq!(
        response.usage,
        Some(ModelUsage {
            prompt_tokens: 120,
            completion_tokens: 30,
            total_tokens: 150,
            cached_tokens: Some(100),
        })
    );
    assert_eq!(
        response.tool_calls,
        vec![
            ModelToolCall {
                id: "call_a".to_owned(),
                name: "read".to_owned(),
                arguments: "{\"path\":\"a\"}".to_owned(),
            },
            ModelToolCall {
                id: "call_b".to_owned(),
                name: "glob".to_owned(),
                arguments: "{\"pattern\":\"*.rs\"}".to_owned(),
            },
        ]
    );
}

#[tokio::test]
async fn streams_low_level_events_and_ends_after_done() {
    let server = MockServer::start().await;
    mount_sse(
        &server,
        sse(
            &[
                text_chunk("a", None),
                text_chunk("b", None),
                finish_chunk("stop"),
                usage_chunk(10, 2, None),
            ],
            true,
        ),
    )
    .await;

    let mut stream = client(&server, test_options())
        .start_stream(&simple_request(), CancellationToken::new())
        .await
        .expect("stream");

    assert_eq!(
        stream.next_event().await.expect("event"),
        Some(ModelStreamEvent::TextDelta("a".to_owned()))
    );
    assert_eq!(
        stream.next_event().await.expect("event"),
        Some(ModelStreamEvent::TextDelta("b".to_owned()))
    );
    assert_eq!(
        stream.next_event().await.expect("event"),
        Some(ModelStreamEvent::Usage(ModelUsage {
            prompt_tokens: 10,
            completion_tokens: 2,
            total_tokens: 12,
            cached_tokens: None,
        }))
    );
    assert_eq!(
        stream.next_event().await.expect("event"),
        Some(ModelStreamEvent::Finished {
            finish_reason: Some("stop".to_owned())
        })
    );
    assert_eq!(stream.next_event().await.expect("event"), None);
    assert_eq!(stream.next_event().await.expect("event"), None);
}

#[tokio::test]
async fn missing_usage_and_thinking_fields_are_tolerated() {
    let server = MockServer::start().await;
    let body = sse(
        &[
            json!({
                "choices": [{
                    "index": 0,
                    "delta": {
                        "reasoning_content": "hidden",
                        "content": null,
                        "provider_field": { "x": 1 }
                    }
                }]
            }),
            text_chunk("answer", None),
            finish_chunk("stop"),
        ],
        true,
    );
    mount_sse(&server, body).await;

    let response = client(&server, test_options())
        .start_stream(&simple_request(), CancellationToken::new())
        .await
        .expect("stream")
        .collect_response()
        .await
        .expect("response");
    assert_eq!(response.text, "answer");
    assert_eq!(response.usage, None);
}

#[tokio::test]
async fn retries_429_with_retry_after_then_succeeds() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(sse_response(sse(
            &[text_chunk("after retry", None), finish_chunk("stop")],
            true,
        )))
        .with_priority(2)
        .mount(&server)
        .await;

    let response = client(&server, test_options())
        .start_stream(&simple_request(), CancellationToken::new())
        .await
        .expect("retry should succeed")
        .collect_response()
        .await
        .expect("response");
    assert_eq!(response.text, "after retry");
    assert_eq!(request_count(&server).await, 2);
}

#[tokio::test]
async fn retries_5xx_twice_then_succeeds() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(2)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(sse_response(sse(
            &[text_chunk("recovered", None), finish_chunk("stop")],
            true,
        )))
        .with_priority(2)
        .mount(&server)
        .await;

    let response = client(&server, test_options())
        .start_stream(&simple_request(), CancellationToken::new())
        .await
        .expect("third attempt should succeed")
        .collect_response()
        .await
        .expect("response");
    assert_eq!(response.text, "recovered");
    assert_eq!(request_count(&server).await, 3);
}

#[tokio::test]
async fn exhausted_5xx_returns_server_error_after_three_attempts() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(json_error(
            500,
            json!({"error": {"message": "upstream exploded"}}),
        ))
        .mount(&server)
        .await;

    let error = client(&server, test_options())
        .start_stream(&simple_request(), CancellationToken::new())
        .await
        .err()
        .expect("must fail");
    assert!(
        matches!(error, ModelError::Server { status: 500, ref message } if message.contains("upstream exploded")),
        "{error}"
    );
    assert_eq!(request_count(&server).await, 3);
}

#[tokio::test]
async fn exhausted_429_returns_rate_limit_after_three_attempts() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(
            json_error(429, json!({"error": {"message": "slow down"}}))
                .insert_header("retry-after", "0"),
        )
        .mount(&server)
        .await;

    let error = client(&server, test_options())
        .start_stream(&simple_request(), CancellationToken::new())
        .await
        .err()
        .expect("must fail");
    assert!(
        matches!(error, ModelError::RateLimit { status: 429, .. }),
        "{error}"
    );
    assert_eq!(request_count(&server).await, 3);
}

#[tokio::test]
async fn auth_and_context_errors_are_not_retried_and_never_leak_the_key() {
    let auth_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(json_error(
            401,
            json!({
                "error": {
                    "message": format!("bad key {TEST_KEY}"),
                    "type": "invalid_request_error",
                    "code": "invalid_api_key"
                }
            }),
        ))
        .mount(&auth_server)
        .await;

    let error = client(&auth_server, test_options())
        .start_stream(&simple_request(), CancellationToken::new())
        .await
        .err()
        .expect("auth must fail");
    assert!(
        matches!(error, ModelError::Auth { status: 401, .. }),
        "{error}"
    );
    let text = error.to_string();
    assert!(!text.contains(TEST_KEY), "{text}");
    assert!(text.contains("[REDACTED]"), "{text}");
    assert_eq!(request_count(&auth_server).await, 1);

    let context_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(json_error(
            400,
            json!({
                "error": {
                    "message": "This model's maximum context length is 128000 tokens",
                    "type": "invalid_request_error",
                    "code": "context_length_exceeded"
                }
            }),
        ))
        .mount(&context_server)
        .await;

    let error = client(&context_server, test_options())
        .start_stream(&simple_request(), CancellationToken::new())
        .await
        .err()
        .expect("context error must fail");
    assert!(
        matches!(error, ModelError::ContextLengthExceeded { .. }),
        "{error}"
    );
    assert_eq!(request_count(&context_server).await, 1);
}

#[tokio::test]
async fn other_4xx_is_a_request_error_and_not_retried() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(json_error(
            400,
            json!({"error": {"message": "unknown model", "type": "invalid_request_error"}}),
        ))
        .mount(&server)
        .await;

    let error = client(&server, test_options())
        .start_stream(&simple_request(), CancellationToken::new())
        .await
        .err()
        .expect("request must fail");
    assert!(
        matches!(error, ModelError::Request { status: 400, ref message } if message.contains("unknown model")),
        "{error}"
    );
    assert_eq!(request_count(&server).await, 1);
}

#[tokio::test]
async fn cancellation_interrupts_retry_after_delay() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "60"))
        .mount(&server)
        .await;

    let cancel = CancellationToken::new();
    let cancel_later = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel_later.cancel();
    });

    let result = tokio::time::timeout(
        Duration::from_secs(2),
        client(&server, test_options()).start_stream(&simple_request(), cancel),
    )
    .await
    .expect("cancellation must not wait for Retry-After");

    match result {
        Err(ModelError::Cancelled) => {}
        Err(other) => panic!("expected cancellation, got {other}"),
        Ok(_) => panic!("expected cancellation, got a stream"),
    }
    assert_eq!(request_count(&server).await, 1);
}

#[tokio::test]
async fn malformed_chunk_json_is_a_protocol_error() {
    let server = MockServer::start().await;
    let mut body = String::from("data: {not json}\n\n");
    body.push_str("data: [DONE]\n\n");
    mount_sse(&server, body).await;

    let error = client(&server, test_options())
        .start_stream(&simple_request(), CancellationToken::new())
        .await
        .expect("stream should open")
        .collect_response()
        .await
        .expect_err("invalid chunk JSON must fail");
    assert!(matches!(error, ModelError::Protocol(_)), "{error}");
    assert_eq!(request_count(&server).await, 1);
}

#[tokio::test]
async fn stream_ending_before_done_is_a_network_error_and_does_not_retry() {
    let server = MockServer::start().await;
    mount_sse(
        &server,
        sse(&[text_chunk("partial", None), finish_chunk("stop")], false),
    )
    .await;

    let error = client(&server, test_options())
        .start_stream(&simple_request(), CancellationToken::new())
        .await
        .expect("stream should open")
        .collect_response()
        .await
        .expect_err("EOF before [DONE] must fail");
    assert!(
        matches!(error, ModelError::Network(ref message) if message.contains("[DONE]")),
        "{error}"
    );
    assert_eq!(request_count(&server).await, 1);
}

#[tokio::test]
async fn response_accumulator_can_be_driven_directly() {
    let mut accumulator = ResponseAccumulator::new();
    accumulator.apply(ModelStreamEvent::TextDelta("a".to_owned()));
    accumulator.apply(ModelStreamEvent::Finished {
        finish_reason: Some("stop".to_owned()),
    });
    let response = accumulator.finish();
    assert_eq!(response.text, "a");
    assert_eq!(response.finish_reason.as_deref(), Some("stop"));
}
