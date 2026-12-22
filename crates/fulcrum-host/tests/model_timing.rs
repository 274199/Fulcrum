use fulcrum_host::model::{
    ChatMessage, ModelClient, ModelClientOptions, ModelError, ModelRequest, ModelStreamEvent,
    ModelTimeouts, RetryPolicy,
};
use fulcrum_host::redact::SecretString;
use serde_json::json;
use std::future::Future;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

fn client(base_url: &str, idle: Duration) -> ModelClient {
    ModelClient::new(
        base_url,
        SecretString::new("sk-test-secret-key"),
        "test-model",
        ModelClientOptions {
            timeouts: ModelTimeouts {
                connect: Duration::from_secs(1),
                idle,
            },
            retry: RetryPolicy {
                max_retries: 0,
                base_delay: Duration::from_millis(1),
            },
        },
    )
    .expect("client should build")
}

fn request() -> ModelRequest {
    ModelRequest::new(vec![ChatMessage::user("hi")])
}

async fn start_raw_server<F, Fut>(handler: F) -> (String, JoinHandle<()>)
where
    F: FnOnce(TcpStream) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send,
{
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let address = listener.local_addr().expect("listener address");
    let handle = tokio::spawn(async move {
        if let Ok((stream, _)) = listener.accept().await {
            handler(stream).await;
        }
    });
    (format!("http://{address}"), handle)
}

async fn read_request_headers(stream: &mut TcpStream) {
    let mut buffer = [0u8; 1024];
    let mut received = Vec::new();
    loop {
        let read = stream.read(&mut buffer).await.unwrap_or(0);
        if read == 0 {
            break;
        }
        received.extend_from_slice(&buffer[..read]);
        if received.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
    }
}

async fn write_stream_headers(stream: &mut TcpStream) {
    stream
        .write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        )
        .await
        .expect("write headers");
    stream.flush().await.expect("flush headers");
}

async fn write_sse_data(stream: &mut TcpStream, data: &str) {
    let payload = format!("data: {data}\n\n");
    stream
        .write_all(payload.as_bytes())
        .await
        .expect("write SSE data");
    stream.flush().await.expect("flush SSE data");
}

fn text_sse(content: &str) -> String {
    json!({
        "choices": [{
            "index": 0,
            "delta": { "content": content },
            "finish_reason": null
        }]
    })
    .to_string()
}

#[tokio::test]
async fn response_header_wait_is_bounded_by_idle_timeout() {
    let (base_url, server) = start_raw_server(|mut stream| async move {
        read_request_headers(&mut stream).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
    })
    .await;

    let started = Instant::now();
    let error = client(&base_url, Duration::from_millis(150))
        .start_stream(&request(), CancellationToken::new())
        .await
        .err()
        .expect("slow headers must time out");
    assert!(
        matches!(error, ModelError::Network(ref message) if message.contains("headers")),
        "{error}"
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    server.abort();
}

#[tokio::test]
async fn stream_idle_timeout_triggers_when_a_chunk_stalls() {
    let (base_url, server) = start_raw_server(|mut stream| async move {
        read_request_headers(&mut stream).await;
        write_stream_headers(&mut stream).await;
        write_sse_data(&mut stream, &text_sse("hi")).await;
        tokio::time::sleep(Duration::from_millis(900)).await;
    })
    .await;

    let mut stream = client(&base_url, Duration::from_millis(180))
        .start_stream(&request(), CancellationToken::new())
        .await
        .expect("stream should open");
    assert_eq!(
        stream.next_event().await.expect("first chunk"),
        Some(ModelStreamEvent::TextDelta("hi".to_owned()))
    );

    let started = Instant::now();
    let error = stream
        .next_event()
        .await
        .expect_err("stalled stream must time out");
    assert!(
        matches!(error, ModelError::Network(ref message) if message.contains("idle timeout")),
        "{error}"
    );
    assert!(started.elapsed() < Duration::from_millis(800));
    server.abort();
}

#[tokio::test]
async fn idle_timeout_resets_for_each_chunk_not_for_total_duration() {
    let (base_url, _server) = start_raw_server(|mut stream| async move {
        read_request_headers(&mut stream).await;
        write_stream_headers(&mut stream).await;
        for content in ["a", "b", "c"] {
            write_sse_data(&mut stream, &text_sse(content)).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        write_sse_data(
            &mut stream,
            &json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}).to_string(),
        )
        .await;
        write_sse_data(&mut stream, "[DONE]").await;
    })
    .await;

    let started = Instant::now();
    let response = client(&base_url, Duration::from_millis(400))
        .start_stream(&request(), CancellationToken::new())
        .await
        .expect("stream should open")
        .collect_response()
        .await
        .expect("stream should succeed");
    assert_eq!(response.text, "abc");
    assert_eq!(response.finish_reason.as_deref(), Some("stop"));
    assert!(
        started.elapsed() >= Duration::from_millis(500),
        "test should span more than one idle window"
    );
}

#[tokio::test]
async fn cancellation_while_waiting_for_next_chunk_returns_promptly() {
    let (base_url, server) = start_raw_server(|mut stream| async move {
        read_request_headers(&mut stream).await;
        write_stream_headers(&mut stream).await;
        write_sse_data(&mut stream, &text_sse("hi")).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    })
    .await;

    let cancel = CancellationToken::new();
    let mut stream = client(&base_url, Duration::from_secs(5))
        .start_stream(&request(), cancel.clone())
        .await
        .expect("stream should open");
    assert_eq!(
        stream.next_event().await.expect("first chunk"),
        Some(ModelStreamEvent::TextDelta("hi".to_owned()))
    );

    let cancel_later = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel_later.cancel();
    });

    let started = Instant::now();
    let error = tokio::time::timeout(Duration::from_secs(1), stream.next_event())
        .await
        .expect("cancellation must not wait for the idle timeout")
        .expect_err("cancelled stream must fail");
    assert_eq!(error, ModelError::Cancelled);
    assert!(started.elapsed() < Duration::from_millis(800));
    server.abort();
}

#[tokio::test]
async fn pre_cancelled_token_prevents_the_request() {
    let cancel = CancellationToken::new();
    cancel.cancel();

    let error = ModelClient::new(
        "http://127.0.0.1:1/v1",
        SecretString::new("sk-test-secret-key"),
        "test-model",
        ModelClientOptions::default(),
    )
    .expect("client should build")
    .start_stream(&request(), cancel)
    .await
    .err()
    .expect("pre-cancelled request must fail");

    match error {
        ModelError::Cancelled => {}
        other => panic!("expected cancellation, got {other}"),
    }
}
