//! View-oriented state owned by the TUI. It is derived exclusively from protocol events.

use agent_protocol::{
    ApprovalDecision, ApprovalId, ApprovalRequestView, AssistantFinishReason, CompletionStatus,
    ContextView, DiffRequestId, FileChangeView, FileCompletionItem, FileDiffView, HostErrorView,
    HostInfo, MessageId, QueuedInputView, RequestErrorView, RequestId, SessionId, SessionTitleView,
    SubmitMode, TodoItem, ToolCallId, ToolName, ToolResultView, ToolRunStatus, TurnId,
};
use std::collections::BTreeMap;
use std::time::Instant;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum UiError {
    #[error("protocol version mismatch: expected {expected}, got {actual}")]
    ProtocolVersionMismatch { expected: u32, actual: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Home,
    Session,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputAcceptedView {
    pub request_id: RequestId,
    pub mode: SubmitMode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileCompletionsView {
    pub request_id: RequestId,
    pub candidates: Vec<FileCompletionItem>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffOutcome {
    Ready(FileDiffView),
    Failed(RequestErrorView),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalResolution {
    pub approval_id: ApprovalId,
    pub decision: ApprovalDecision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssistantStatus {
    Streaming,
    Completed,
    Interrupted,
    Failed,
}

impl AssistantStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Streaming => "streaming",
            Self::Completed => "completed",
            Self::Interrupted => "interrupted",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolBlockStatus {
    Running,
    Success,
    Error,
    Cancelled,
    TimedOut,
}

impl ToolBlockStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Success => "success",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
        }
    }
}

impl From<ToolRunStatus> for ToolBlockStatus {
    fn from(status: ToolRunStatus) -> Self {
        match status {
            ToolRunStatus::Success => Self::Success,
            ToolRunStatus::Error => Self::Error,
            ToolRunStatus::Cancelled => Self::Cancelled,
            ToolRunStatus::TimedOut => Self::TimedOut,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TranscriptEntry {
    User {
        text: String,
    },
    Assistant {
        turn_id: TurnId,
        message_id: MessageId,
        text: String,
        status: AssistantStatus,
        finish_reason: Option<AssistantFinishReason>,
        duration_ms: Option<u64>,
        tokens_per_second: Option<f64>,
    },
    Tool {
        turn_id: TurnId,
        tool_call_id: ToolCallId,
        tool_name: ToolName,
        summary: String,
        streamed_output: String,
        status: ToolBlockStatus,
        result: Option<ToolResultView>,
    },
    Error {
        error: HostErrorView,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct UiState {
    pub host: Option<HostInfo>,
    pub screen: Screen,
    pub session_id: Option<SessionId>,
    pub title: Option<SessionTitleView>,
    pub active_turn: Option<TurnId>,
    pub turn_started_at: Option<Instant>,
    pub last_completion: Option<CompletionStatus>,
    pub last_completion_turn: Option<TurnId>,
    pub last_cancelled_turn: Option<TurnId>,
    pub queue: Vec<QueuedInputView>,
    pub last_input_accepted: Option<InputAcceptedView>,
    pub context: Option<ContextView>,
    pub todos: Vec<TodoItem>,
    pub files: Vec<FileChangeView>,
    pub approval: Option<ApprovalRequestView>,
    pub approval_resolutions: Vec<ApprovalResolution>,
    pub completions: Option<FileCompletionsView>,
    pub diffs: BTreeMap<DiffRequestId, DiffOutcome>,
    pub errors: Vec<HostErrorView>,
    pub transcript: Vec<TranscriptEntry>,
    pub last_reset_request: Option<RequestId>,
}

impl UiState {
    pub fn new() -> Self {
        Self {
            host: None,
            screen: Screen::Home,
            session_id: None,
            title: None,
            active_turn: None,
            turn_started_at: None,
            last_completion: None,
            last_completion_turn: None,
            last_cancelled_turn: None,
            queue: Vec::new(),
            last_input_accepted: None,
            context: None,
            todos: Vec::new(),
            files: Vec::new(),
            approval: None,
            approval_resolutions: Vec::new(),
            completions: None,
            diffs: BTreeMap::new(),
            errors: Vec::new(),
            transcript: Vec::new(),
            last_reset_request: None,
        }
    }

    pub fn record_user_message(&mut self, text: impl Into<String>) {
        self.transcript
            .push(TranscriptEntry::User { text: text.into() });
    }

    pub fn reset_session(&mut self, request_id: RequestId) {
        self.screen = Screen::Home;
        self.session_id = None;
        self.title = None;
        self.active_turn = None;
        self.turn_started_at = None;
        self.last_completion = None;
        self.last_completion_turn = None;
        self.last_cancelled_turn = None;
        self.queue.clear();
        self.last_input_accepted = None;
        self.context = None;
        self.todos.clear();
        self.files.clear();
        self.approval = None;
        self.approval_resolutions.clear();
        self.completions = None;
        self.diffs.clear();
        self.errors.clear();
        self.transcript.clear();
        self.last_reset_request = Some(request_id);
    }
}

impl Default for UiState {
    fn default() -> Self {
        Self::new()
    }
}
