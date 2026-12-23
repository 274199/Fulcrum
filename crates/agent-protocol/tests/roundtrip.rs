use agent_protocol::*;
use serde_json::json;

fn session_id() -> SessionId {
    SessionId::from("sess-1")
}

fn turn_id() -> TurnId {
    TurnId::from("turn-1")
}

fn request_id() -> RequestId {
    RequestId::from("req-1")
}

fn message_id() -> MessageId {
    MessageId::from("msg-1")
}

fn tool_call_id() -> ToolCallId {
    ToolCallId::from("call-1")
}

fn approval_id() -> ApprovalId {
    ApprovalId::from("approval-1")
}

fn diff_request_id() -> DiffRequestId {
    DiffRequestId::from("diff-1")
}

fn sample_commands() -> Vec<HostCommand> {
    vec![
        HostCommand::SubmitInput {
            request_id: request_id(),
            text: "fix the failing test".to_owned(),
            mode: SubmitMode::SendOrSteer,
        },
        HostCommand::Interrupt {
            request_id: RequestId::from("req-2"),
        },
        HostCommand::ResolveApproval {
            approval_id: approval_id(),
            decision: ApprovalDecision::Cancel,
        },
        HostCommand::Retry {
            request_id: RequestId::from("req-3"),
            turn_id: Some(turn_id()),
        },
        HostCommand::RequestDiff {
            request_id: diff_request_id(),
            scope: DiffScope::LastTurn,
            file: Some("src/main.rs".to_owned()),
        },
        HostCommand::RequestFileCompletions {
            request_id: RequestId::from("req-4"),
            query: "src/ma".to_owned(),
        },
        HostCommand::NewSession {
            request_id: RequestId::from("req-5"),
        },
        HostCommand::Shutdown,
    ]
}

fn sample_diff() -> FileDiffView {
    FileDiffView {
        path: "src/main.rs".to_owned(),
        old_path: None,
        status: FileChangeStatus::Modified,
        added_lines: 1,
        removed_lines: 1,
        binary: false,
        too_large: false,
        hunks: vec![DiffHunk {
            header: "@@ -1,2 +1,2 @@".to_owned(),
            old_start: 1,
            old_lines: 2,
            new_start: 1,
            new_lines: 2,
            lines: vec![
                DiffLine {
                    kind: DiffLineKind::Context,
                    old_line: Some(1),
                    new_line: Some(1),
                    content: "fn main() {".to_owned(),
                },
                DiffLine {
                    kind: DiffLineKind::Removed,
                    old_line: Some(2),
                    new_line: None,
                    content: "    old();".to_owned(),
                },
                DiffLine {
                    kind: DiffLineKind::Added,
                    old_line: None,
                    new_line: Some(2),
                    content: "    new();".to_owned(),
                },
            ],
        }],
        notice: None,
    }
}

fn sample_events() -> Vec<HostEvent> {
    let host = HostInfo {
        version: "0.1.0".to_owned(),
        protocol_version: PROTOCOL_VERSION,
        cwd: "C:\\work\\project".to_owned(),
        model: "test-model".to_owned(),
        context_window: 128_000,
    };
    let session = session_id();
    let turn = turn_id();
    let message = message_id();
    let tool_call = tool_call_id();
    let approval = approval_id();

    vec![
        HostEvent::HostReady { host },
        HostEvent::InputAccepted {
            request_id: request_id(),
            mode: SubmitMode::Queue,
        },
        HostEvent::QueuedInputsUpdated {
            items: vec![QueuedInputView {
                request_id: RequestId::from("req-2"),
                text: "next task".to_owned(),
            }],
        },
        HostEvent::SessionTitleUpdated {
            title: SessionTitleView {
                text: Some("Fix failing test".to_owned()),
                status: SessionTitleStatus::Ready,
            },
        },
        HostEvent::SessionReset {
            request_id: RequestId::from("req-3"),
        },
        HostEvent::TurnStarted {
            session_id: session.clone(),
            turn_id: turn.clone(),
        },
        HostEvent::AssistantStarted {
            session_id: session.clone(),
            turn_id: turn.clone(),
            message_id: message.clone(),
        },
        HostEvent::AssistantDelta {
            session_id: session.clone(),
            turn_id: turn.clone(),
            message_id: message.clone(),
            delta: "Checking ".to_owned(),
        },
        HostEvent::AssistantFinished {
            session_id: session.clone(),
            turn_id: turn.clone(),
            message_id: message.clone(),
            reason: AssistantFinishReason::Completed,
            duration_ms: 1_230,
            tokens_per_second: Some(80.0),
        },
        HostEvent::ToolCallStarted {
            session_id: session.clone(),
            turn_id: turn.clone(),
            tool_call_id: tool_call.clone(),
            tool_name: ToolName::Edit,
            summary: "src/main.rs +1 -1".to_owned(),
        },
        HostEvent::ToolOutput {
            tool_call_id: tool_call.clone(),
            chunk: "running tests\n".to_owned(),
        },
        HostEvent::ToolFinished {
            session_id: session.clone(),
            turn_id: turn.clone(),
            result: ToolResultView {
                tool_call_id: tool_call.clone(),
                tool_name: ToolName::Edit,
                status: ToolRunStatus::Success,
                duration_ms: 15,
                summary: "src/main.rs +1 -1".to_owned(),
                stats: ToolStats {
                    added_lines: Some(1),
                    removed_lines: Some(1),
                    file_count: Some(1),
                    ..ToolStats::default()
                },
                body: ToolResultBody::Diff {
                    files: vec![sample_diff()],
                },
                error: None,
            },
        },
        HostEvent::ContextUpdated {
            context: ContextView {
                tokens: 42_000,
                used_percent: Some(32.8),
                source: UsageSource::Reported,
                context_window: 128_000,
                cached_tokens: Some(40_000),
                cost_usd: Some(0.12),
            },
        },
        HostEvent::TodoUpdated {
            items: vec![TodoItem {
                text: "Run tests".to_owned(),
                status: TodoStatus::Completed,
            }],
        },
        HostEvent::FileChangesUpdated {
            files: vec![FileChangeView {
                path: "src/main.rs".to_owned(),
                status: FileChangeStatus::Modified,
                added_lines: 1,
                removed_lines: 1,
            }],
        },
        HostEvent::ApprovalRequested {
            request: ApprovalRequestView {
                approval_id: approval.clone(),
                session_id: session.clone(),
                turn_id: turn.clone(),
                tool_call_id: tool_call.clone(),
                command: "rm -rf /".to_owned(),
                reason: "recursive delete targeting a high-impact path".to_owned(),
            },
        },
        HostEvent::ApprovalResolved {
            approval_id: approval,
            decision: ApprovalDecision::Cancel,
        },
        HostEvent::FileCompletionsUpdated {
            request_id: RequestId::from("req-6"),
            candidates: vec![FileCompletionItem {
                path: "src/main.rs".to_owned(),
                line_range: Some(LineRange { start: 20, end: 45 }),
            }],
            truncated: false,
        },
        HostEvent::FileDiffReady {
            request_id: diff_request_id(),
            diff: sample_diff(),
        },
        HostEvent::FileDiffFailed {
            request_id: DiffRequestId::from("diff-2"),
            error: RequestErrorView {
                message: "diff is no longer available".to_owned(),
                retryable: true,
            },
        },
        HostEvent::TurnCancelled {
            session_id: session.clone(),
            turn_id: turn.clone(),
        },
        HostEvent::Completed {
            session_id: session,
            turn_id: turn,
            status: CompletionStatus::Cancelled,
        },
        HostEvent::Error {
            error: HostErrorView {
                category: ErrorCategory::ContextLengthExceeded,
                message: "context window is full".to_owned(),
                retryable: false,
                details: None,
            },
        },
    ]
}

#[test]
fn protocol_version_is_frozen_at_one() {
    assert_eq!(PROTOCOL_VERSION, 1);
}

#[test]
fn host_commands_round_trip_through_json() {
    for command in sample_commands() {
        let json = serde_json::to_string(&command).expect("command should serialize");
        let decoded: HostCommand = serde_json::from_str(&json).expect("command should deserialize");
        assert_eq!(decoded, command);
        assert!(!command.kind().is_empty());
    }
}

#[test]
fn host_events_round_trip_through_json() {
    for event in sample_events() {
        let json = serde_json::to_string(&event).expect("event should serialize");
        let decoded: HostEvent = serde_json::from_str(&json).expect("event should deserialize");
        assert_eq!(decoded, event);
        assert!(!event.kind().is_empty());
    }
}

#[test]
fn protocol_uses_tagged_json_objects() {
    let command = HostCommand::Shutdown;
    assert_eq!(
        serde_json::to_value(&command).expect("command should serialize"),
        json!({ "type": "shutdown" })
    );

    let event = HostEvent::FileDiffFailed {
        request_id: DiffRequestId::from("diff-2"),
        error: RequestErrorView {
            message: "gone".to_owned(),
            retryable: false,
        },
    };
    assert_eq!(
        serde_json::to_value(&event).expect("event should serialize"),
        json!({
            "type": "file_diff_failed",
            "request_id": "diff-2",
            "error": { "message": "gone", "retryable": false }
        })
    );
}

#[test]
fn only_high_frequency_deltas_are_coalescible() {
    let coalescible: Vec<&str> = sample_events()
        .iter()
        .filter(|event| event.is_coalescible())
        .map(HostEvent::kind)
        .collect();
    assert_eq!(coalescible, vec!["assistant_delta", "tool_output"]);
}

#[test]
fn tool_result_text_body_round_trips() {
    let event = HostEvent::ToolFinished {
        session_id: session_id(),
        turn_id: turn_id(),
        result: ToolResultView {
            tool_call_id: tool_call_id(),
            tool_name: ToolName::Edit,
            status: ToolRunStatus::Success,
            duration_ms: 5,
            summary: "edited src/main.rs".to_owned(),
            stats: ToolStats::default(),
            body: ToolResultBody::Text {
                content: "edited src/main.rs (+1 -1 lines)".to_owned(),
            },
            error: None,
        },
    };
    let json = serde_json::to_string(&event).expect("event should serialize");
    let decoded: HostEvent = serde_json::from_str(&json).expect("event should deserialize");
    assert_eq!(decoded, event);
    assert!(json.contains("\"type\":\"text\""));
}

#[test]
fn unimplemented_tool_result_helper_has_neutral_defaults() {
    let result = ToolResultView::empty(tool_call_id(), ToolName::Shell);
    assert_eq!(result.status, ToolRunStatus::Success);
    assert_eq!(result.body, ToolResultBody::Empty);
    assert_eq!(result.stats, ToolStats::default());
    assert_eq!(result.error, None);
}
