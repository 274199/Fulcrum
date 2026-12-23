//! Host actor: command handling, session history, turn tasks, and client event channel.

use crate::agent::{AgentRuntime, SteerInbox, TurnFinished, TurnInput, run_turn};
use crate::completion::complete_files;
use crate::config::{AgentConfig, RuntimeConfig, ToolsConfig};
use crate::model::{ChatMessage, ModelClient};
use crate::tools::{ApprovalOutcome, ToolRegistry};
use crate::tracker::FileTracker;
use agent_protocol::{
    ApprovalDecision, ApprovalId, ApprovalRequestView, ErrorCategory, FileChangeView, HostCommand,
    HostErrorView, HostEvent, HostInfo, QueuedInputView, RequestErrorView, SessionId,
    SessionTitleStatus, SessionTitleView, SubmitMode, TodoItem, TurnId,
};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Capacity of the bounded client -> host command channel.
pub const COMMAND_CHANNEL_CAPACITY: usize = 64;

/// Capacity of the bounded host -> client event channel.
pub const EVENT_CHANNEL_CAPACITY: usize = 1024;

const APPROVAL_CHANNEL_CAPACITY: usize = 8;
const INTERNAL_TURN_CAPACITY: usize = 1;
const TRACKER_CHANNEL_CAPACITY: usize = 64;
const TRACKER_DEBOUNCE: Duration = Duration::from_millis(200);

#[derive(Debug, Error)]
pub enum HostError {
    #[error("host command channel is closed")]
    CommandChannelClosed,

    #[error("host task failed: {0}")]
    Task(String),
}

/// Runtime inputs used to construct a host actor. The model client is built before spawning the
/// host so configuration errors fail before `HostReady` is emitted.
#[derive(Clone)]
pub struct HostSettings {
    pub project_root: PathBuf,
    pub version: String,
    pub model_name: String,
    pub context_window: u64,
    pub model_client: Arc<ModelClient>,
    pub agent: AgentConfig,
    pub runtime: RuntimeConfig,
    pub tools: ToolsConfig,
}

impl HostSettings {
    pub fn host_info(&self) -> HostInfo {
        HostInfo {
            version: self.version.clone(),
            protocol_version: agent_protocol::PROTOCOL_VERSION,
            cwd: friendly_path(&self.project_root),
            model: self.model_name.clone(),
            context_window: self.context_window,
        }
    }
}

/// Client-side handle for one host task.
pub struct HostHandle {
    command_tx: mpsc::Sender<HostCommand>,
    event_rx: mpsc::Receiver<HostEvent>,
    task: JoinHandle<()>,
}

impl HostHandle {
    /// Sends a command to the host, waiting for bounded-channel capacity when necessary.
    pub async fn send(&self, command: HostCommand) -> Result<(), HostError> {
        self.command_tx
            .send(command)
            .await
            .map_err(|_| HostError::CommandChannelClosed)
    }

    /// Receives the next host event. Returns `None` after the host task has stopped and all
    /// pending events have been consumed.
    pub async fn recv(&mut self) -> Option<HostEvent> {
        self.event_rx.recv().await
    }

    /// Requests shutdown and waits for the host task to finish.
    pub async fn shutdown(self) -> Result<(), HostError> {
        let _ = self.command_tx.send(HostCommand::Shutdown).await;
        self.wait().await
    }

    /// Waits for the host task to finish without sending another command.
    pub async fn wait(self) -> Result<(), HostError> {
        self.task
            .await
            .map_err(|error| HostError::Task(error.to_string()))
    }
}

struct ActiveTurn {
    #[allow(dead_code)]
    turn_id: TurnId,
    cancel: CancellationToken,
    steer_inbox: Arc<SteerInbox>,
}

struct PendingApproval {
    approval_id: ApprovalId,
    reply: oneshot::Sender<ApprovalOutcome>,
}

/// Starts the host actor.
///
/// The first event is always [`HostEvent::HostReady`]. While a turn is running the actor keeps
/// receiving commands so `Interrupt`, `ResolveApproval`, and `Shutdown` remain responsive.
pub fn spawn_host(settings: HostSettings) -> HostHandle {
    let (command_tx, mut command_rx) = mpsc::channel(COMMAND_CHANNEL_CAPACITY);
    let (event_tx, event_rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY);
    let (approval_tx, mut approval_rx) = mpsc::channel(APPROVAL_CHANNEL_CAPACITY);
    let (done_tx, mut done_rx) = mpsc::channel::<TurnFinished>(INTERNAL_TURN_CAPACITY);
    let (tracker_tx, mut tracker_rx) = mpsc::channel::<()>(TRACKER_CHANNEL_CAPACITY);

    let info = settings.host_info();
    let tracker_root = settings.project_root.clone();
    let agent_runtime = Arc::new(AgentRuntime {
        model: settings.model_client.clone(),
        registry: ToolRegistry::new(),
        project_root: settings.project_root.clone(),
        tools: settings.tools.clone(),
        runtime: settings.runtime.clone(),
        max_iterations: settings.agent.max_iterations,
        context_window: settings.context_window,
    });
    let mut session_number = 1_u64;
    let mut session_id = SessionId::from("session-1");

    let task = tokio::spawn(async move {
        let (tracker, tracker_baseline_error) =
            match tokio::task::spawn_blocking(move || FileTracker::new(&tracker_root)).await {
                Ok(Ok(tracker)) => (Some(Arc::new(Mutex::new(tracker))), None),
                Ok(Err(error)) => {
                    tracing::warn!(%error, "file tracker baseline unavailable");
                    (
                        None,
                        Some(format!("file tracker baseline unavailable: {error}")),
                    )
                }
                Err(error) => {
                    tracing::warn!(%error, "file tracker baseline task failed");
                    (
                        None,
                        Some(format!("file tracker baseline task failed: {error}")),
                    )
                }
            };
        tracing::info!(version = %info.version, model = %info.model, "host ready");
        if event_tx
            .send(HostEvent::HostReady { host: info })
            .await
            .is_err()
        {
            return;
        }
        if let Some(message) = tracker_baseline_error {
            let _ = event_tx.send(tracker_error_event(message)).await;
        }

        let mut history: Vec<ChatMessage> = Vec::new();
        let mut title: Option<String> = None;
        let mut next_turn: u64 = 0;
        let mut last_finished_turn: Option<TurnId> = None;
        let mut next_approval: u64 = 0;
        let mut active: Option<ActiveTurn> = None;
        let mut pending_approval: Option<PendingApproval> = None;
        let mut shutdown_requested = false;
        let mut queued_inputs: VecDeque<QueuedInputView> = VecDeque::new();
        let mut pending_new_session: Option<agent_protocol::RequestId> = None;
        let mut tracker_deadline: Option<tokio::time::Instant> = None;
        let mut emitted_changes: Vec<FileChangeView> = Vec::new();
        let mut last_tracker_error: Option<String> = None;
        let todos: Arc<Mutex<Vec<TodoItem>>> = Arc::new(Mutex::new(Vec::new()));

        loop {
            tokio::select! {
                command = command_rx.recv() => {
                    let Some(command) = command else {
                        if let Some(turn) = active.take() {
                            turn.cancel.cancel();
                        }
                        break;
                    };

                    match command {
                        HostCommand::SubmitInput { request_id, text, mode } => {
                            if active.is_some() {
                                if text.trim().is_empty() {
                                    continue;
                                }
                                if mode == SubmitMode::Queue {
                                    queued_inputs.push_back(QueuedInputView { request_id, text });
                                    let _ = event_tx.send(HostEvent::QueuedInputsUpdated { items: queued_inputs.iter().cloned().collect() }).await;
                                    continue;
                                }
                                let steer = QueuedInputView { request_id: request_id.clone(), text: text.clone() };
                                let delivered = active.as_ref().is_some_and(|turn| turn.steer_inbox.push(steer).is_ok());
                                if delivered {
                                    let _ = event_tx.send(HostEvent::InputAccepted { request_id, mode }).await;
                                } else {
                                    queued_inputs.push_back(QueuedInputView { request_id, text });
                                    let _ = event_tx.send(HostEvent::QueuedInputsUpdated { items: queued_inputs.iter().cloned().collect() }).await;
                                }
                                continue;
                            }
                            if text.trim().is_empty() {
                                let _ = event_tx.send(HostEvent::Error {
                                    error: HostErrorView {
                                        category: ErrorCategory::Config,
                                        message: "input must not be empty".to_owned(),
                                        retryable: false,
                                        details: None,
                                    },
                                }).await;
                                continue;
                            }

                            let _ = event_tx.send(HostEvent::InputAccepted { request_id, mode }).await;

                            if title.is_none() {
                                let derived = derive_title(&text);
                                title = Some(derived.clone());
                                let _ = event_tx.send(HostEvent::SessionTitleUpdated {
                                    title: SessionTitleView {
                                        text: Some(derived),
                                        status: SessionTitleStatus::Ready,
                                    },
                                }).await;
                            }

                            begin_turn_tracker(&tracker, &event_tx).await;
                            next_turn += 1;
                            let turn_id = TurnId::new(format!("turn-{next_turn}"));
                            tracing::info!(turn = %turn_id, "turn started");
                            history.push(ChatMessage::user(text));
                            let _ = event_tx.send(HostEvent::TurnStarted {
                                session_id: session_id.clone(),
                                turn_id: turn_id.clone(),
                            }).await;

                            let cancel = CancellationToken::new();
                            let steer_inbox = Arc::new(SteerInbox::default());
                            active = Some(ActiveTurn {
                                turn_id: turn_id.clone(),
                                cancel: cancel.clone(),
                                steer_inbox: steer_inbox.clone(),
                            });

                            let turn_input = TurnInput {
                                runtime: agent_runtime.clone(),
                                session_id: session_id.clone(),
                                turn_id,
                                history: history.clone(),
                                cancel: cancel.clone(),
                                event_tx: event_tx.clone(),
                                approval_tx: approval_tx.clone(),
                                steer_inbox,
                                tracker_tx: tracker_tx.clone(),
                                todos: todos.clone(),
                            };
                            let done_tx = done_tx.clone();
                            tokio::spawn(async move {
                                let finished = run_turn(turn_input).await;
                                let _ = done_tx.send(finished).await;
                            });
                        }
                        HostCommand::Interrupt { request_id: _ } => {
                            if let Some(turn) = &active {
                                turn.cancel.cancel();
                                if let Some(pending) = pending_approval.take() {
                                    let _ = event_tx.send(HostEvent::ApprovalResolved {
                                        approval_id: pending.approval_id,
                                        decision: ApprovalDecision::Cancel,
                                    }).await;
                                }
                            } else {
                                tracing::debug!("interrupt received while idle");
                            }
                        }
                        HostCommand::ResolveApproval { approval_id, decision } => {
                            if let Some(pending) = pending_approval.take() {
                                if pending.approval_id == approval_id {
                                    tracing::info!(
                                        approval = %approval_id,
                                        decision = ?decision,
                                        "approval resolved"
                                    );
                                    let _ = event_tx.send(HostEvent::ApprovalResolved {
                                        approval_id: approval_id.clone(),
                                        decision,
                                    }).await;
                                    let outcome = match decision {
                                        ApprovalDecision::Confirm => ApprovalOutcome::Confirmed,
                                        ApprovalDecision::Cancel => ApprovalOutcome::Denied,
                                    };
                                    let _ = pending.reply.send(outcome);
                                } else {
                                    tracing::warn!("resolve_approval for unknown or stale id");
                                    pending_approval = Some(pending);
                                }
                            } else {
                                tracing::warn!("resolve_approval received with no pending approval");
                            }
                        }
                        HostCommand::Shutdown => {
                            shutdown_requested = true;
                            if let Some(pending) = pending_approval.take() {
                                let _ = event_tx.send(HostEvent::ApprovalResolved {
                                    approval_id: pending.approval_id,
                                    decision: ApprovalDecision::Cancel,
                                }).await;
                            }
                            if let Some(turn) = &active {
                                turn.cancel.cancel();
                            } else {
                                break;
                            }
                        }
                        HostCommand::NewSession { request_id } => {
                            queued_inputs.clear();
                            if let Some(turn) = &active {
                                pending_new_session = Some(request_id);
                                if let Some(pending) = pending_approval.take() {
                                    let _ = event_tx.send(HostEvent::ApprovalResolved {
                                        approval_id: pending.approval_id,
                                        decision: ApprovalDecision::Cancel,
                                    }).await;
                                }
                                turn.cancel.cancel();
                            } else {
                                history.clear();
                                title = None;
                                tracker_deadline = None;
                                reset_tracker(&tracker, &event_tx).await;
                                session_number += 1;
                                session_id = SessionId::new(format!("session-{session_number}"));
                                todos.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clear();
                                let _ = event_tx.send(HostEvent::SessionReset { request_id }).await;
                                let _ = event_tx.send(HostEvent::QueuedInputsUpdated { items: Vec::new() }).await;
                                let _ = event_tx.send(HostEvent::TodoUpdated { items: Vec::new() }).await;
                                if !emitted_changes.is_empty() {
                                    emitted_changes.clear();
                                    let _ = event_tx.send(HostEvent::FileChangesUpdated { files: Vec::new() }).await;
                                }
                            }
                        }
                        HostCommand::Retry { request_id, turn_id } => {
                            if active.is_some() {
                                let _ = event_tx.send(HostEvent::Error { error: HostErrorView { category: ErrorCategory::Config, message: "cannot retry while a turn is running".to_owned(), retryable: false, details: None } }).await;
                                continue;
                            }
                            if turn_id.as_ref().is_some_and(|requested| Some(requested) != last_finished_turn.as_ref()) {
                                let _ = event_tx.send(HostEvent::Error { error: HostErrorView { category: ErrorCategory::Config, message: "retry target is not the most recently completed turn".to_owned(), retryable: false, details: None } }).await;
                                continue;
                            }
                            if let Some(user_index) = history.iter().rposition(|m| m.is_user()) {
                                // Retrying leaves the existing user message in history and replays it.
                                let _ = event_tx.send(HostEvent::InputAccepted { request_id, mode: SubmitMode::SendOrSteer }).await;
                                begin_turn_tracker(&tracker, &event_tx).await;
                                next_turn += 1;
                                let turn_id = TurnId::new(format!("turn-{next_turn}"));
                                let _ = event_tx.send(HostEvent::TurnStarted { session_id: session_id.clone(), turn_id: turn_id.clone() }).await;
                                let cancel = CancellationToken::new();
                                let steer_inbox = Arc::new(SteerInbox::default());
                                active = Some(ActiveTurn { turn_id: turn_id.clone(), cancel: cancel.clone(), steer_inbox: steer_inbox.clone() });
                                let input = TurnInput { runtime: agent_runtime.clone(), session_id: session_id.clone(), turn_id, history: history[..=user_index].to_vec(), cancel, event_tx: event_tx.clone(), approval_tx: approval_tx.clone(), steer_inbox, tracker_tx: tracker_tx.clone(), todos: todos.clone() };
                                let done_tx = done_tx.clone();
                                tokio::spawn(async move { let finished = run_turn(input).await; let _ = done_tx.send(finished).await; });
                            } else {
                                let _ = event_tx.send(HostEvent::Error { error: HostErrorView { category: ErrorCategory::Config, message: "there is no user input to retry".to_owned(), retryable: false, details: None } }).await;
                            }
                        }
                        HostCommand::RequestDiff { request_id, scope, file } => {
                            let Some(tracker) = tracker.clone() else {
                                let _ = event_tx.send(HostEvent::FileDiffFailed {
                                    request_id,
                                    error: RequestErrorView {
                                        message: "file tracker is unavailable".to_owned(),
                                        retryable: false,
                                    },
                                }).await;
                                continue;
                            };
                            let result = tokio::task::spawn_blocking(move || {
                                let mut guard = tracker.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                                guard.diff(scope, file.as_deref())
                            }).await;
                            match result {
                                Ok(Ok(diff)) => {
                                    let _ = event_tx.send(HostEvent::FileDiffReady { request_id, diff }).await;
                                }
                                Ok(Err(error)) => {
                                    let _ = event_tx.send(HostEvent::FileDiffFailed {
                                        request_id,
                                        error: RequestErrorView {
                                            message: error.to_string(),
                                            retryable: false,
                                        },
                                    }).await;
                                }
                                Err(error) => {
                                    let _ = event_tx.send(HostEvent::FileDiffFailed {
                                        request_id,
                                        error: RequestErrorView {
                                            message: format!("diff task failed: {error}"),
                                            retryable: false,
                                        },
                                    }).await;
                                }
                            }
                        }
                        HostCommand::RequestFileCompletions { request_id, query } => {
                            let root = agent_runtime.project_root.clone();
                            let limit = agent_runtime.tools.search_limit.clamp(1, 100);
                            let timeout = Duration::from_secs(
                                agent_runtime.tools.search_timeout_seconds.max(1),
                            );
                            let result = tokio::task::spawn_blocking(move || {
                                complete_files(&root, &query, limit, timeout)
                            })
                            .await;
                            let (candidates, truncated) = match result {
                                Ok(result) => (result.candidates, result.truncated),
                                Err(error) => {
                                    tracing::warn!(%error, "file completion task failed");
                                    (Vec::new(), false)
                                }
                            };
                            let _ = event_tx
                                .send(HostEvent::FileCompletionsUpdated {
                                    request_id,
                                    candidates,
                                    truncated,
                                })
                                .await;
                        }
                    }
                }
                Some(request) = approval_rx.recv() => {
                    let still_running = active.as_ref().is_some_and(|turn| !turn.cancel.is_cancelled());
                    if !still_running {
                        let _ = request.reply.send(ApprovalOutcome::Denied);
                        continue;
                    }
                    let approval_id = ApprovalId::new(format!("approval-{}", next_approval + 1));
                    next_approval += 1;
                    tracing::info!(approval = %approval_id, "approval requested");
                    let event = HostEvent::ApprovalRequested {
                        request: ApprovalRequestView {
                            approval_id: approval_id.clone(),
                            session_id: request.session_id,
                            turn_id: request.turn_id,
                            tool_call_id: request.tool_call_id,
                            command: request.prompt.command,
                            reason: request.prompt.reason,
                        },
                    };
                    let _ = event_tx.send(event).await;
                    pending_approval = Some(PendingApproval {
                        approval_id,
                        reply: request.reply,
                    });
                }
                Some(done) = done_rx.recv() => {
                    tracing::info!(turn = %done.turn_id, status = ?done.status, "turn finished");
                    last_finished_turn = Some(done.turn_id.clone());
                    history = done.history;
                    for item in done.unhandled_steers.into_iter().rev() { queued_inputs.push_front(item); }
                    active = None;
                    pending_approval = None;
                    if shutdown_requested {
                        break;
                    }
                    if let Some(request_id) = pending_new_session.take() {
                        history.clear(); title = None; queued_inputs.clear(); tracker_deadline = None;
                        reset_tracker(&tracker, &event_tx).await;
                        session_number += 1;
                        session_id = SessionId::new(format!("session-{session_number}"));
                        todos.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clear();
                        let _ = event_tx.send(HostEvent::SessionReset { request_id }).await;
                        let _ = event_tx.send(HostEvent::QueuedInputsUpdated { items: Vec::new() }).await;
                        let _ = event_tx.send(HostEvent::TodoUpdated { items: Vec::new() }).await;
                        if !emitted_changes.is_empty() {
                            emitted_changes.clear();
                            let _ = event_tx.send(HostEvent::FileChangesUpdated { files: Vec::new() }).await;
                        }
                    } else if let Some(queued) = queued_inputs.pop_front() {
                        let _ = event_tx.send(HostEvent::QueuedInputsUpdated { items: queued_inputs.iter().cloned().collect() }).await;
                        let _ = event_tx.send(HostEvent::InputAccepted { request_id: queued.request_id, mode: SubmitMode::Queue }).await;
                        if title.is_none() { let derived = derive_title(&queued.text); title = Some(derived.clone()); let _ = event_tx.send(HostEvent::SessionTitleUpdated { title: SessionTitleView { text: Some(derived), status: SessionTitleStatus::Ready } }).await; }
                        begin_turn_tracker(&tracker, &event_tx).await;
                        next_turn += 1;
                        let turn_id = TurnId::new(format!("turn-{next_turn}"));
                        tracing::info!(turn = %turn_id, "turn started");
                        history.push(ChatMessage::user(queued.text));
                        let _ = event_tx.send(HostEvent::TurnStarted { session_id: session_id.clone(), turn_id: turn_id.clone() }).await;
                        let cancel = CancellationToken::new(); let steer_inbox = Arc::new(SteerInbox::default()); active = Some(ActiveTurn { turn_id: turn_id.clone(), cancel: cancel.clone(), steer_inbox: steer_inbox.clone() });
                        let input = TurnInput { runtime: agent_runtime.clone(), session_id: session_id.clone(), turn_id, history: history.clone(), cancel, event_tx: event_tx.clone(), approval_tx: approval_tx.clone(), steer_inbox, tracker_tx: tracker_tx.clone(), todos: todos.clone() };
                        let done_tx = done_tx.clone(); tokio::spawn(async move { let finished = run_turn(input).await; let _ = done_tx.send(finished).await; });
                    }
                }
                Some(()) = tracker_rx.recv() => {
                    tracker_deadline = Some(tokio::time::Instant::now() + TRACKER_DEBOUNCE);
                }
                _ = async {
                    match tracker_deadline {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending::<()>().await,
                    }
                }, if tracker_deadline.is_some() => {
                    tracker_deadline = None;
                    if let Some(tracker) = tracker.clone() {
                        let result = tokio::task::spawn_blocking(move || {
                            let mut guard = tracker.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                            guard.refresh()
                        }).await;
                        match result {
                            Ok(Ok(Some(files))) => {
                                last_tracker_error = None;
                                emitted_changes = files.clone();
                                let _ = event_tx.send(HostEvent::FileChangesUpdated { files }).await;
                            }
                            Ok(Ok(None)) => {
                                last_tracker_error = None;
                            }
                            Ok(Err(error)) => {
                                tracing::warn!(%error, "file tracker refresh failed");
                                let message = format!("file tracker refresh failed: {error}");
                                if last_tracker_error.as_deref() != Some(message.as_str()) {
                                    last_tracker_error = Some(message.clone());
                                    let _ = event_tx.send(tracker_error_event(message)).await;
                                }
                            }
                            Err(error) => {
                                tracing::warn!(%error, "file tracker refresh task failed");
                                let message = format!("file tracker refresh task failed: {error}");
                                if last_tracker_error.as_deref() != Some(message.as_str()) {
                                    last_tracker_error = Some(message.clone());
                                    let _ = event_tx.send(tracker_error_event(message)).await;
                                }
                            }
                        }
                    }
                }
            }
        }
    });

    HostHandle {
        command_tx,
        event_rx,
        task,
    }
}

fn tracker_error_event(message: impl Into<String>) -> HostEvent {
    HostEvent::Error {
        error: HostErrorView {
            category: ErrorCategory::Internal,
            message: message.into(),
            retryable: false,
            details: None,
        },
    }
}

async fn begin_turn_tracker(
    tracker: &Option<Arc<Mutex<FileTracker>>>,
    event_tx: &mpsc::Sender<HostEvent>,
) {
    let Some(tracker) = tracker.clone() else {
        return;
    };
    let result = tokio::task::spawn_blocking(move || {
        let mut guard = tracker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.begin_turn()
    })
    .await;
    match result {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            tracing::warn!(%error, "file tracker begin_turn failed");
            let _ = event_tx
                .send(tracker_error_event(format!(
                    "file tracker begin_turn failed: {error}"
                )))
                .await;
        }
        Err(error) => {
            tracing::warn!(%error, "file tracker begin_turn task failed");
            let _ = event_tx
                .send(tracker_error_event(format!(
                    "file tracker begin_turn task failed: {error}"
                )))
                .await;
        }
    }
}

async fn reset_tracker(
    tracker: &Option<Arc<Mutex<FileTracker>>>,
    event_tx: &mpsc::Sender<HostEvent>,
) {
    let Some(tracker) = tracker.clone() else {
        return;
    };
    let result = tokio::task::spawn_blocking(move || {
        let mut guard = tracker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.reset_session()
    })
    .await;
    match result {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            tracing::warn!(%error, "file tracker reset failed");
            let _ = event_tx
                .send(tracker_error_event(format!(
                    "file tracker reset failed: {error}"
                )))
                .await;
        }
        Err(error) => {
            tracing::warn!(%error, "file tracker reset task failed");
            let _ = event_tx
                .send(tracker_error_event(format!(
                    "file tracker reset task failed: {error}"
                )))
                .await;
        }
    }
}

fn derive_title(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Session");
    if line.chars().count() <= 60 {
        line.to_owned()
    } else {
        let mut title: String = line.chars().take(60).collect();
        title.push('…');
        title
    }
}

fn friendly_path(path: &Path) -> String {
    let text = path.display().to_string();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{RuntimeConfig, ToolsConfig};
    use crate::model::{ModelClient, ModelClientOptions};
    use crate::redact::SecretString;
    use agent_protocol::{HostCommand, HostEvent, RequestId};

    fn test_settings(root: &Path) -> HostSettings {
        let client = ModelClient::new(
            "http://127.0.0.1:1/v1",
            SecretString::new("sk-test-secret"),
            "test-model",
            ModelClientOptions::default(),
        )
        .expect("client");
        HostSettings {
            project_root: root.to_path_buf(),
            version: "0.1.0".to_owned(),
            model_name: "test-model".to_owned(),
            context_window: 128_000,
            model_client: Arc::new(client),
            agent: AgentConfig { max_iterations: 3 },
            runtime: RuntimeConfig {
                bash_path: String::new(),
                default_timeout_seconds: 10,
                max_timeout_seconds: 20,
                max_capture_bytes: 1_048_576,
                max_model_output_bytes: 65_536,
            },
            tools: ToolsConfig {
                search_limit: 100,
                search_timeout_seconds: 30,
                read_max_lines: 2_000,
                read_max_bytes: 51_200,
                read_max_line_chars: 2_000,
            },
        }
    }

    #[tokio::test]
    async fn sends_host_ready_then_stops_on_shutdown() {
        let temp = tempfile::tempdir().expect("tempdir");
        let settings = test_settings(temp.path());
        let expected_info = settings.host_info();
        let mut host = spawn_host(settings);

        assert_eq!(
            host.recv().await.expect("HostReady"),
            HostEvent::HostReady {
                host: expected_info
            }
        );

        host.send(HostCommand::Shutdown)
            .await
            .expect("shutdown command should be accepted");
        assert!(host.recv().await.is_none());
        assert!(host.wait().await.is_ok());
    }

    #[tokio::test]
    async fn unimplemented_commands_do_not_stop_the_host() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut host = spawn_host(test_settings(temp.path()));
        assert!(matches!(
            host.recv().await,
            Some(HostEvent::HostReady { .. })
        ));

        host.send(HostCommand::Interrupt {
            request_id: RequestId::from("req-1"),
        })
        .await
        .expect("interrupt command should be accepted by the channel");
        assert!(
            host.send(HostCommand::NewSession {
                request_id: RequestId::from("req-2")
            })
            .await
            .is_ok()
        );
        assert!(host.send(HostCommand::Shutdown).await.is_ok());
        assert!(host.wait().await.is_ok());
    }

    #[tokio::test]
    async fn empty_input_emits_config_error_without_starting_a_turn() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut host = spawn_host(test_settings(temp.path()));
        assert!(matches!(
            host.recv().await,
            Some(HostEvent::HostReady { .. })
        ));

        host.send(HostCommand::SubmitInput {
            request_id: RequestId::from("req-empty"),
            text: "   ".to_owned(),
            mode: agent_protocol::SubmitMode::SendOrSteer,
        })
        .await
        .expect("submit");
        let event = host.recv().await.expect("error event");
        assert!(
            matches!(event, HostEvent::Error { ref error } if error.message.contains("must not be empty")),
            "{event:?}"
        );

        assert!(host.shutdown().await.is_ok());
    }

    #[tokio::test]
    async fn new_session_resets_idle_session_and_queue() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut host = spawn_host(test_settings(temp.path()));
        assert!(matches!(
            host.recv().await,
            Some(HostEvent::HostReady { .. })
        ));
        let request_id = RequestId::from("req-new-session");
        host.send(HostCommand::NewSession {
            request_id: request_id.clone(),
        })
        .await
        .expect("new session");
        assert_eq!(
            host.recv().await,
            Some(HostEvent::SessionReset { request_id })
        );
        assert_eq!(
            host.recv().await,
            Some(HostEvent::QueuedInputsUpdated { items: Vec::new() })
        );
        assert!(host.shutdown().await.is_ok());
    }

    #[tokio::test]
    async fn new_session_cancels_active_turn_before_reset() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut host = spawn_host(test_settings(temp.path()));
        assert!(matches!(
            host.recv().await,
            Some(HostEvent::HostReady { .. })
        ));
        host.send(HostCommand::SubmitInput {
            request_id: RequestId::from("req-active"),
            text: "will be cancelled".to_owned(),
            mode: SubmitMode::SendOrSteer,
        })
        .await
        .expect("submit");
        loop {
            if matches!(host.recv().await, Some(HostEvent::TurnStarted { .. })) {
                break;
            }
        }
        let request_id = RequestId::from("req-reset-active");
        host.send(HostCommand::NewSession {
            request_id: request_id.clone(),
        })
        .await
        .expect("new session");
        let mut reset_seen = false;
        while let Some(event) = tokio::time::timeout(std::time::Duration::from_secs(3), host.recv())
            .await
            .expect("session reset timeout")
        {
            if event
                == (HostEvent::SessionReset {
                    request_id: request_id.clone(),
                })
            {
                reset_seen = true;
                break;
            }
        }
        assert!(reset_seen, "active turn did not reset the session");
        assert!(host.shutdown().await.is_ok());
    }

    #[test]
    fn channel_capacities_are_bounded() {
        assert_eq!(COMMAND_CHANNEL_CAPACITY, 64);
        assert_eq!(EVENT_CHANNEL_CAPACITY, 1024);
    }

    #[test]
    fn derives_title_from_first_non_empty_line() {
        assert_eq!(derive_title("  hello world\nsecond"), "hello world");
        let long = "a".repeat(80);
        let title = derive_title(&long);
        assert_eq!(title.chars().count(), 61);
        assert!(title.ends_with('…'));
    }
}
