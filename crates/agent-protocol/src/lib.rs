//! Version 1 of the command/event contract between the Fulcrum host and UI clients.
//!
//! Types in this crate are view-oriented and intentionally free of runtime dependencies.
//! Protocol v1 is frozen; incompatible changes require a new protocol version.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Current command/event protocol version reported in [`HostInfo::protocol_version`].
pub const PROTOCOL_VERSION: u32 = 1;

macro_rules! id_type {
    ($name:ident) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_owned())
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

id_type!(SessionId);
id_type!(TurnId);
id_type!(RequestId);
id_type!(MessageId);
id_type!(ToolCallId);
id_type!(ApprovalId);
id_type!(DiffRequestId);

/// Startup metadata sent once in [`HostEvent::HostReady`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostInfo {
    pub version: String,
    pub protocol_version: u32,
    pub cwd: String,
    pub model: String,
    pub context_window: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmitMode {
    /// Send when idle, or steer the running turn at its next safe boundary.
    SendOrSteer,
    /// Send automatically after the running turn ends.
    Queue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    Confirm,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffScope {
    LastTurn,
    SessionBaseline,
}

/// Commands sent from a UI client to the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostCommand {
    SubmitInput {
        request_id: RequestId,
        text: String,
        mode: SubmitMode,
    },
    Interrupt {
        request_id: RequestId,
    },
    ResolveApproval {
        approval_id: ApprovalId,
        decision: ApprovalDecision,
    },
    Retry {
        request_id: RequestId,
        turn_id: Option<TurnId>,
    },
    RequestDiff {
        request_id: DiffRequestId,
        scope: DiffScope,
        file: Option<String>,
    },
    RequestFileCompletions {
        request_id: RequestId,
        query: String,
    },
    NewSession {
        request_id: RequestId,
    },
    Shutdown,
}

impl HostCommand {
    /// Stable command name for logs and diagnostics. Does not expose command payloads.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::SubmitInput { .. } => "submit_input",
            Self::Interrupt { .. } => "interrupt",
            Self::ResolveApproval { .. } => "resolve_approval",
            Self::Retry { .. } => "retry",
            Self::RequestDiff { .. } => "request_diff",
            Self::RequestFileCompletions { .. } => "request_file_completions",
            Self::NewSession { .. } => "new_session",
            Self::Shutdown => "shutdown",
        }
    }
}

/// Events sent from the host to a UI client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostEvent {
    HostReady {
        host: HostInfo,
    },
    InputAccepted {
        request_id: RequestId,
        mode: SubmitMode,
    },
    QueuedInputsUpdated {
        items: Vec<QueuedInputView>,
    },
    SessionTitleUpdated {
        title: SessionTitleView,
    },
    SessionReset {
        request_id: RequestId,
    },
    TurnStarted {
        session_id: SessionId,
        turn_id: TurnId,
    },
    AssistantStarted {
        session_id: SessionId,
        turn_id: TurnId,
        message_id: MessageId,
    },
    AssistantDelta {
        session_id: SessionId,
        turn_id: TurnId,
        message_id: MessageId,
        delta: String,
    },
    AssistantFinished {
        session_id: SessionId,
        turn_id: TurnId,
        message_id: MessageId,
        reason: AssistantFinishReason,
        duration_ms: u64,
        tokens_per_second: Option<f64>,
    },
    ToolCallStarted {
        session_id: SessionId,
        turn_id: TurnId,
        tool_call_id: ToolCallId,
        tool_name: ToolName,
        summary: String,
    },
    ToolOutput {
        tool_call_id: ToolCallId,
        chunk: String,
    },
    ToolFinished {
        session_id: SessionId,
        turn_id: TurnId,
        result: ToolResultView,
    },
    ContextUpdated {
        context: ContextView,
    },
    TodoUpdated {
        items: Vec<TodoItem>,
    },
    FileChangesUpdated {
        files: Vec<FileChangeView>,
    },
    ApprovalRequested {
        request: ApprovalRequestView,
    },
    ApprovalResolved {
        approval_id: ApprovalId,
        decision: ApprovalDecision,
    },
    FileCompletionsUpdated {
        request_id: RequestId,
        candidates: Vec<FileCompletionItem>,
        truncated: bool,
    },
    FileDiffReady {
        request_id: DiffRequestId,
        diff: FileDiffView,
    },
    FileDiffFailed {
        request_id: DiffRequestId,
        error: RequestErrorView,
    },
    TurnCancelled {
        session_id: SessionId,
        turn_id: TurnId,
    },
    Completed {
        session_id: SessionId,
        turn_id: TurnId,
        status: CompletionStatus,
    },
    Error {
        error: HostErrorView,
    },
}

impl HostEvent {
    /// Stable event name for logs and diagnostics. Does not expose event payloads.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::HostReady { .. } => "host_ready",
            Self::InputAccepted { .. } => "input_accepted",
            Self::QueuedInputsUpdated { .. } => "queued_inputs_updated",
            Self::SessionTitleUpdated { .. } => "session_title_updated",
            Self::SessionReset { .. } => "session_reset",
            Self::TurnStarted { .. } => "turn_started",
            Self::AssistantStarted { .. } => "assistant_started",
            Self::AssistantDelta { .. } => "assistant_delta",
            Self::AssistantFinished { .. } => "assistant_finished",
            Self::ToolCallStarted { .. } => "tool_call_started",
            Self::ToolOutput { .. } => "tool_output",
            Self::ToolFinished { .. } => "tool_finished",
            Self::ContextUpdated { .. } => "context_updated",
            Self::TodoUpdated { .. } => "todo_updated",
            Self::FileChangesUpdated { .. } => "file_changes_updated",
            Self::ApprovalRequested { .. } => "approval_requested",
            Self::ApprovalResolved { .. } => "approval_resolved",
            Self::FileCompletionsUpdated { .. } => "file_completions_updated",
            Self::FileDiffReady { .. } => "file_diff_ready",
            Self::FileDiffFailed { .. } => "file_diff_failed",
            Self::TurnCancelled { .. } => "turn_cancelled",
            Self::Completed { .. } => "completed",
            Self::Error { .. } => "error",
        }
    }

    /// High-frequency events that may be merged or dropped under backpressure.
    /// State-bearing events must always be delivered.
    pub fn is_coalescible(&self) -> bool {
        matches!(self, Self::AssistantDelta { .. } | Self::ToolOutput { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedInputView {
    pub request_id: RequestId,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionTitleStatus {
    Pending,
    Generating,
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTitleView {
    pub text: Option<String>,
    pub status: SessionTitleStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistantFinishReason {
    Completed,
    Interrupted,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletionStatus {
    Completed,
    Cancelled,
    Failed,
    MaxIterations,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCategory {
    Config,
    Auth,
    RateLimit,
    Network,
    Protocol,
    ContextLengthExceeded,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostErrorView {
    pub category: ErrorCategory,
    pub message: String,
    pub retryable: bool,
    pub details: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestErrorView {
    pub message: String,
    pub retryable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageSource {
    /// Usage reported by the model API. Only this source may display a percentage.
    Reported,
    /// Local estimate. Clients must label it as estimated and hide percentages.
    Estimated,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextView {
    pub tokens: u64,
    pub used_percent: Option<f64>,
    pub source: UsageSource,
    pub context_window: u64,
    pub cached_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoItem {
    pub text: String,
    pub status: TodoStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeStatus {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChangeView {
    pub path: String,
    pub status: FileChangeStatus,
    pub added_lines: u32,
    pub removed_lines: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRequestView {
    pub approval_id: ApprovalId,
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub tool_call_id: ToolCallId,
    pub command: String,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineRange {
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileCompletionItem {
    pub path: String,
    pub line_range: Option<LineRange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDiffView {
    pub path: String,
    pub old_path: Option<String>,
    pub status: FileChangeStatus,
    pub added_lines: u32,
    pub removed_lines: u32,
    pub binary: bool,
    pub too_large: bool,
    pub hunks: Vec<DiffHunk>,
    pub notice: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffHunk {
    pub header: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffLineKind {
    Context,
    Added,
    Removed,
    NoNewline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub content: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolName {
    Read,
    Glob,
    Grep,
    Edit,
    Write,
    Patch,
    Shell,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolRunStatus {
    Success,
    Error,
    Cancelled,
    TimedOut,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolStats {
    pub added_lines: Option<u32>,
    pub removed_lines: Option<u32>,
    pub file_count: Option<u32>,
    pub match_count: Option<u32>,
    pub exit_code: Option<i32>,
    pub truncated: bool,
    pub timed_out: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrepMatchView {
    pub path: String,
    pub line: u32,
    pub preview: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteOutcome {
    Created,
    Overwritten,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchOperation {
    Added,
    Updated,
    Deleted,
    Moved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchFileOutcome {
    pub path: String,
    pub old_path: Option<String>,
    pub operation: PatchOperation,
    pub added_lines: u32,
    pub removed_lines: u32,
    pub diff: Option<FileDiffView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolResultBody {
    Read {
        content: String,
        line_range: Option<LineRange>,
    },
    Glob {
        paths: Vec<String>,
    },
    Grep {
        matches: Vec<GrepMatchView>,
    },
    Diff {
        files: Vec<FileDiffView>,
    },
    /// Plain model-facing content for tools without a richer structured view yet.
    Text {
        content: String,
    },
    Write {
        path: String,
        outcome: WriteOutcome,
        lines: usize,
        preview: String,
    },
    Patch {
        files: Vec<PatchFileOutcome>,
    },
    Shell {
        exit_code: Option<i32>,
        output: String,
        timed_out: bool,
        truncated: bool,
        wall_time_seconds: f64,
    },
    Empty,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolResultView {
    pub tool_call_id: ToolCallId,
    pub tool_name: ToolName,
    pub status: ToolRunStatus,
    pub duration_ms: u64,
    pub summary: String,
    pub stats: ToolStats,
    pub body: ToolResultBody,
    pub error: Option<String>,
}

impl ToolResultView {
    pub fn empty(tool_call_id: ToolCallId, tool_name: ToolName) -> Self {
        Self {
            tool_call_id,
            tool_name,
            status: ToolRunStatus::Success,
            duration_ms: 0,
            summary: String::new(),
            stats: ToolStats::default(),
            body: ToolResultBody::Empty,
            error: None,
        }
    }
}
