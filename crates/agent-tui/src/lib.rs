//! Fulcrum TUI client: protocol contract state, theme, layout and terminal lifecycle.

pub mod action;
pub mod app;
pub mod clock;
pub mod glyphs;
pub mod layout;
pub mod model;
pub mod prompt;
pub mod reducer;
pub mod term;
pub mod testing;
pub mod theme;
pub mod view;

pub use action::{RequestIds, UiAction};
pub use app::{LEADER_TIMEOUT, TuiApp};
pub use clock::{Clock, ManualClock, SystemClock};
pub use layout::{
    HomeLayout, Layout, LayoutOptions, SessionLayout, SidebarSetting, compute_layout,
};
pub use model::{
    ApprovalResolution, AssistantStatus, DiffOutcome, FileCompletionsView, InputAcceptedView,
    Screen, ToolBlockStatus, TranscriptEntry, UiError, UiState,
};
pub use prompt::PromptBuffer;
pub use reducer::apply_event;
pub use term::{
    CrosstermControl, TerminalControl, TerminalGuard, TerminalOptions, install_panic_hook,
};
pub use theme::{
    ColorCapability, InteractionState, ResolvedTheme, ThemeError, ThemeFile, ThemeMode,
    ThemeRenderer, ThemeVariant, detect_system_variant,
};
pub use view::{
    SPINNER_FRAMES, ViewContext, render_app_buffer, render_app_buffer_with_context,
    render_app_snapshot, render_app_snapshot_with_context, render_app_with_context,
    render_snapshot, snapshot_lines, spinner_glyph,
};
