//! Agent Loop: model iteration, tool execution, history transactions, and protocol events.

use crate::config::{RuntimeConfig, ToolsConfig};
use crate::model::{
    ChatMessage, ModelClient, ModelError, ModelRequest, ModelResponse, ModelStreamEvent,
    ModelToolCall, ModelUsage, ResponseAccumulator,
};
use crate::prompt::build_system_prompt;
use crate::tools::{
    ApprovalHandler, ApprovalOutcome, ApprovalPrompt, OutputHandler, ToolContext, ToolRegistry,
    ToolResult, ToolStatus,
};
use agent_protocol::{
    AssistantFinishReason, CompletionStatus, ContextView, ErrorCategory, HostErrorView, HostEvent,
    MessageId, SessionId, TodoItem, TodoStatus, ToolCallId, ToolName, ToolResultBody,
    ToolResultView, ToolRunStatus, ToolStats, TurnId, UsageSource,
};
use serde::Deserialize;
use serde_json::Value;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

pub(crate) struct InternalApprovalRequest {
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub tool_call_id: ToolCallId,
    pub prompt: ApprovalPrompt,
    pub reply: oneshot::Sender<ApprovalOutcome>,
}

pub(crate) struct TurnFinished {
    pub turn_id: TurnId,
    pub history: Vec<ChatMessage>,
    pub status: CompletionStatus,
    pub unhandled_steers: Vec<agent_protocol::QueuedInputView>,
}

pub(crate) struct SteerInbox {
    state: Mutex<(bool, Vec<agent_protocol::QueuedInputView>)>,
}

impl Default for SteerInbox {
    fn default() -> Self {
        Self {
            state: Mutex::new((true, Vec::new())),
        }
    }
}

impl SteerInbox {
    pub fn push(
        &self,
        input: agent_protocol::QueuedInputView,
    ) -> Result<(), agent_protocol::QueuedInputView> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !state.0 {
            return Err(input);
        }
        state.1.push(input);
        Ok(())
    }

    fn take(&self) -> Vec<agent_protocol::QueuedInputView> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut state.1)
    }

    fn close(&self) -> Vec<agent_protocol::QueuedInputView> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.0 = false;
        std::mem::take(&mut state.1)
    }
}

#[derive(Clone)]
pub(crate) struct AgentRuntime {
    pub model: Arc<ModelClient>,
    pub registry: ToolRegistry,
    pub project_root: PathBuf,
    pub tools: ToolsConfig,
    pub runtime: RuntimeConfig,
    pub max_iterations: u32,
    pub context_window: u64,
}

pub(crate) struct TurnInput {
    pub runtime: Arc<AgentRuntime>,
    pub session_id: SessionId,
    pub turn_id: TurnId,
    /// Conversation history including the current user message.
    pub history: Vec<ChatMessage>,
    pub cancel: CancellationToken,
    pub event_tx: mpsc::Sender<HostEvent>,
    pub approval_tx: mpsc::Sender<InternalApprovalRequest>,
    pub steer_inbox: Arc<SteerInbox>,
    pub tracker_tx: mpsc::Sender<()>,
    pub todos: Arc<Mutex<Vec<TodoItem>>>,
}

struct ApprovalBridge {
    session_id: SessionId,
    turn_id: TurnId,
    tool_call_id: ToolCallId,
    approval_tx: mpsc::Sender<InternalApprovalRequest>,
}

struct ToolOutputBridge {
    tool_call_id: ToolCallId,
    event_tx: mpsc::Sender<HostEvent>,
}

impl OutputHandler for ToolOutputBridge {
    fn output_chunk(&self, chunk: &str) {
        if chunk.is_empty() {
            return;
        }
        // Streaming output is best-effort and coalescible; never block the tool runtime or drop
        // the authoritative final result when the client event channel is temporarily full.
        let _ = self.event_tx.try_send(HostEvent::ToolOutput {
            tool_call_id: self.tool_call_id.clone(),
            chunk: chunk.to_owned(),
        });
    }
}

impl ApprovalHandler for ApprovalBridge {
    fn request_approval<'a>(
        &'a self,
        prompt: ApprovalPrompt,
    ) -> Pin<Box<dyn Future<Output = ApprovalOutcome> + Send + 'a>> {
        let approval_tx = self.approval_tx.clone();
        let session_id = self.session_id.clone();
        let turn_id = self.turn_id.clone();
        let tool_call_id = self.tool_call_id.clone();
        Box::pin(async move {
            let (reply, reply_rx) = oneshot::channel();
            let request = InternalApprovalRequest {
                session_id,
                turn_id,
                tool_call_id,
                prompt,
                reply,
            };
            if approval_tx.send(request).await.is_err() {
                return ApprovalOutcome::Denied;
            }
            reply_rx.await.unwrap_or(ApprovalOutcome::Denied)
        })
    }
}

pub(crate) async fn run_turn(input: TurnInput) -> TurnFinished {
    let TurnInput {
        runtime,
        session_id,
        turn_id,
        mut history,
        cancel,
        event_tx,
        approval_tx,
        steer_inbox,
        tracker_tx,
        todos,
    } = input;

    let system_prompt = build_system_prompt(&runtime.project_root, &runtime.runtime);
    let mut status = CompletionStatus::Failed;

    'turn: for iteration in 1..=runtime.max_iterations {
        for input in steer_inbox.take() {
            history.push(ChatMessage::user(input.text));
        }
        if cancel.is_cancelled() {
            let _ = event_tx
                .send(HostEvent::TurnCancelled {
                    session_id: session_id.clone(),
                    turn_id: turn_id.clone(),
                })
                .await;
            status = CompletionStatus::Cancelled;
            break 'turn;
        }

        let message_id = MessageId::new(format!("{}-m{}", turn_id.as_str(), iteration));
        let mut messages = Vec::with_capacity(history.len() + 1);
        messages.push(ChatMessage::system(system_prompt.clone()));
        messages.extend(history.iter().cloned());
        let request = ModelRequest::new(messages).with_tools(runtime.registry.definitions());

        let stream_started = Instant::now();
        let mut stream = match runtime.model.start_stream(&request, cancel.clone()).await {
            Ok(stream) => stream,
            Err(ModelError::Cancelled) => {
                let _ = event_tx
                    .send(HostEvent::TurnCancelled {
                        session_id: session_id.clone(),
                        turn_id: turn_id.clone(),
                    })
                    .await;
                status = CompletionStatus::Cancelled;
                break 'turn;
            }
            Err(error) => {
                let _ = event_tx
                    .send(HostEvent::Error {
                        error: model_error_view(&error),
                    })
                    .await;
                status = CompletionStatus::Failed;
                break 'turn;
            }
        };

        let _ = event_tx
            .send(HostEvent::AssistantStarted {
                session_id: session_id.clone(),
                turn_id: turn_id.clone(),
                message_id: message_id.clone(),
            })
            .await;

        let mut accumulator = ResponseAccumulator::new();
        let mut stream_error: Option<ModelError> = None;
        let mut stream_cancelled = false;
        loop {
            match stream.next_event().await {
                Ok(Some(ModelStreamEvent::TextDelta(delta))) => {
                    let _ = event_tx
                        .send(HostEvent::AssistantDelta {
                            session_id: session_id.clone(),
                            turn_id: turn_id.clone(),
                            message_id: message_id.clone(),
                            delta: delta.clone(),
                        })
                        .await;
                    accumulator.apply(ModelStreamEvent::TextDelta(delta));
                }
                Ok(Some(event)) => accumulator.apply(event),
                Ok(None) => break,
                Err(ModelError::Cancelled) => {
                    stream_cancelled = true;
                    break;
                }
                Err(error) => {
                    stream_error = Some(error);
                    break;
                }
            }
        }
        let model_duration = stream_started.elapsed();
        let duration_ms = model_duration.as_millis() as u64;

        if stream_cancelled || cancel.is_cancelled() {
            let _ = event_tx
                .send(HostEvent::AssistantFinished {
                    session_id: session_id.clone(),
                    turn_id: turn_id.clone(),
                    message_id,
                    reason: AssistantFinishReason::Interrupted,
                    duration_ms,
                    tokens_per_second: None,
                })
                .await;
            let _ = event_tx
                .send(HostEvent::TurnCancelled {
                    session_id: session_id.clone(),
                    turn_id: turn_id.clone(),
                })
                .await;
            status = CompletionStatus::Cancelled;
            break 'turn;
        }
        if let Some(error) = stream_error {
            let _ = event_tx
                .send(HostEvent::AssistantFinished {
                    session_id: session_id.clone(),
                    turn_id: turn_id.clone(),
                    message_id,
                    reason: AssistantFinishReason::Failed,
                    duration_ms,
                    tokens_per_second: None,
                })
                .await;
            let _ = event_tx
                .send(HostEvent::Error {
                    error: model_error_view(&error),
                })
                .await;
            status = CompletionStatus::Failed;
            break 'turn;
        }

        let response = accumulator.finish();
        if let Some(items) = parse_todo_checklist(&response.text) {
            let changed = {
                let mut current = todos
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if *current == items {
                    false
                } else {
                    *current = items.clone();
                    true
                }
            };
            if changed {
                let _ = event_tx.send(HostEvent::TodoUpdated { items }).await;
            }
        }
        let tokens_per_second = tokens_per_second(response.usage, model_duration);
        let context = context_view(
            response.usage,
            &system_prompt,
            &history,
            Some(&response),
            runtime.context_window,
        );
        let _ = event_tx.send(HostEvent::ContextUpdated { context }).await;

        if response.tool_calls.is_empty() {
            let mut steered = false;
            for input in steer_inbox.take() {
                if !steered {
                    history.push(ChatMessage::assistant(response.text.clone()));
                    steered = true;
                }
                history.push(ChatMessage::user(input.text));
            }
            let _ = event_tx
                .send(HostEvent::AssistantFinished {
                    session_id: session_id.clone(),
                    turn_id: turn_id.clone(),
                    message_id,
                    reason: AssistantFinishReason::Completed,
                    duration_ms,
                    tokens_per_second,
                })
                .await;
            if steered {
                if iteration >= runtime.max_iterations {
                    status = CompletionStatus::MaxIterations;
                    break 'turn;
                }
                continue 'turn;
            }
            history.push(ChatMessage::assistant(response.text.clone()));
            status = CompletionStatus::Completed;
            break 'turn;
        }

        let normalized_tool_calls: Vec<ModelToolCall> = response
            .tool_calls
            .iter()
            .enumerate()
            .map(|(index, call)| {
                if call.id.trim().is_empty() {
                    ModelToolCall {
                        id: format!("{}-call{}", turn_id.as_str(), index + 1),
                        name: call.name.clone(),
                        arguments: call.arguments.clone(),
                    }
                } else {
                    call.clone()
                }
            })
            .collect();
        let assistant_message = ChatMessage::assistant_tool_calls(
            if response.text.is_empty() {
                None
            } else {
                Some(response.text.clone())
            },
            &normalized_tool_calls,
        );
        let mut pending_tool_messages: Vec<ChatMessage> = Vec::new();
        let mut cancelled_during_tools = false;

        for tool_call in &normalized_tool_calls {
            if cancel.is_cancelled() {
                cancelled_during_tools = true;
                break;
            }

            let call_id = tool_call.id.clone();
            let protocol_call_id = ToolCallId::from(call_id.clone());
            let protocol_name = protocol_tool_name(&tool_call.name);
            let parsed_args = parse_tool_arguments(&tool_call.name, &tool_call.arguments);
            let summary = summarize_tool_call(&tool_call.name, parsed_args.as_ref().ok());

            if let Some(tool_name) = protocol_name {
                let _ = event_tx
                    .send(HostEvent::ToolCallStarted {
                        session_id: session_id.clone(),
                        turn_id: turn_id.clone(),
                        tool_call_id: protocol_call_id.clone(),
                        tool_name,
                        summary: summary.clone(),
                    })
                    .await;
            }

            tracing::info!(tool = %tool_call.name, "tool started");
            let started = Instant::now();
            let result = match parsed_args {
                Ok(arguments) => match protocol_name {
                    Some(_) => {
                        let tool_context = ToolContext::new(
                            runtime.project_root.clone(),
                            runtime.tools.clone(),
                            runtime.runtime.max_model_output_bytes,
                            cancel.clone(),
                        )
                        .with_runtime(runtime.runtime.clone())
                        .with_approval_handler(Arc::new(ApprovalBridge {
                            session_id: session_id.clone(),
                            turn_id: turn_id.clone(),
                            tool_call_id: protocol_call_id.clone(),
                            approval_tx: approval_tx.clone(),
                        }))
                        .with_output_handler(Arc::new(ToolOutputBridge {
                            tool_call_id: protocol_call_id.clone(),
                            event_tx: event_tx.clone(),
                        }));
                        runtime
                            .registry
                            .execute(&tool_call.name, arguments, &tool_context)
                            .await
                    }
                    None => ToolResult::error(format!("unknown tool: {}", tool_call.name)),
                },
                Err(message) => ToolResult::error(message),
            };
            let tool_duration = started.elapsed();
            tracing::info!(
                tool = %tool_call.name,
                status = ?result.status,
                duration_ms = tool_duration.as_millis() as u64,
                "tool finished"
            );
            let _ = tracker_tx.try_send(());

            if cancel.is_cancelled() || result.status == ToolStatus::Cancelled {
                if let Some(tool_name) = protocol_name {
                    let _ = event_tx
                        .send(HostEvent::ToolFinished {
                            session_id: session_id.clone(),
                            turn_id: turn_id.clone(),
                            result: build_tool_result_view(
                                protocol_call_id,
                                tool_name,
                                &tool_call.name,
                                &result,
                                tool_duration,
                                &summary,
                            ),
                        })
                        .await;
                }
                cancelled_during_tools = true;
                break;
            }

            if let Some(tool_name) = protocol_name {
                let _ = event_tx
                    .send(HostEvent::ToolFinished {
                        session_id: session_id.clone(),
                        turn_id: turn_id.clone(),
                        result: build_tool_result_view(
                            protocol_call_id,
                            tool_name,
                            &tool_call.name,
                            &result,
                            tool_duration,
                            &summary,
                        ),
                    })
                    .await;
            }

            pending_tool_messages.push(ChatMessage::tool(call_id, result.content));
        }

        if cancelled_during_tools || cancel.is_cancelled() {
            let _ = event_tx
                .send(HostEvent::AssistantFinished {
                    session_id: session_id.clone(),
                    turn_id: turn_id.clone(),
                    message_id,
                    reason: AssistantFinishReason::Interrupted,
                    duration_ms,
                    tokens_per_second,
                })
                .await;
            let _ = event_tx
                .send(HostEvent::TurnCancelled {
                    session_id: session_id.clone(),
                    turn_id: turn_id.clone(),
                })
                .await;
            status = CompletionStatus::Cancelled;
            break 'turn;
        }

        // The assistant tool_calls message and every tool result are committed as one group.
        history.push(assistant_message);
        history.extend(pending_tool_messages);
        let _ = event_tx
            .send(HostEvent::AssistantFinished {
                session_id: session_id.clone(),
                turn_id: turn_id.clone(),
                message_id,
                reason: AssistantFinishReason::Completed,
                duration_ms,
                tokens_per_second,
            })
            .await;

        if iteration >= runtime.max_iterations {
            status = CompletionStatus::MaxIterations;
            break 'turn;
        }
    }

    let _ = event_tx
        .send(HostEvent::Completed {
            session_id,
            turn_id: turn_id.clone(),
            status,
        })
        .await;

    let unhandled_steers = steer_inbox.close();
    let _ = tracker_tx.try_send(());
    TurnFinished {
        turn_id,
        history,
        status,
        unhandled_steers,
    }
}

fn parse_tool_arguments(name: &str, arguments: &str) -> Result<Value, String> {
    if name.trim().is_empty() {
        return Err("invalid tool call: missing tool name".to_owned());
    }
    if arguments.trim().is_empty() {
        return Err(format!(
            "invalid arguments for tool \"{name}\": missing arguments"
        ));
    }
    serde_json::from_str(arguments)
        .map_err(|error| format!("invalid arguments for tool \"{name}\": {error}"))
}

fn protocol_tool_name(name: &str) -> Option<ToolName> {
    match name {
        "read" => Some(ToolName::Read),
        "glob" => Some(ToolName::Glob),
        "grep" => Some(ToolName::Grep),
        "edit" => Some(ToolName::Edit),
        "write" => Some(ToolName::Write),
        "patch" => Some(ToolName::Patch),
        "shell" => Some(ToolName::Shell),
        _ => None,
    }
}

fn summarize_tool_call(name: &str, arguments: Option<&Value>) -> String {
    let summary = match name {
        "shell" => arguments
            .and_then(|value| value.get("command"))
            .and_then(Value::as_str)
            .map(|command| format!("$ {command}"))
            .unwrap_or_else(|| "shell".to_owned()),
        "read" | "edit" | "write" => arguments
            .and_then(|value| value.get("path"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| name.to_owned()),
        _ => name.to_owned(),
    };
    truncate_chars(&summary, 200)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut truncated: String = text.chars().take(max_chars).collect();
    truncated.push('…');
    truncated
}

fn tokens_per_second(usage: Option<ModelUsage>, duration: Duration) -> Option<f64> {
    let usage = usage?;
    let seconds = duration.as_secs_f64();
    if usage.completion_tokens == 0 || seconds <= 0.0 {
        None
    } else {
        Some(usage.completion_tokens as f64 / seconds)
    }
}

fn context_view(
    usage: Option<ModelUsage>,
    system_prompt: &str,
    history: &[ChatMessage],
    response: Option<&ModelResponse>,
    context_window: u64,
) -> ContextView {
    if let Some(usage) = usage {
        let tokens = if usage.total_tokens > 0 {
            usage.total_tokens
        } else {
            usage.prompt_tokens + usage.completion_tokens
        };
        let used_percent = if context_window > 0 {
            Some(tokens as f64 / context_window as f64 * 100.0)
        } else {
            None
        };
        return ContextView {
            tokens,
            used_percent,
            source: UsageSource::Reported,
            context_window,
            cached_tokens: usage.cached_tokens,
            cost_usd: None,
        };
    }

    let mut bytes = system_prompt.len();
    if let Ok(serialized) = serde_json::to_string(history) {
        bytes += serialized.len();
    }
    if let Some(response) = response {
        bytes += response.text.len();
        for call in &response.tool_calls {
            bytes += call.name.len() + call.arguments.len() + call.id.len();
        }
    }
    let tokens = ((bytes / 4).max(1)) as u64;
    ContextView {
        tokens,
        used_percent: None,
        source: UsageSource::Estimated,
        context_window,
        cached_tokens: None,
        cost_usd: None,
    }
}

fn model_error_view(error: &ModelError) -> HostErrorView {
    match error {
        ModelError::Configuration(message) => HostErrorView {
            category: ErrorCategory::Config,
            message: message.clone(),
            retryable: false,
            details: None,
        },
        ModelError::Auth { message, .. } => HostErrorView {
            category: ErrorCategory::Auth,
            message: message.clone(),
            retryable: false,
            details: None,
        },
        ModelError::RateLimit { message, .. } => HostErrorView {
            category: ErrorCategory::RateLimit,
            message: message.clone(),
            retryable: true,
            details: None,
        },
        ModelError::Request { message, .. } => HostErrorView {
            category: ErrorCategory::Protocol,
            message: message.clone(),
            retryable: false,
            details: None,
        },
        ModelError::Server { message, .. } => HostErrorView {
            category: ErrorCategory::Internal,
            message: message.clone(),
            retryable: true,
            details: None,
        },
        ModelError::ContextLengthExceeded { message } => HostErrorView {
            category: ErrorCategory::ContextLengthExceeded,
            message: "上下文已满，请新建会话或缩小任务范围".to_owned(),
            retryable: false,
            details: Some(message.clone()),
        },
        ModelError::Network(message) => HostErrorView {
            category: ErrorCategory::Network,
            message: message.clone(),
            retryable: true,
            details: None,
        },
        ModelError::Protocol(message) => HostErrorView {
            category: ErrorCategory::Protocol,
            message: message.clone(),
            retryable: false,
            details: None,
        },
        ModelError::Cancelled => HostErrorView {
            category: ErrorCategory::Internal,
            message: "request cancelled".to_owned(),
            retryable: false,
            details: None,
        },
    }
}

fn build_tool_result_view(
    tool_call_id: ToolCallId,
    tool_name: ToolName,
    raw_name: &str,
    result: &ToolResult,
    duration: Duration,
    summary: &str,
) -> ToolResultView {
    let status = match result.status {
        ToolStatus::Success => ToolRunStatus::Success,
        ToolStatus::Error => ToolRunStatus::Error,
        ToolStatus::Cancelled => ToolRunStatus::Cancelled,
        ToolStatus::TimedOut => ToolRunStatus::TimedOut,
    };
    let duration_ms = duration.as_millis() as u64;

    if raw_name == "shell" {
        if let Ok(payload) = serde_json::from_str::<ShellResultPayload>(&result.content) {
            let stats = ToolStats {
                exit_code: payload.exit_code,
                truncated: payload.truncated,
                timed_out: payload.timed_out,
                ..ToolStats::default()
            };
            return ToolResultView {
                tool_call_id,
                tool_name,
                status,
                duration_ms,
                summary: summary.to_owned(),
                stats,
                body: ToolResultBody::Shell {
                    exit_code: payload.exit_code,
                    output: payload.output,
                    timed_out: payload.timed_out,
                    truncated: payload.truncated,
                    wall_time_seconds: payload.wall_time_seconds,
                },
                error: payload.error,
            };
        }
    }

    match status {
        ToolRunStatus::Success => {
            let body = if matches!(tool_name, ToolName::Read) {
                ToolResultBody::Read {
                    content: result.content.clone(),
                    line_range: None,
                }
            } else {
                ToolResultBody::Text {
                    content: result.content.clone(),
                }
            };
            ToolResultView {
                tool_call_id,
                tool_name,
                status,
                duration_ms,
                summary: summary.to_owned(),
                stats: ToolStats::default(),
                body,
                error: None,
            }
        }
        _ => ToolResultView {
            tool_call_id,
            tool_name,
            status,
            duration_ms,
            summary: summary.to_owned(),
            stats: ToolStats::default(),
            body: ToolResultBody::Empty,
            error: Some(result.content.clone()),
        },
    }
}

#[derive(Debug, Deserialize)]
struct ShellResultPayload {
    #[serde(rename = "exitCode")]
    exit_code: Option<i32>,
    #[serde(default)]
    output: String,
    #[serde(rename = "timedOut", default)]
    timed_out: bool,
    #[serde(default)]
    truncated: bool,
    #[serde(rename = "wallTimeSeconds", default)]
    wall_time_seconds: f64,
    #[serde(default)]
    error: Option<String>,
}

/// Extracts Markdown checklist items from an assistant message. Returns `None` when the message
/// contains no checklist so the previous display state is retained.
fn parse_todo_checklist(text: &str) -> Option<Vec<TodoItem>> {
    let mut items = Vec::new();
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let Some(marker) = trimmed.chars().next() else {
            continue;
        };
        if !matches!(marker, '-' | '*' | '+') {
            continue;
        }
        let rest = trimmed[marker.len_utf8()..].trim_start();
        let bytes = rest.as_bytes();
        if bytes.len() < 3 || bytes[0] != b'[' || bytes[2] != b']' {
            continue;
        }
        let status = match bytes[1] {
            b' ' => TodoStatus::Pending,
            b'x' | b'X' => TodoStatus::Completed,
            b'~' => TodoStatus::InProgress,
            b'-' => TodoStatus::Cancelled,
            _ => continue,
        };
        let item_text = rest[3..].trim();
        if item_text.is_empty() {
            continue;
        }
        items.push(TodoItem {
            text: item_text.to_owned(),
            status,
        });
    }
    (!items.is_empty()).then_some(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_markdown_checklist_statuses_in_order() {
        let text = "Plan:\n- [ ] inspect\n* [x] implement\n+ [~] test\n  - [-] deploy\n```md\n- [ ] ignored in fence\n```\n- [ ] verify";
        let items = parse_todo_checklist(text).expect("checklist");
        let summary: Vec<(&str, TodoStatus)> = items
            .iter()
            .map(|item| (item.text.as_str(), item.status))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("inspect", TodoStatus::Pending),
                ("implement", TodoStatus::Completed),
                ("test", TodoStatus::InProgress),
                ("deploy", TodoStatus::Cancelled),
                ("verify", TodoStatus::Pending),
            ]
        );
        assert!(parse_todo_checklist("no checklist here").is_none());
    }
}
