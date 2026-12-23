//! Shared text glyphs and block marks used by the TUI.

pub const WORDMARK: &str = "▟▙  Fulcrum";
pub const PROMPT_ACCENT: &str = "┃";
pub const PROMPT_CORNER: &str = "╭";
pub const PROMPT_CORNER_END: &str = "╮";
pub const PROMPT_CORNER_BOTTOM: &str = "╰";
pub const PROMPT_CORNER_BOTTOM_END: &str = "╯";
pub const PROMPT_HORIZONTAL: &str = "─";
pub const PROMPT_VERTICAL: &str = "│";
pub const PROMPT_CARET: &str = "❯";
pub const TOOL_BAR: &str = "▎";
pub const SELECTION_MARKER: &str = "▌";
pub const TODO_PENDING: &str = "□";
pub const TODO_IN_PROGRESS: &str = "◐";
pub const TODO_COMPLETED: &str = "✓";
pub const TODO_CANCELLED: &str = "✗";
pub const SEPARATOR: &str = "·";
pub const ELLIPSIS: &str = "…";

pub struct Glyphs;

impl Glyphs {
    pub const WORDMARK: &'static str = WORDMARK;
    pub const PROMPT_ACCENT: &'static str = PROMPT_ACCENT;
    pub const PROMPT_CARET: &'static str = PROMPT_CARET;
    pub const TOOL_BAR: &'static str = TOOL_BAR;
    pub const SELECTION_MARKER: &'static str = SELECTION_MARKER;
}
