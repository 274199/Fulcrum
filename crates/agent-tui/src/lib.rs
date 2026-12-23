//! Fulcrum TUI client contract consumption and test skeleton (T0).
//!
//! This crate owns presentation state only: it reduces protocol events into UI state,
//! maps UI actions to host commands, and keeps all timing injectable for tests.

pub mod action;
pub mod clock;
pub mod model;
pub mod reducer;
pub mod testing;
pub mod view;

pub use action::{RequestIds, UiAction};
pub use clock::{Clock, ManualClock, SystemClock};
pub use model::{
    ApprovalResolution, AssistantStatus, DiffOutcome, FileCompletionsView, InputAcceptedView,
    Screen, ToolBlockStatus, TranscriptEntry, UiError, UiState,
};
pub use reducer::apply_event;
pub use view::{render_snapshot, snapshot_lines};
