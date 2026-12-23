//! Fulcrum TUI client: protocol contract state, theme, layout and terminal lifecycle.

pub mod action;
pub mod clock;
pub mod glyphs;
pub mod layout;
pub mod model;
pub mod reducer;
pub mod term;
pub mod testing;
pub mod theme;
pub mod view;

pub use action::{RequestIds, UiAction};
pub use clock::{Clock, ManualClock, SystemClock};
pub use layout::{
    HomeLayout, Layout, LayoutOptions, SessionLayout, SidebarSetting, compute_layout,
};
pub use model::{
    ApprovalResolution, AssistantStatus, DiffOutcome, FileCompletionsView, InputAcceptedView,
    Screen, ToolBlockStatus, TranscriptEntry, UiError, UiState,
};
pub use reducer::apply_event;
pub use term::{
    CrosstermControl, TerminalControl, TerminalGuard, TerminalOptions, install_panic_hook,
};
pub use theme::{
    ColorCapability, InteractionState, ResolvedTheme, ThemeError, ThemeFile, ThemeMode,
    ThemeRenderer, ThemeVariant, detect_system_variant,
};
pub use view::{render_app_buffer, render_app_snapshot, render_snapshot, snapshot_lines};
