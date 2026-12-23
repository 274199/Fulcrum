//! Pure-ish event reducer: protocol events in, view state out.

use crate::clock::Clock;
use crate::model::{
    ApprovalResolution, AssistantStatus, DiffOutcome, FileCompletionsView, InputAcceptedView,
    Screen, ToolBlockStatus, TranscriptEntry, UiError, UiState,
};
use agent_protocol::{HostEvent, PROTOCOL_VERSION};

pub fn apply_event(
    state: &mut UiState,
    event: HostEvent,
    clock: &dyn Clock,
) -> Result<(), UiError> {
    match event {
        HostEvent::HostReady { host } => {
            if host.protocol_version != PROTOCOL_VERSION {
                return Err(UiError::ProtocolVersionMismatch {
                    expected: PROTOCOL_VERSION,
                    actual: host.protocol_version,
                });
            }
            state.host = Some(host);
            state.screen = Screen::Home;
        }
        HostEvent::InputAccepted { request_id, mode } => {
            state.last_input_accepted = Some(InputAcceptedView { request_id, mode });
        }
        HostEvent::QueuedInputsUpdated { items } => {
            state.queue = items;
        }
        HostEvent::SessionTitleUpdated { title } => {
            state.title = Some(title);
        }
        HostEvent::SessionReset { request_id } => {
            state.reset_session(request_id);
        }
        HostEvent::TurnStarted {
            session_id,
            turn_id,
        } => {
            state.screen = Screen::Session;
            state.session_id = Some(session_id);
            state.active_turn = Some(turn_id);
            state.turn_started_at = Some(clock.now());
            state.last_cancelled_turn = None;
        }
        HostEvent::AssistantStarted {
            session_id: _,
            turn_id,
            message_id,
        } => {
            state.transcript.push(TranscriptEntry::Assistant {
                turn_id,
                message_id,
                text: String::new(),
                status: AssistantStatus::Streaming,
                finish_reason: None,
                duration_ms: None,
                tokens_per_second: None,
            });
        }
        HostEvent::AssistantDelta {
            session_id: _,
            turn_id,
            message_id,
            delta,
        } => {
            let entry = state.transcript.iter_mut().rev().find(|entry| match entry {
                TranscriptEntry::Assistant { message_id: id, .. } => {
                    id.as_str() == message_id.as_str()
                }
                _ => false,
            });
            if let Some(TranscriptEntry::Assistant { text, .. }) = entry {
                text.push_str(&delta);
            } else {
                state.transcript.push(TranscriptEntry::Assistant {
                    turn_id,
                    message_id,
                    text: delta,
                    status: AssistantStatus::Streaming,
                    finish_reason: None,
                    duration_ms: None,
                    tokens_per_second: None,
                });
            }
        }
        HostEvent::AssistantFinished {
            session_id: _,
            turn_id,
            message_id,
            reason,
            duration_ms,
            tokens_per_second,
        } => {
            let status = match reason {
                agent_protocol::AssistantFinishReason::Completed => AssistantStatus::Completed,
                agent_protocol::AssistantFinishReason::Interrupted => AssistantStatus::Interrupted,
                agent_protocol::AssistantFinishReason::Failed => AssistantStatus::Failed,
            };
            let entry = state.transcript.iter_mut().rev().find(|entry| match entry {
                TranscriptEntry::Assistant { message_id: id, .. } => {
                    id.as_str() == message_id.as_str()
                }
                _ => false,
            });
            if let Some(TranscriptEntry::Assistant {
                status: entry_status,
                finish_reason,
                duration_ms: entry_duration,
                tokens_per_second: entry_tps,
                ..
            }) = entry
            {
                *entry_status = status;
                *finish_reason = Some(reason);
                *entry_duration = Some(duration_ms);
                *entry_tps = tokens_per_second;
            } else {
                state.transcript.push(TranscriptEntry::Assistant {
                    turn_id,
                    message_id,
                    text: String::new(),
                    status,
                    finish_reason: Some(reason),
                    duration_ms: Some(duration_ms),
                    tokens_per_second,
                });
            }
        }
        HostEvent::ToolCallStarted {
            session_id: _,
            turn_id,
            tool_call_id,
            tool_name,
            summary,
        } => {
            state.transcript.push(TranscriptEntry::Tool {
                turn_id,
                tool_call_id,
                tool_name,
                summary,
                streamed_output: String::new(),
                status: ToolBlockStatus::Running,
                result: None,
            });
        }
        HostEvent::ToolOutput {
            tool_call_id,
            chunk,
        } => {
            let entry = state.transcript.iter_mut().rev().find(|entry| match entry {
                TranscriptEntry::Tool {
                    tool_call_id: id, ..
                } => id.as_str() == tool_call_id.as_str(),
                _ => false,
            });
            if let Some(TranscriptEntry::Tool {
                streamed_output, ..
            }) = entry
            {
                streamed_output.push_str(&chunk);
            }
        }
        HostEvent::ToolFinished {
            session_id: _,
            turn_id,
            result,
        } => {
            let entry = state.transcript.iter_mut().rev().find(|entry| match entry {
                TranscriptEntry::Tool {
                    tool_call_id: id, ..
                } => id.as_str() == result.tool_call_id.as_str(),
                _ => false,
            });
            if let Some(TranscriptEntry::Tool {
                status,
                result: entry_result,
                ..
            }) = entry
            {
                *status = ToolBlockStatus::from(result.status);
                *entry_result = Some(result);
            } else {
                state.transcript.push(TranscriptEntry::Tool {
                    turn_id,
                    tool_call_id: result.tool_call_id.clone(),
                    tool_name: result.tool_name,
                    summary: result.summary.clone(),
                    streamed_output: String::new(),
                    status: ToolBlockStatus::from(result.status),
                    result: Some(result),
                });
            }
        }
        HostEvent::ContextUpdated { context } => {
            state.context = Some(context);
        }
        HostEvent::TodoUpdated { items } => {
            state.todos = items;
        }
        HostEvent::FileChangesUpdated { files } => {
            state.files = files;
        }
        HostEvent::ApprovalRequested { request } => {
            state.approval = Some(request);
        }
        HostEvent::ApprovalResolved {
            approval_id,
            decision,
        } => {
            if state
                .approval
                .as_ref()
                .is_some_and(|request| request.approval_id == approval_id)
            {
                state.approval = None;
            }
            state.approval_resolutions.push(ApprovalResolution {
                approval_id,
                decision,
            });
        }
        HostEvent::FileCompletionsUpdated {
            request_id,
            candidates,
            truncated,
        } => {
            state.completions = Some(FileCompletionsView {
                request_id,
                candidates,
                truncated,
            });
        }
        HostEvent::FileDiffReady { request_id, diff } => {
            state.diffs.insert(request_id, DiffOutcome::Ready(diff));
        }
        HostEvent::FileDiffFailed { request_id, error } => {
            state.diffs.insert(request_id, DiffOutcome::Failed(error));
        }
        HostEvent::TurnCancelled {
            session_id: _,
            turn_id,
        } => {
            state.last_cancelled_turn = Some(turn_id);
        }
        HostEvent::Completed {
            session_id,
            turn_id,
            status,
        } => {
            state.session_id = Some(session_id);
            if state.active_turn.as_ref() == Some(&turn_id) {
                state.active_turn = None;
                state.turn_started_at = None;
            }
            state.last_completion = Some(status);
            state.last_completion_turn = Some(turn_id);
        }
        HostEvent::Error { error } => {
            state.errors.push(error.clone());
            state.transcript.push(TranscriptEntry::Error { error });
        }
    }
    Ok(())
}
