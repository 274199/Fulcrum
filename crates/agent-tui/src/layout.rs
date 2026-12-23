//! Responsive layout constants and slot computation from the TUI design spec.

use crate::model::Screen;
use ratatui::layout::Rect;

pub const SESSION_SIDEBAR_WIDTH: u16 = 42;
pub const SESSION_SIDEBAR_MAX_WIDTH: u16 = 72;
pub const SESSION_CONTENT_MIN_WIDTH: u16 = 44;
pub const SESSION_CONTENT_PREFERRED_WIDTH: u16 = 64;
pub const SESSION_PANEL_SPLIT_MIN_WIDTH: u16 = 108;
pub const SESSION_TABS_COMPACT_WIDTH: u16 = 5;
pub const SESSION_TABS_COMPACT_BREAKPOINT: u16 = 12;
pub const DIALOG_WIDTH_MEDIUM: u16 = 60;
pub const DIALOG_WIDTH_LARGE: u16 = 88;
pub const DIALOG_WIDTH_XLARGE: u16 = 116;
pub const DIALOG_INSET: u16 = 3;
pub const MIN_TERMINAL_WIDTH: u16 = 60;
pub const MIN_TERMINAL_HEIGHT: u16 = 16;
pub const COMPACT_HINTS_BREAKPOINT: u16 = 86;
pub const DECORATION_HIDE_HEIGHT: u16 = 22;
pub const PROMPT_MAX_ROWS: u16 = 12;
pub const PROMPT_MIN_HEIGHT: u16 = 4;
pub const PROMPT_MAX_HEIGHT_PERCENT: u16 = 40;
pub const HINTS_HEIGHT: u16 = 1;
pub const STATUS_BAR_HEIGHT: u16 = 1;
pub const HOME_PROMPT_MAX_WIDTH: u16 = 88;
pub const HOME_PROMPT_INSET: u16 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarSetting {
    Auto,
    Hide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutOptions {
    pub sidebar: SidebarSetting,
}

impl Default for LayoutOptions {
    fn default() -> Self {
        Self {
            sidebar: SidebarSetting::Auto,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeLayout {
    pub logo: Rect,
    pub prompt: Rect,
    pub hints: Rect,
    pub cwd: Rect,
    pub compact: bool,
    pub hide_decorations: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionLayout {
    pub transcript: Rect,
    pub prompt: Rect,
    pub hints: Rect,
    pub status_bar: Rect,
    pub sidebar: Option<Rect>,
    pub compact_hints: bool,
    pub hide_decorations: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layout {
    TooSmall { area: Rect },
    Home(HomeLayout),
    Session(SessionLayout),
}

impl Layout {
    pub fn is_too_small(&self) -> bool {
        matches!(self, Self::TooSmall { .. })
    }

    pub fn rects(&self) -> Vec<Rect> {
        match self {
            Self::TooSmall { .. } => Vec::new(),
            Self::Home(home) => vec![home.logo, home.prompt, home.hints, home.cwd],
            Self::Session(session) => {
                let mut rects = vec![
                    session.transcript,
                    session.prompt,
                    session.hints,
                    session.status_bar,
                ];
                if let Some(sidebar) = session.sidebar {
                    rects.push(sidebar);
                }
                rects
            }
        }
    }
}

pub fn prompt_max_height(terminal_height: u16) -> u16 {
    let percent = terminal_height.saturating_mul(PROMPT_MAX_HEIGHT_PERCENT) / 100;
    percent.clamp(PROMPT_MIN_HEIGHT, PROMPT_MAX_ROWS)
}

pub fn compute_layout(area: Rect, screen: Screen, options: &LayoutOptions) -> Layout {
    if area.width < MIN_TERMINAL_WIDTH || area.height < MIN_TERMINAL_HEIGHT {
        return Layout::TooSmall { area };
    }
    let compact = area.width < COMPACT_HINTS_BREAKPOINT;
    let hide_decorations = area.height < DECORATION_HIDE_HEIGHT;
    match screen {
        Screen::Home => Layout::Home(compute_home(area, compact, hide_decorations)),
        Screen::Session => {
            Layout::Session(compute_session(area, options, compact, hide_decorations))
        }
    }
}

fn compute_home(area: Rect, compact: bool, hide_decorations: bool) -> HomeLayout {
    let cwd = Rect::new(area.x, area.y + area.height - 1, area.width, 1);
    let hints = Rect::new(area.x, area.y + area.height - 2, area.width, 1);

    let prompt_width = area
        .width
        .saturating_sub(HOME_PROMPT_INSET * 2)
        .clamp(1, HOME_PROMPT_MAX_WIDTH);
    let prompt_x = area.x + (area.width - prompt_width) / 2;
    let logo_height = if hide_decorations { 1 } else { 2 };
    let content_height = area.height.saturating_sub(2);
    let group_height = logo_height + 1 + PROMPT_MIN_HEIGHT;
    let start_y = area.y + content_height.saturating_sub(group_height) / 2;
    let logo = Rect::new(prompt_x, start_y, prompt_width, logo_height);
    let prompt = Rect::new(
        prompt_x,
        start_y + logo_height + 1,
        prompt_width,
        PROMPT_MIN_HEIGHT,
    );
    HomeLayout {
        logo,
        prompt,
        hints,
        cwd,
        compact,
        hide_decorations,
    }
}

fn compute_session(
    area: Rect,
    options: &LayoutOptions,
    compact_hints: bool,
    hide_decorations: bool,
) -> SessionLayout {
    let sidebar_width = sidebar_width(area, options);
    let content_width = area.width - sidebar_width;
    let sidebar = (sidebar_width > 0)
        .then(|| Rect::new(area.x + content_width, area.y, sidebar_width, area.height));

    let prompt_height = PROMPT_MIN_HEIGHT.min(prompt_max_height(area.height));
    let status_bar = Rect::new(
        area.x,
        area.y + area.height - STATUS_BAR_HEIGHT,
        content_width,
        STATUS_BAR_HEIGHT,
    );
    let hints = Rect::new(
        area.x,
        status_bar.y - HINTS_HEIGHT,
        content_width,
        HINTS_HEIGHT,
    );
    let prompt = Rect::new(
        area.x,
        hints.y - prompt_height,
        content_width,
        prompt_height,
    );
    let transcript = Rect::new(area.x, area.y, content_width, prompt.y - area.y);

    SessionLayout {
        transcript,
        prompt,
        hints,
        status_bar,
        sidebar,
        compact_hints,
        hide_decorations,
    }
}

fn sidebar_width(area: Rect, options: &LayoutOptions) -> u16 {
    if options.sidebar != SidebarSetting::Auto || area.width < SESSION_PANEL_SPLIT_MIN_WIDTH {
        return 0;
    }
    SESSION_SIDEBAR_WIDTH
        .min(SESSION_SIDEBAR_MAX_WIDTH)
        .min(area.width.saturating_sub(SESSION_CONTENT_MIN_WIDTH))
}

pub fn too_small_message() -> &'static str {
    "Terminal too small — resize to at least 60×16"
}
