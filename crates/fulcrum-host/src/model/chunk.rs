//! OpenAI streaming chunk decoding and response accumulation.

use super::error::ModelError;
use super::types::{ModelResponse, ModelStreamEvent, ModelToolCall, ModelUsage, ToolCallDelta};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Deserialize)]
struct WireChunk {
    #[serde(default)]
    choices: Vec<WireChoice>,
    #[serde(default)]
    usage: Option<WireUsage>,
}

#[derive(Debug, Default, Deserialize)]
struct WireChoice {
    #[serde(default)]
    delta: WireDelta,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct WireDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<WireToolCallDelta>>,
    // Unknown fields such as `reasoning_content` are ignored by serde.
}

#[derive(Debug, Default, Deserialize)]
struct WireToolCallDelta {
    #[serde(default)]
    index: Option<u32>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<WireFunctionDelta>,
}

#[derive(Debug, Default, Deserialize)]
struct WireFunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct WireUsage {
    #[serde(default)]
    prompt_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens: Option<u64>,
    #[serde(default)]
    total_tokens: Option<u64>,
    #[serde(default)]
    prompt_tokens_details: Option<WirePromptTokensDetails>,
}

#[derive(Debug, Default, Deserialize)]
struct WirePromptTokensDetails {
    #[serde(default)]
    cached_tokens: Option<u64>,
}

/// Decodes one SSE `data` payload at a time and remembers the last finish reason until `[DONE]`.
#[derive(Debug, Default)]
pub struct ChatChunkDecoder {
    finish_reason: Option<String>,
}

impl ChatChunkDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Decodes a single non-`[DONE]` SSE data payload into zero or more stream events.
    pub fn decode(&mut self, data: &str) -> Result<Vec<ModelStreamEvent>, ModelError> {
        let chunk: WireChunk = serde_json::from_str(data).map_err(|error| {
            ModelError::Protocol(format!("invalid response chunk JSON: {error}"))
        })?;

        let mut events = Vec::new();
        for choice in chunk.choices {
            if let Some(content) = choice.delta.content {
                if !content.is_empty() {
                    events.push(ModelStreamEvent::TextDelta(content));
                }
            }

            if let Some(tool_calls) = choice.delta.tool_calls {
                for call in tool_calls {
                    let index = call.index.ok_or_else(|| {
                        ModelError::Protocol("tool call delta is missing index".to_owned())
                    })? as usize;
                    let function = call.function.unwrap_or_default();
                    let delta = ToolCallDelta {
                        index,
                        id: call.id,
                        name: function.name,
                        arguments: function.arguments,
                    };
                    if delta.id.is_some() || delta.name.is_some() || delta.arguments.is_some() {
                        events.push(ModelStreamEvent::ToolCallDelta(delta));
                    }
                }
            }

            if let Some(reason) = choice.finish_reason {
                self.finish_reason = Some(reason);
            }
        }

        if let Some(usage) = chunk.usage {
            events.push(ModelStreamEvent::Usage(usage_from_wire(usage)));
        }

        Ok(events)
    }

    /// Consumes the remembered finish reason when `[DONE]` is received.
    pub fn finish_event(&mut self) -> ModelStreamEvent {
        ModelStreamEvent::Finished {
            finish_reason: self.finish_reason.take(),
        }
    }
}

fn usage_from_wire(usage: WireUsage) -> ModelUsage {
    let cached_tokens = usage
        .prompt_tokens_details
        .and_then(|details| details.cached_tokens);
    ModelUsage {
        prompt_tokens: usage.prompt_tokens.unwrap_or(0),
        completion_tokens: usage.completion_tokens.unwrap_or(0),
        total_tokens: usage.total_tokens.unwrap_or(0),
        cached_tokens,
    }
}

#[derive(Debug, Default)]
struct ToolCallBuilder {
    id: String,
    name: String,
    arguments: String,
}

/// Collects stream events into a complete assistant response.
#[derive(Debug, Default)]
pub struct ResponseAccumulator {
    text: String,
    tool_calls: BTreeMap<usize, ToolCallBuilder>,
    usage: Option<ModelUsage>,
    finish_reason: Option<String>,
}

impl ResponseAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn apply(&mut self, event: ModelStreamEvent) {
        match event {
            ModelStreamEvent::TextDelta(delta) => self.text.push_str(&delta),
            ModelStreamEvent::ToolCallDelta(delta) => {
                let builder = self.tool_calls.entry(delta.index).or_default();
                if let Some(id) = delta.id {
                    builder.id.push_str(&id);
                }
                if let Some(name) = delta.name {
                    builder.name.push_str(&name);
                }
                if let Some(arguments) = delta.arguments {
                    builder.arguments.push_str(&arguments);
                }
            }
            ModelStreamEvent::Usage(usage) => self.usage = Some(usage),
            ModelStreamEvent::Finished { finish_reason } => self.finish_reason = finish_reason,
        }
    }

    pub fn finish(self) -> ModelResponse {
        let tool_calls = self
            .tool_calls
            .into_values()
            .map(|builder| ModelToolCall {
                id: builder.id,
                name: builder.name,
                arguments: builder.arguments,
            })
            .collect();
        ModelResponse {
            text: self.text,
            tool_calls,
            usage: self.usage,
            finish_reason: self.finish_reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text_chunk(content: &str) -> String {
        json!({
            "choices": [{
                "index": 0,
                "delta": { "content": content },
                "finish_reason": null
            }]
        })
        .to_string()
    }

    #[test]
    fn accumulates_text_and_finish_reason_into_response() {
        let mut decoder = ChatChunkDecoder::new();
        let mut accumulator = ResponseAccumulator::new();

        for event in decoder.decode(&text_chunk("Hello ")).expect("valid chunk") {
            accumulator.apply(event);
        }
        for event in decoder.decode(&text_chunk("world")).expect("valid chunk") {
            accumulator.apply(event);
        }
        let done_chunk = json!({
            "choices": [{
                "index": 0,
                "delta": {},
                "finish_reason": "stop"
            }]
        })
        .to_string();
        for event in decoder.decode(&done_chunk).expect("valid chunk") {
            accumulator.apply(event);
        }
        accumulator.apply(decoder.finish_event());

        let response = accumulator.finish();
        assert_eq!(response.text, "Hello world");
        assert_eq!(response.finish_reason.as_deref(), Some("stop"));
        assert!(response.tool_calls.is_empty());
        assert!(response.usage.is_none());
    }

    #[test]
    fn assembles_interleaved_tool_call_fragments_by_index() {
        let mut decoder = ChatChunkDecoder::new();
        let mut accumulator = ResponseAccumulator::new();

        let chunks = [
            json!({
                "choices": [{
                    "delta": {
                        "content": "Checking files. ",
                        "tool_calls": [
                            { "index": 0, "id": "call_", "function": { "name": "re", "arguments": "{\"pa" } },
                            { "index": 1, "id": "call_b", "function": { "name": "glob", "arguments": "{\"pattern\":" } }
                        ]
                    }
                }]
            }),
            json!({
                "choices": [{
                    "delta": {
                        "tool_calls": [
                            { "index": 1, "function": { "arguments": "\"*.rs\"}" } },
                            { "index": 0, "id": "a", "function": { "name": "ad", "arguments": "th\":\"src/main.rs\"}" } }
                        ]
                    }
                }]
            }),
            json!({
                "choices": [{ "delta": {}, "finish_reason": "tool_calls" }]
            }),
        ];

        for chunk in chunks {
            for event in decoder.decode(&chunk.to_string()).expect("valid chunk") {
                accumulator.apply(event);
            }
        }
        accumulator.apply(decoder.finish_event());

        let response = accumulator.finish();
        assert_eq!(response.text, "Checking files. ");
        assert_eq!(response.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(
            response.tool_calls,
            vec![
                ModelToolCall {
                    id: "call_a".to_owned(),
                    name: "read".to_owned(),
                    arguments: "{\"path\":\"src/main.rs\"}".to_owned(),
                },
                ModelToolCall {
                    id: "call_b".to_owned(),
                    name: "glob".to_owned(),
                    arguments: "{\"pattern\":\"*.rs\"}".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn decodes_usage_with_empty_choices_and_preserves_finish_reason() {
        let mut decoder = ChatChunkDecoder::new();
        let finish_chunk = json!({
            "choices": [{ "delta": {}, "finish_reason": "stop" }]
        })
        .to_string();
        assert!(
            decoder
                .decode(&finish_chunk)
                .expect("valid chunk")
                .is_empty()
        );

        let usage_chunk = json!({
            "choices": [],
            "usage": {
                "prompt_tokens": 120,
                "completion_tokens": 30,
                "total_tokens": 150,
                "prompt_tokens_details": { "cached_tokens": 100 }
            }
        })
        .to_string();
        let events = decoder.decode(&usage_chunk).expect("valid chunk");
        assert_eq!(
            events,
            vec![ModelStreamEvent::Usage(ModelUsage {
                prompt_tokens: 120,
                completion_tokens: 30,
                total_tokens: 150,
                cached_tokens: Some(100),
            })]
        );
        assert_eq!(
            decoder.finish_event(),
            ModelStreamEvent::Finished {
                finish_reason: Some("stop".to_owned())
            }
        );
    }

    #[test]
    fn ignores_reasoning_content_unknown_fields_and_empty_content() {
        let mut decoder = ChatChunkDecoder::new();
        let chunk = json!({
            "id": "chatcmpl-1",
            "object": "chat.completion.chunk",
            "created": 123,
            "model": "test-model",
            "system_fingerprint": "fp_1",
            "choices": [{
                "index": 0,
                "delta": {
                    "role": "assistant",
                    "content": null,
                    "reasoning_content": "hidden thinking",
                    "provider_extension": { "a": 1 }
                },
                "finish_reason": null
            }]
        })
        .to_string();
        assert!(decoder.decode(&chunk).expect("valid chunk").is_empty());

        let empty_content = json!({
            "choices": [{ "delta": { "content": "" } }]
        })
        .to_string();
        assert!(
            decoder
                .decode(&empty_content)
                .expect("valid chunk")
                .is_empty()
        );
    }

    #[test]
    fn missing_tool_call_index_and_invalid_json_are_protocol_errors() {
        let mut decoder = ChatChunkDecoder::new();
        let missing_index = json!({
            "choices": [{
                "delta": { "tool_calls": [{ "id": "call_1", "function": { "name": "read" } }] }
            }]
        })
        .to_string();
        let error = decoder.decode(&missing_index).expect_err("missing index");
        assert!(
            matches!(&error, ModelError::Protocol(message) if message.contains("missing index")),
            "{error}"
        );

        let error = decoder.decode("{not json").expect_err("invalid JSON");
        assert!(
            matches!(&error, ModelError::Protocol(message) if message.contains("JSON")),
            "{error}"
        );
    }
}
