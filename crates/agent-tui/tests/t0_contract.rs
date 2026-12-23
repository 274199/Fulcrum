use agent_protocol::{
    ApprovalDecision, ApprovalId, ApprovalRequestView, AssistantFinishReason, CompletionStatus,
    ContextView, DiffRequestId, DiffScope, FileChangeStatus, FileChangeView, FileCompletionItem,
    FileDiffView, HostCommand, HostEvent, HostInfo, MessageId, PROTOCOL_VERSION, QueuedInputView,
    RequestErrorView, RequestId, SessionId, SessionTitleStatus, SessionTitleView, SubmitMode,
    TodoItem, TodoStatus, ToolCallId, ToolName, ToolResultBody, ToolResultView, ToolRunStatus,
    ToolStats, TurnId, UsageSource,
};
use agent_tui::testing::{ScriptStep, ScriptedHarness, load_all_fixtures, run_script};
use agent_tui::{
    DiffOutcome, ManualClock, RequestIds, Screen, ToolBlockStatus, TranscriptEntry, UiAction,
    UiError, UiState, apply_event, render_snapshot, snapshot_lines,
};
use std::time::Duration;

fn host_info(protocol_version: u32) -> HostInfo {
    HostInfo {
        version: "0.1.0".to_owned(),
        protocol_version,
        cwd: "C:\\work\\project".to_owned(),
        model: "test-model".to_owned(),
        context_window: 128_000,
    }
}

fn host_ready(protocol_version: u32) -> HostEvent {
    HostEvent::HostReady {
        host: host_info(protocol_version),
    }
}

fn session_id() -> SessionId {
    SessionId::new("session-1")
}

fn turn_id() -> TurnId {
    TurnId::new("turn-1")
}

fn message_id() -> MessageId {
    MessageId::new("turn-1-m1")
}

fn sample_tool_result(
    tool_call_id: &str,
    tool_name: ToolName,
    status: ToolRunStatus,
    body: ToolResultBody,
) -> ToolResultView {
    ToolResultView {
        tool_call_id: ToolCallId::new(tool_call_id),
        tool_name,
        status,
        duration_ms: 12,
        summary: "tool summary".to_owned(),
        stats: ToolStats::default(),
        body,
        error: None,
    }
}

fn sample_diff(path: &str) -> FileDiffView {
    FileDiffView {
        path: path.to_owned(),
        old_path: None,
        status: FileChangeStatus::Modified,
        added_lines: 2,
        removed_lines: 1,
        binary: false,
        too_large: false,
        hunks: Vec::new(),
        notice: None,
    }
}

#[test]
fn protocol_version_is_validated_on_host_ready() {
    let mut harness = ScriptedHarness::new();
    let error = harness
        .apply_event(host_ready(PROTOCOL_VERSION + 1))
        .expect_err("mismatched protocol version must be rejected");
    assert_eq!(
        error,
        UiError::ProtocolVersionMismatch {
            expected: PROTOCOL_VERSION,
            actual: PROTOCOL_VERSION + 1,
        }
    );
    assert!(harness.state.host.is_none());

    harness
        .apply_event(host_ready(PROTOCOL_VERSION))
        .expect("matching protocol version");
    assert_eq!(
        harness.state.host.as_ref().unwrap().protocol_version,
        PROTOCOL_VERSION
    );
}

#[test]
fn replays_all_v1_fixtures_and_covers_contract_views() {
    let fixtures = load_all_fixtures().expect("load fixtures");
    assert_eq!(fixtures.len(), 11);

    let mut tools_seen: Vec<ToolName> = Vec::new();
    let mut saw_completions = false;
    let mut saw_diff_ready = false;
    let mut saw_diff_failed = false;
    let mut saw_approval_resolution = false;
    let mut saw_turn_cancelled = false;
    let mut saw_session_reset = false;
    let mut saw_error = false;
    let mut saw_file_changes = false;
    let mut saw_context_reported = false;
    let mut saw_title_ready = false;
    let mut saw_todo = false;
    let mut saw_queue_items = false;
    let mut saw_tool_error = false;
    let mut saw_tool_cancelled = false;
    let mut saw_streamed_output = false;

    for fixture in fixtures {
        assert_eq!(fixture.version, PROTOCOL_VERSION, "{}", fixture.name);
        let mut harness = ScriptedHarness::new();
        for event in fixture.events {
            if let HostEvent::QueuedInputsUpdated { items } = &event
                && !items.is_empty()
            {
                saw_queue_items = true;
            }
            if matches!(event, HostEvent::TurnCancelled { .. }) {
                saw_turn_cancelled = true;
            }
            harness
                .apply_event(event)
                .unwrap_or_else(|error| panic!("{}: {error}", fixture.name));
        }
        assert_eq!(harness.state.screen, Screen::Session, "{}", fixture.name);
        assert_eq!(
            harness.state.host.as_ref().unwrap().protocol_version,
            PROTOCOL_VERSION
        );
        assert!(
            !render_snapshot(&harness.state, 100, 24).trim().is_empty(),
            "{}",
            fixture.name
        );

        for entry in &harness.state.transcript {
            if let TranscriptEntry::Tool {
                tool_name,
                streamed_output,
                status,
                result,
                ..
            } = entry
            {
                if !tools_seen.contains(tool_name) {
                    tools_seen.push(*tool_name);
                }
                assert!(result.is_some(), "{}: tool result missing", fixture.name);
                assert_ne!(*status, ToolBlockStatus::Running);
                if !streamed_output.is_empty() {
                    saw_streamed_output = true;
                }
                if *status == ToolBlockStatus::Error {
                    saw_tool_error = true;
                }
                if *status == ToolBlockStatus::Cancelled {
                    saw_tool_cancelled = true;
                }
            }
        }
        if harness.state.completions.is_some() {
            saw_completions = true;
        }
        if harness
            .state
            .diffs
            .values()
            .any(|outcome| matches!(outcome, DiffOutcome::Ready(_)))
        {
            saw_diff_ready = true;
        }
        if harness
            .state
            .diffs
            .values()
            .any(|outcome| matches!(outcome, DiffOutcome::Failed(_)))
        {
            saw_diff_failed = true;
        }
        if !harness.state.approval_resolutions.is_empty() {
            saw_approval_resolution = true;
        }
        if harness.state.last_cancelled_turn.is_some() {
            saw_turn_cancelled = true;
        }
        if harness.state.last_reset_request.is_some() {
            saw_session_reset = true;
        }
        if !harness.state.errors.is_empty() {
            saw_error = true;
        }
        if !harness.state.files.is_empty() {
            saw_file_changes = true;
        }
        if harness.state.context.as_ref().is_some_and(|context| {
            context.source == UsageSource::Reported && context.used_percent.is_some()
        }) {
            saw_context_reported = true;
        }
        if harness
            .state
            .title
            .as_ref()
            .is_some_and(|title| title.status == SessionTitleStatus::Ready && title.text.is_some())
        {
            saw_title_ready = true;
        }
        if !harness.state.todos.is_empty() {
            saw_todo = true;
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
            tools_seen.contains(&tool),
            "missing tool coverage: {tool:?}"
        );
    }
    assert!(saw_completions);
    assert!(saw_diff_ready);
    assert!(saw_diff_failed);
    assert!(saw_approval_resolution);
    assert!(saw_turn_cancelled);
    assert!(saw_session_reset);
    assert!(saw_error);
    assert!(saw_file_changes);
    assert!(saw_context_reported);
    assert!(saw_title_ready);
    assert!(saw_todo);
    assert!(saw_queue_items);
    assert!(saw_tool_error);
    assert!(saw_tool_cancelled);
    assert!(saw_streamed_output);
}

#[test]
fn actions_map_to_deterministic_host_commands() {
    let mut ids = RequestIds::new();
    assert_eq!(
        UiAction::SubmitInput {
            text: "hello".to_owned(),
            mode: SubmitMode::SendOrSteer,
        }
        .to_command(&mut ids),
        HostCommand::SubmitInput {
            request_id: RequestId::new("tui-req-1"),
            text: "hello".to_owned(),
            mode: SubmitMode::SendOrSteer,
        }
    );
    assert_eq!(
        UiAction::Interrupt.to_command(&mut ids),
        HostCommand::Interrupt {
            request_id: RequestId::new("tui-req-2"),
        }
    );
    assert_eq!(
        UiAction::ResolveApproval {
            approval_id: ApprovalId::new("approval-1"),
            decision: ApprovalDecision::Cancel,
        }
        .to_command(&mut ids),
        HostCommand::ResolveApproval {
            approval_id: ApprovalId::new("approval-1"),
            decision: ApprovalDecision::Cancel,
        }
    );
    assert_eq!(
        UiAction::Retry {
            turn_id: Some(TurnId::new("turn-1")),
        }
        .to_command(&mut ids),
        HostCommand::Retry {
            request_id: RequestId::new("tui-req-3"),
            turn_id: Some(TurnId::new("turn-1")),
        }
    );
    assert_eq!(
        UiAction::RequestDiff {
            scope: DiffScope::SessionBaseline,
            file: Some("src/main.rs".to_owned()),
        }
        .to_command(&mut ids),
        HostCommand::RequestDiff {
            request_id: DiffRequestId::new("tui-diff-1"),
            scope: DiffScope::SessionBaseline,
            file: Some("src/main.rs".to_owned()),
        }
    );
    assert_eq!(
        UiAction::RequestFileCompletions {
            query: "src/ma".to_owned(),
        }
        .to_command(&mut ids),
        HostCommand::RequestFileCompletions {
            request_id: RequestId::new("tui-req-4"),
            query: "src/ma".to_owned(),
        }
    );
    assert_eq!(
        UiAction::NewSession.to_command(&mut ids),
        HostCommand::NewSession {
            request_id: RequestId::new("tui-req-5"),
        }
    );
    assert_eq!(
        UiAction::Shutdown.to_command(&mut ids),
        HostCommand::Shutdown
    );

    let mut first_ids = RequestIds::new();
    let mut second_ids = RequestIds::new();
    let actions = [
        UiAction::SubmitInput {
            text: "again".to_owned(),
            mode: SubmitMode::Queue,
        },
        UiAction::Interrupt,
        UiAction::Retry { turn_id: None },
        UiAction::RequestDiff {
            scope: DiffScope::LastTurn,
            file: None,
        },
        UiAction::RequestFileCompletions {
            query: "main".to_owned(),
        },
        UiAction::NewSession,
        UiAction::Shutdown,
    ];
    let first: Vec<_> = actions
        .iter()
        .map(|action| action.to_command(&mut first_ids))
        .collect();
    let second: Vec<_> = actions
        .iter()
        .map(|action| action.to_command(&mut second_ids))
        .collect();
    assert_eq!(first, second);
}

#[test]
fn retry_and_non_submit_actions_do_not_append_user_messages() {
    let mut harness = ScriptedHarness::new();
    harness
        .apply_event(host_ready(PROTOCOL_VERSION))
        .expect("host ready");
    harness.perform(UiAction::Retry { turn_id: None });
    harness.perform(UiAction::RequestDiff {
        scope: DiffScope::LastTurn,
        file: None,
    });
    harness.perform(UiAction::Interrupt);
    assert!(harness.state.transcript.is_empty());

    harness.perform(UiAction::SubmitInput {
        text: "first".to_owned(),
        mode: SubmitMode::SendOrSteer,
    });
    assert_eq!(
        harness.state.transcript,
        vec![TranscriptEntry::User {
            text: "first".to_owned(),
        }]
    );
}

#[test]
fn session_reset_clears_session_views_and_keeps_host() {
    let clock = ManualClock::new();
    let mut state = UiState::new();
    let events = vec![
        host_ready(PROTOCOL_VERSION),
        HostEvent::SessionTitleUpdated {
            title: SessionTitleView {
                text: Some("title".to_owned()),
                status: SessionTitleStatus::Ready,
            },
        },
        HostEvent::TurnStarted {
            session_id: session_id(),
            turn_id: turn_id(),
        },
        HostEvent::AssistantStarted {
            session_id: session_id(),
            turn_id: turn_id(),
            message_id: message_id(),
        },
        HostEvent::AssistantDelta {
            session_id: session_id(),
            turn_id: turn_id(),
            message_id: message_id(),
            delta: "hello".to_owned(),
        },
        HostEvent::ContextUpdated {
            context: ContextView {
                tokens: 10,
                used_percent: Some(1.0),
                source: UsageSource::Reported,
                context_window: 128_000,
                cached_tokens: None,
                cost_usd: None,
            },
        },
        HostEvent::TodoUpdated {
            items: vec![TodoItem {
                text: "task".to_owned(),
                status: TodoStatus::Pending,
            }],
        },
        HostEvent::FileChangesUpdated {
            files: vec![FileChangeView {
                path: "src/lib.rs".to_owned(),
                status: FileChangeStatus::Modified,
                added_lines: 1,
                removed_lines: 0,
            }],
        },
        HostEvent::QueuedInputsUpdated {
            items: vec![QueuedInputView {
                request_id: RequestId::new("q-1"),
                text: "queued".to_owned(),
            }],
        },
        HostEvent::ApprovalRequested {
            request: ApprovalRequestView {
                approval_id: ApprovalId::new("approval-1"),
                session_id: session_id(),
                turn_id: turn_id(),
                tool_call_id: ToolCallId::new("call-1"),
                command: "rm -rf .".to_owned(),
                reason: "destructive".to_owned(),
            },
        },
        HostEvent::FileCompletionsUpdated {
            request_id: RequestId::new("req-1"),
            candidates: vec![FileCompletionItem {
                path: "src/lib.rs".to_owned(),
                line_range: None,
            }],
            truncated: false,
        },
        HostEvent::FileDiffReady {
            request_id: DiffRequestId::new("diff-1"),
            diff: sample_diff("src/lib.rs"),
        },
        HostEvent::Error {
            error: agent_protocol::HostErrorView {
                category: agent_protocol::ErrorCategory::Network,
                message: "network down".to_owned(),
                retryable: true,
                details: None,
            },
        },
    ];
    for event in events {
        apply_event(&mut state, event, &clock).expect("event applies");
    }
    assert!(state.approval.is_some());
    assert!(!state.transcript.is_empty());

    apply_event(
        &mut state,
        HostEvent::SessionReset {
            request_id: RequestId::new("reset-1"),
        },
        &clock,
    )
    .expect("reset applies");

    assert_eq!(state.screen, Screen::Home);
    assert!(state.host.is_some());
    assert!(state.transcript.is_empty());
    assert!(state.title.is_none());
    assert!(state.context.is_none());
    assert!(state.todos.is_empty());
    assert!(state.files.is_empty());
    assert!(state.queue.is_empty());
    assert!(state.approval.is_none());
    assert!(state.completions.is_none());
    assert!(state.diffs.is_empty());
    assert!(state.errors.is_empty());
    assert_eq!(state.last_reset_request, Some(RequestId::new("reset-1")));
}

#[test]
fn tool_finished_result_overrides_streamed_output() {
    let clock = ManualClock::new();
    let mut state = UiState::new();
    let events = vec![
        host_ready(PROTOCOL_VERSION),
        HostEvent::TurnStarted {
            session_id: session_id(),
            turn_id: turn_id(),
        },
        HostEvent::AssistantStarted {
            session_id: session_id(),
            turn_id: turn_id(),
            message_id: message_id(),
        },
        HostEvent::ToolCallStarted {
            session_id: session_id(),
            turn_id: turn_id(),
            tool_call_id: ToolCallId::new("call-shell"),
            tool_name: ToolName::Shell,
            summary: "$ echo hi".to_owned(),
        },
        HostEvent::ToolOutput {
            tool_call_id: ToolCallId::new("call-shell"),
            chunk: "partial".to_owned(),
        },
        HostEvent::ToolFinished {
            session_id: session_id(),
            turn_id: turn_id(),
            result: sample_tool_result(
                "call-shell",
                ToolName::Shell,
                ToolRunStatus::Success,
                ToolResultBody::Shell {
                    exit_code: Some(0),
                    output: "final".to_owned(),
                    timed_out: false,
                    truncated: false,
                    wall_time_seconds: 0.1,
                },
            ),
        },
    ];
    for event in events {
        apply_event(&mut state, event, &clock).expect("event applies");
    }
    let entry = state
        .transcript
        .iter()
        .find_map(|entry| match entry {
            TranscriptEntry::Tool {
                streamed_output,
                status,
                result,
                ..
            } => Some((streamed_output, status, result)),
            _ => None,
        })
        .expect("tool entry");
    assert_eq!(entry.0, "partial");
    assert_eq!(*entry.1, ToolBlockStatus::Success);
    let result = entry.2.as_ref().expect("result");
    assert!(matches!(
        &result.body,
        ToolResultBody::Shell { output, .. } if output == "final"
    ));
    let snapshot = render_snapshot(&state, 120, 20);
    assert!(snapshot.contains("→ final"), "{snapshot}");
}

#[test]
fn estimated_context_never_renders_a_percentage() {
    let mut state = UiState::new();
    state.context = Some(ContextView {
        tokens: 1_000,
        used_percent: None,
        source: UsageSource::Estimated,
        context_window: 128_000,
        cached_tokens: None,
        cost_usd: None,
    });
    let estimated = snapshot_lines(&state).join("\n");
    assert!(
        estimated.contains("~1000 tokens (estimated)"),
        "{estimated}"
    );
    assert!(!estimated.contains("% used"), "{estimated}");

    state.context = Some(ContextView {
        tokens: 42_000,
        used_percent: Some(33.0),
        source: UsageSource::Reported,
        context_window: 128_000,
        cached_tokens: Some(40_000),
        cost_usd: Some(0.12),
    });
    let reported = snapshot_lines(&state).join("\n");
    assert!(reported.contains("42000 tokens (33.0% used)"), "{reported}");
    assert!(reported.contains("$0.12"), "{reported}");
}

#[test]
fn scripted_startup_events_action_exit_generates_snapshot() {
    let steps = vec![
        ScriptStep::Advance(Duration::from_millis(100)),
        ScriptStep::event(host_ready(PROTOCOL_VERSION)),
        ScriptStep::Action(UiAction::SubmitInput {
            text: "plan the change".to_owned(),
            mode: SubmitMode::SendOrSteer,
        }),
        ScriptStep::event(HostEvent::InputAccepted {
            request_id: RequestId::new("tui-req-1"),
            mode: SubmitMode::SendOrSteer,
        }),
        ScriptStep::Advance(Duration::from_millis(500)),
        ScriptStep::event(HostEvent::TurnStarted {
            session_id: session_id(),
            turn_id: turn_id(),
        }),
        ScriptStep::event(HostEvent::AssistantStarted {
            session_id: session_id(),
            turn_id: turn_id(),
            message_id: message_id(),
        }),
        ScriptStep::Advance(Duration::from_millis(100)),
        ScriptStep::event(HostEvent::AssistantDelta {
            session_id: session_id(),
            turn_id: turn_id(),
            message_id: message_id(),
            delta: "Hello".to_owned(),
        }),
        ScriptStep::event(HostEvent::AssistantDelta {
            session_id: session_id(),
            turn_id: turn_id(),
            message_id: message_id(),
            delta: " world".to_owned(),
        }),
        ScriptStep::event(HostEvent::TodoUpdated {
            items: vec![
                TodoItem {
                    text: "plan".to_owned(),
                    status: TodoStatus::Completed,
                },
                TodoItem {
                    text: "implement".to_owned(),
                    status: TodoStatus::InProgress,
                },
            ],
        }),
        ScriptStep::event(HostEvent::ContextUpdated {
            context: ContextView {
                tokens: 42_000,
                used_percent: Some(33.0),
                source: UsageSource::Reported,
                context_window: 128_000,
                cached_tokens: Some(40_000),
                cost_usd: Some(0.12),
            },
        }),
        ScriptStep::event(HostEvent::AssistantFinished {
            session_id: session_id(),
            turn_id: turn_id(),
            message_id: message_id(),
            reason: AssistantFinishReason::Completed,
            duration_ms: 1_200,
            tokens_per_second: Some(80.0),
        }),
        ScriptStep::event(HostEvent::Completed {
            session_id: session_id(),
            turn_id: turn_id(),
            status: CompletionStatus::Completed,
        }),
        ScriptStep::Action(UiAction::Shutdown),
    ];

    let outcome = run_script(&steps, 100, 20).expect("script runs");
    assert!(outcome.exited);
    assert_eq!(
        outcome.commands,
        vec![
            HostCommand::SubmitInput {
                request_id: RequestId::new("tui-req-1"),
                text: "plan the change".to_owned(),
                mode: SubmitMode::SendOrSteer,
            },
            HostCommand::Shutdown,
        ]
    );
    assert_eq!(outcome.state.screen, Screen::Session);
    assert!(outcome.state.active_turn.is_none());
    assert_eq!(
        outcome.state.last_completion,
        Some(CompletionStatus::Completed)
    );
    assert_eq!(
        outcome.state.transcript,
        vec![
            TranscriptEntry::User {
                text: "plan the change".to_owned(),
            },
            TranscriptEntry::Assistant {
                turn_id: turn_id(),
                message_id: message_id(),
                text: "Hello world".to_owned(),
                status: agent_tui::AssistantStatus::Completed,
                finish_reason: Some(AssistantFinishReason::Completed),
                duration_ms: Some(1_200),
                tokens_per_second: Some(80.0),
            },
        ]
    );
    assert_eq!(
        outcome.snapshot,
        include_str!("snapshots/t0_scripted_startup.snap")
    );
}

#[test]
fn scripted_run_rejects_mismatched_protocol_version() {
    let steps = vec![ScriptStep::event(host_ready(PROTOCOL_VERSION + 1))];
    let error = run_script(&steps, 80, 24).expect_err("must reject protocol mismatch");
    assert_eq!(
        error,
        UiError::ProtocolVersionMismatch {
            expected: PROTOCOL_VERSION,
            actual: PROTOCOL_VERSION + 1,
        }
    );
}

#[test]
fn diff_failed_and_completion_truncation_are_stored() {
    let clock = ManualClock::new();
    let mut state = UiState::new();
    let events = vec![
        host_ready(PROTOCOL_VERSION),
        HostEvent::FileDiffFailed {
            request_id: DiffRequestId::new("diff-1"),
            error: RequestErrorView {
                message: "too large".to_owned(),
                retryable: false,
            },
        },
        HostEvent::FileCompletionsUpdated {
            request_id: RequestId::new("req-1"),
            candidates: Vec::new(),
            truncated: true,
        },
        HostEvent::FileDiffReady {
            request_id: DiffRequestId::new("diff-2"),
            diff: sample_diff("src/lib.rs"),
        },
    ];
    for event in events {
        apply_event(&mut state, event, &clock).expect("event applies");
    }
    assert!(matches!(
        state.diffs.get(&DiffRequestId::new("diff-1")),
        Some(DiffOutcome::Failed(error)) if error.message == "too large"
    ));
    assert!(matches!(
        state.diffs.get(&DiffRequestId::new("diff-2")),
        Some(DiffOutcome::Ready(diff)) if diff.path == "src/lib.rs"
    ));
    let completions = state.completions.as_ref().expect("completions");
    assert!(completions.truncated);
    assert!(completions.candidates.is_empty());
}
