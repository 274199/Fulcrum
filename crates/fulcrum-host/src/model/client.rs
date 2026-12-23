//! HTTP model client for OpenAI-compatible Chat Completions streaming.

use super::chunk::{ChatChunkDecoder, ResponseAccumulator};
use super::error::ModelError;
use super::sse::SseParser;
use super::types::{ChatMessage, ModelRequest, ModelResponse, ModelStreamEvent, ToolDefinition};
use crate::config::ModelConfig;
use crate::redact::{SecretString, redact_all};
use reqwest::header::RETRY_AFTER;
use reqwest::{Client, Response, StatusCode, Url, redirect::Policy};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fmt;
use std::time::{Duration, SystemTime};
use tokio_util::sync::CancellationToken;

const MAX_ERROR_BODY_BYTES: usize = 8 * 1024;
const MAX_ERROR_MESSAGE_CHARS: usize = 2_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelTimeouts {
    pub connect: Duration,
    pub idle: Duration,
}

impl Default for ModelTimeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            idle: Duration::from_secs(90),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Number of retries after the initial attempt.
    pub max_retries: u32,
    pub base_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 2,
            base_delay: Duration::from_millis(500),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModelClientOptions {
    pub timeouts: ModelTimeouts,
    pub retry: RetryPolicy,
}

#[derive(Serialize)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    messages: &'a [ChatMessage],
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<&'a [ToolDefinition]>,
    stream: bool,
    stream_options: StreamOptions,
}

#[derive(Debug, Deserialize)]
struct ApiErrorEnvelope {
    error: Option<ApiErrorPayload>,
}

#[derive(Debug, Default, Deserialize)]
struct ApiErrorPayload {
    message: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    code: Option<serde_json::Value>,
}

struct ApiErrorInfo {
    message: Option<String>,
    kind: Option<String>,
    code: Option<String>,
}

/// Client for one configured OpenAI-compatible model endpoint.
pub struct ModelClient {
    http: Client,
    endpoint: Url,
    api_key: SecretString,
    model: String,
    options: ModelClientOptions,
}

impl fmt::Debug for ModelClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelClient")
            .field("endpoint", &self.endpoint.as_str())
            .field("model", &self.model)
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

impl ModelClient {
    pub fn from_config(
        config: &ModelConfig,
        options: ModelClientOptions,
    ) -> Result<Self, ModelError> {
        Self::new(
            &config.base_url,
            config.api_key.clone(),
            config.model.clone(),
            options,
        )
    }

    pub fn new(
        base_url: &str,
        api_key: SecretString,
        model: impl Into<String>,
        options: ModelClientOptions,
    ) -> Result<Self, ModelError> {
        let model = model.into();
        if model.trim().is_empty() {
            return Err(ModelError::Configuration(
                "model name must not be empty".to_owned(),
            ));
        }
        if api_key.expose_secret().trim().is_empty() {
            return Err(ModelError::Configuration(
                "API key must not be empty".to_owned(),
            ));
        }

        let endpoint = build_endpoint(base_url)?;
        let http = Client::builder()
            .connect_timeout(options.timeouts.connect)
            .redirect(Policy::none())
            .build()
            .map_err(|error| {
                ModelError::Configuration(format!("failed to build HTTP client: {error}"))
            })?;

        Ok(Self {
            http,
            endpoint,
            api_key,
            model,
            options,
        })
    }

    /// Starts a streaming Chat Completions request.
    ///
    /// Retries happen before any stream event is returned to the caller. Once a `200` stream is
    /// handed out, transport or protocol failures are reported by `ModelStream::next_event` and
    /// are never replayed automatically.
    pub async fn start_stream(
        &self,
        request: &ModelRequest,
        cancel: CancellationToken,
    ) -> Result<ModelStream, ModelError> {
        let payload = ChatCompletionRequest {
            model: &self.model,
            messages: &request.messages,
            tools: if request.tools.is_empty() {
                None
            } else {
                Some(request.tools.as_slice())
            },
            stream: true,
            stream_options: StreamOptions {
                include_usage: true,
            },
        };

        let mut attempt: u32 = 0;
        loop {
            if cancel.is_cancelled() {
                return Err(ModelError::Cancelled);
            }
            let response = self.send_request(&payload, &cancel).await?;
            let status = response.status();

            if status.is_success() {
                return Ok(ModelStream::new(
                    response,
                    cancel,
                    self.options.timeouts.idle,
                ));
            }

            let retryable = status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
            if retryable && attempt < self.options.retry.max_retries {
                let retry_after = parse_retry_after(response.headers());
                drop(response);
                let delay = retry_after
                    .unwrap_or_else(|| backoff_delay(self.options.retry.base_delay, attempt));
                sleep_or_cancel(delay, &cancel).await?;
                attempt += 1;
                continue;
            }

            let body = read_error_body(response, self.options.timeouts.idle, &cancel).await?;
            let (message, info) = summarize_error_body(status, &body, &self.api_key);
            return Err(classify_status(status, message, info.as_ref()));
        }
    }

    async fn send_request(
        &self,
        payload: &ChatCompletionRequest<'_>,
        cancel: &CancellationToken,
    ) -> Result<Response, ModelError> {
        let request = self
            .http
            .post(self.endpoint.clone())
            .bearer_auth(self.api_key.expose_secret())
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .json(payload)
            .send();
        tokio::pin!(request);

        let result = tokio::select! {
            _ = cancel.cancelled() => return Err(ModelError::Cancelled),
            result = tokio::time::timeout(self.options.timeouts.idle, &mut request) => result,
        };

        match result {
            Err(_) => Err(ModelError::Network(
                "timed out waiting for model response headers".to_owned(),
            )),
            Ok(Err(error)) => {
                if cancel.is_cancelled() {
                    Err(ModelError::Cancelled)
                } else {
                    Err(ModelError::Network(sanitize(
                        &format!("request failed: {error}"),
                        &self.api_key,
                    )))
                }
            }
            Ok(Ok(response)) => Ok(response),
        }
    }
}

fn build_endpoint(base_url: &str) -> Result<Url, ModelError> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let base = Url::parse(trimmed)
        .map_err(|error| ModelError::Configuration(format!("invalid model base_url: {error}")))?;
    if !matches!(base.scheme(), "http" | "https") || base.host_str().is_none() {
        return Err(ModelError::Configuration(
            "model base_url must be an http:// or https:// URL".to_owned(),
        ));
    }
    if !base.username().is_empty() || base.password().is_some() {
        return Err(ModelError::Configuration(
            "model base_url must not contain credentials".to_owned(),
        ));
    }
    if base.query().is_some() || base.fragment().is_some() {
        return Err(ModelError::Configuration(
            "model base_url must not contain a query string or fragment".to_owned(),
        ));
    }

    let mut endpoint = base;
    let path = format!("{}/chat/completions", endpoint.path().trim_end_matches('/'));
    endpoint.set_path(&path);
    Ok(endpoint)
}

/// An in-progress streaming response.
pub struct ModelStream {
    response: Response,
    parser: SseParser,
    decoder: ChatChunkDecoder,
    queue: VecDeque<ModelStreamEvent>,
    idle_timeout: Duration,
    cancel: CancellationToken,
    done: bool,
}

impl ModelStream {
    fn new(response: Response, cancel: CancellationToken, idle_timeout: Duration) -> Self {
        Self {
            response,
            parser: SseParser::new(),
            decoder: ChatChunkDecoder::new(),
            queue: VecDeque::new(),
            idle_timeout,
            cancel,
            done: false,
        }
    }

    /// Returns the next stream event, or `None` after `[DONE]` has been received.
    pub async fn next_event(&mut self) -> Result<Option<ModelStreamEvent>, ModelError> {
        loop {
            if let Some(event) = self.queue.pop_front() {
                return Ok(Some(event));
            }
            if self.done {
                return Ok(None);
            }

            let next_chunk = self.response.chunk();
            tokio::pin!(next_chunk);
            let outcome = tokio::select! {
                _ = self.cancel.cancelled() => {
                    self.done = true;
                    return Err(ModelError::Cancelled);
                }
                outcome = tokio::time::timeout(self.idle_timeout, &mut next_chunk) => outcome,
            };

            let bytes = match outcome {
                Err(_) => {
                    self.done = true;
                    return Err(ModelError::Network("model stream idle timeout".to_owned()));
                }
                Ok(Err(error)) => {
                    self.done = true;
                    if self.cancel.is_cancelled() {
                        return Err(ModelError::Cancelled);
                    }
                    return Err(ModelError::Network(format!("model stream error: {error}")));
                }
                Ok(Ok(Some(bytes))) => bytes,
                Ok(Ok(None)) => {
                    self.done = true;
                    self.parser.finish();
                    return Err(ModelError::Network(
                        "model stream ended before [DONE]".to_owned(),
                    ));
                }
            };

            let sse_events = match self.parser.push(&bytes) {
                Ok(events) => events,
                Err(error) => {
                    self.done = true;
                    return Err(ModelError::Protocol(error.to_string()));
                }
            };

            for sse_event in sse_events {
                let data = sse_event.data.trim();
                if data.is_empty() {
                    continue;
                }
                if data == "[DONE]" {
                    self.done = true;
                    self.queue.push_back(self.decoder.finish_event());
                    break;
                }
                match self.decoder.decode(&sse_event.data) {
                    Ok(events) => self.queue.extend(events),
                    Err(error) => {
                        self.done = true;
                        return Err(error);
                    }
                }
            }
        }
    }

    /// Consumes the whole stream into a final response. A network or protocol failure discards
    /// the partial response and returns the error instead of a half-complete response.
    pub async fn collect_response(mut self) -> Result<ModelResponse, ModelError> {
        let mut accumulator = ResponseAccumulator::new();
        while let Some(event) = self.next_event().await? {
            accumulator.apply(event);
        }
        Ok(accumulator.finish())
    }
}

fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let raw = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = raw.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let date = httpdate::parse_http_date(raw).ok()?;
    match date.duration_since(SystemTime::now()) {
        Ok(delay) => Some(delay),
        Err(_) => Some(Duration::ZERO),
    }
}

fn backoff_delay(base: Duration, attempt: u32) -> Duration {
    let factor = 1u32.checked_shl(attempt).unwrap_or(u32::MAX);
    base.saturating_mul(factor)
}

async fn sleep_or_cancel(delay: Duration, cancel: &CancellationToken) -> Result<(), ModelError> {
    if delay.is_zero() {
        if cancel.is_cancelled() {
            return Err(ModelError::Cancelled);
        }
        tokio::task::yield_now().await;
        return Ok(());
    }
    tokio::select! {
        _ = cancel.cancelled() => Err(ModelError::Cancelled),
        _ = tokio::time::sleep(delay) => Ok(()),
    }
}

async fn read_error_body(
    mut response: Response,
    idle_timeout: Duration,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, ModelError> {
    let mut body = Vec::new();
    while body.len() < MAX_ERROR_BODY_BYTES {
        let next_chunk = response.chunk();
        tokio::pin!(next_chunk);
        let outcome = tokio::select! {
            _ = cancel.cancelled() => return Err(ModelError::Cancelled),
            outcome = tokio::time::timeout(idle_timeout, &mut next_chunk) => outcome,
        };
        match outcome {
            Ok(Ok(Some(bytes))) => {
                let remaining = MAX_ERROR_BODY_BYTES - body.len();
                let take = remaining.min(bytes.len());
                body.extend_from_slice(&bytes[..take]);
                if take < bytes.len() {
                    break;
                }
            }
            Ok(Ok(None)) | Ok(Err(_)) | Err(_) => break,
        }
    }
    Ok(body)
}

fn sanitize(message: &str, api_key: &SecretString) -> String {
    redact_all(message, &[api_key.expose_secret()])
}

fn summarize_error_body(
    status: StatusCode,
    body: &[u8],
    api_key: &SecretString,
) -> (String, Option<ApiErrorInfo>) {
    let info = parse_api_error(body);
    let message = info
        .as_ref()
        .and_then(|info| info.message.clone())
        .filter(|message| !message.trim().is_empty())
        .unwrap_or_else(|| {
            let raw = String::from_utf8_lossy(body).trim().to_owned();
            if raw.is_empty() {
                status
                    .canonical_reason()
                    .unwrap_or("model request failed")
                    .to_owned()
            } else {
                raw
            }
        });
    let sanitized = sanitize(&message, api_key);
    let message = truncate_chars(&sanitized, MAX_ERROR_MESSAGE_CHARS);
    (message, info)
}

fn parse_api_error(body: &[u8]) -> Option<ApiErrorInfo> {
    let text = std::str::from_utf8(body).ok()?;
    let envelope: ApiErrorEnvelope = serde_json::from_str(text).ok()?;
    let payload = envelope.error?;
    Some(ApiErrorInfo {
        message: payload.message,
        kind: payload.kind,
        code: payload.code.map(|code| match code {
            serde_json::Value::String(code) => code,
            other => other.to_string(),
        }),
    })
}

fn is_context_length_exceeded(info: &ApiErrorInfo) -> bool {
    let code_matches = |value: &Option<String>| {
        value
            .as_deref()
            .is_some_and(|value| value.eq_ignore_ascii_case("context_length_exceeded"))
    };
    if code_matches(&info.code) || code_matches(&info.kind) {
        return true;
    }
    info.message.as_deref().is_some_and(|message| {
        let lower = message.to_ascii_lowercase();
        lower.contains("context_length_exceeded")
            || lower.contains("maximum context length")
            || lower.contains("context length exceeded")
            || lower.contains("context limit")
            || lower.contains("exceeds the context")
    })
}

fn classify_status(status: StatusCode, message: String, info: Option<&ApiErrorInfo>) -> ModelError {
    if info.is_some_and(is_context_length_exceeded) {
        return ModelError::ContextLengthExceeded { message };
    }

    let status = status.as_u16();
    match status {
        401 | 403 => ModelError::Auth { status, message },
        429 => ModelError::RateLimit { status, message },
        500..=599 => ModelError::Server { status, message },
        _ => ModelError::Request { status, message },
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut truncated: String = text.chars().take(max_chars).collect();
    truncated.push_str("...");
    truncated
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SecretString {
        SecretString::new("sk-test-secret-key")
    }

    #[test]
    fn endpoint_appends_path_without_dropping_base_path() {
        let url = build_endpoint("https://api.example.com/v1/").expect("valid URL");
        assert_eq!(url.as_str(), "https://api.example.com/v1/chat/completions");

        let url = build_endpoint("https://api.example.com").expect("valid URL");
        assert_eq!(url.as_str(), "https://api.example.com/chat/completions");
    }

    #[test]
    fn endpoint_rejects_invalid_or_credentialed_urls() {
        for bad in [
            "ftp://api.example.com/v1",
            "https://user:pass@api.example.com/v1",
            "https://api.example.com/v1?x=1",
            "https://api.example.com/v1#frag",
            "not a url",
        ] {
            assert!(build_endpoint(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn client_debug_never_prints_the_api_key() {
        let client = ModelClient::new(
            "https://api.example.com/v1",
            key(),
            "test-model",
            ModelClientOptions::default(),
        )
        .expect("client");
        let debug = format!("{client:?}");
        assert!(debug.contains("https://api.example.com/v1/chat/completions"));
        assert!(!debug.contains("sk-test-secret-key"), "{debug}");
    }

    #[test]
    fn error_summary_redacts_key_and_truncates_long_messages() {
        let long = "x".repeat(MAX_ERROR_MESSAGE_CHARS + 10);
        let body = format!(r#"{{"error":{{"message":"bad key sk-test-secret-key {long}"}}}}"#);
        let (message, info) =
            summarize_error_body(StatusCode::UNAUTHORIZED, body.as_bytes(), &key());
        assert!(!message.contains("sk-test-secret-key"));
        assert!(message.contains("[REDACTED]"));
        assert!(message.chars().count() <= MAX_ERROR_MESSAGE_CHARS + 3);
        assert!(matches!(
            classify_status(StatusCode::UNAUTHORIZED, message, info.as_ref()),
            ModelError::Auth { status: 401, .. }
        ));
    }

    #[test]
    fn classifies_context_length_errors() {
        let body = br#"{"error":{"message":"too long","code":"context_length_exceeded"}}"#;
        let (message, info) = summarize_error_body(StatusCode::BAD_REQUEST, body, &key());
        let error = classify_status(StatusCode::BAD_REQUEST, message, info.as_ref());
        assert!(matches!(error, ModelError::ContextLengthExceeded { .. }));
    }

    #[test]
    fn classify_context_limit_message_variants() {
        let body = br#"{"error":{"message":"Input exceeds the context limit (1048568 tokens). Please shorten the input.","code":"InvalidParameter"}}"#;
        let (message, info) = summarize_error_body(StatusCode::BAD_REQUEST, body, &key());
        let error = classify_status(StatusCode::BAD_REQUEST, message, info.as_ref());
        assert!(matches!(error, ModelError::ContextLengthExceeded { .. }));
    }

    #[test]
    fn fallback_error_body_is_used_when_json_is_unavailable() {
        let body = b"   upstream rejected request sk-test-secret-key   ";
        let (message, info) = summarize_error_body(StatusCode::BAD_REQUEST, body, &key());
        assert!(!message.contains("sk-test-secret-key"));
        assert!(message.contains("[REDACTED]"));
        assert!(info.is_none());
        assert!(matches!(
            classify_status(StatusCode::BAD_REQUEST, message, None),
            ModelError::Request { status: 400, .. }
        ));
    }

    #[test]
    fn parses_retry_after_seconds_and_http_dates() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(RETRY_AFTER, "2".parse().expect("header value"));
        assert_eq!(parse_retry_after(&headers), Some(Duration::from_secs(2)));

        let future = SystemTime::now() + Duration::from_secs(30);
        let value = httpdate::fmt_http_date(future);
        headers.insert(RETRY_AFTER, value.parse().expect("header value"));
        let delay = parse_retry_after(&headers).expect("HTTP-date should parse");
        assert!(delay <= Duration::from_secs(31), "{delay:?}");
        assert!(delay >= Duration::from_secs(25), "{delay:?}");

        let past = SystemTime::now() - Duration::from_secs(30);
        let value = httpdate::fmt_http_date(past);
        headers.insert(RETRY_AFTER, value.parse().expect("header value"));
        assert_eq!(parse_retry_after(&headers), Some(Duration::ZERO));

        headers.remove(RETRY_AFTER);
        assert_eq!(parse_retry_after(&headers), None);
    }
}
