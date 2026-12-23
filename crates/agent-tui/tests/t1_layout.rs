use agent_tui::layout::{
    COMPACT_HINTS_BREAKPOINT, DECORATION_HIDE_HEIGHT, HINTS_HEIGHT, Layout, LayoutOptions,
    MIN_TERMINAL_HEIGHT, MIN_TERMINAL_WIDTH, PROMPT_MAX_ROWS, SESSION_CONTENT_MIN_WIDTH,
    SESSION_PANEL_SPLIT_MIN_WIDTH, SESSION_SIDEBAR_WIDTH, STATUS_BAR_HEIGHT, SidebarSetting,
    compute_layout, prompt_max_height, too_small_message,
};
use agent_tui::model::Screen;
use ratatui::layout::Rect;

const BREAKPOINTS: &[(u16, u16)] = &[
    (60, 16),
    (80, 24),
    (86, 24),
    (100, 30),
    (107, 30),
    (108, 30),
    (120, 40),
    (200, 60),
];

fn area(width: u16, height: u16) -> Rect {
    Rect::new(0, 0, width, height)
}

fn assert_inside(rect: Rect, outer: Rect, context: &str) {
    assert!(rect.width > 0, "{context}: zero width {rect:?}");
    assert!(rect.height > 0, "{context}: zero height {rect:?}");
    assert!(rect.x >= outer.x, "{context}: left out of bounds {rect:?}");
    assert!(rect.y >= outer.y, "{context}: top out of bounds {rect:?}");
    assert!(
        rect.x + rect.width <= outer.x + outer.width,
        "{context}: right out of bounds {rect:?} in {outer:?}"
    );
    assert!(
        rect.y + rect.height <= outer.y + outer.height,
        "{context}: bottom out of bounds {rect:?} in {outer:?}"
    );
}

fn assert_disjoint(rects: &[Rect], context: &str) {
    for (index, left) in rects.iter().enumerate() {
        for right in &rects[index + 1..] {
            let overlap_x = left.x < right.x + right.width && right.x < left.x + left.width;
            let overlap_y = left.y < right.y + right.height && right.y < left.y + left.height;
            assert!(
                !(overlap_x && overlap_y),
                "{context}: overlap between {left:?} and {right:?}"
            );
        }
    }
}

#[test]
fn all_breakpoints_compute_valid_non_overlapping_layouts() {
    for &(width, height) in BREAKPOINTS {
        let outer = area(width, height);
        for screen in [Screen::Home, Screen::Session] {
            for sidebar in [SidebarSetting::Auto, SidebarSetting::Hide] {
                let options = LayoutOptions { sidebar };
                let layout = compute_layout(outer, screen, &options);
                let context = format!("{screen:?} {width}x{height} {sidebar:?}");
                assert!(!layout.is_too_small(), "{context}");
                let rects = layout.rects();
                assert!(!rects.is_empty(), "{context}");
                for rect in &rects {
                    assert_inside(*rect, outer, &context);
                }
                assert_disjoint(&rects, &context);
            }
        }
    }
}

#[test]
fn session_layout_breaks_down_by_width_breakpoints() {
    for &(width, height) in BREAKPOINTS {
        let outer = area(width, height);
        let layout = compute_layout(outer, Screen::Session, &LayoutOptions::default());
        let Layout::Session(session) = layout else {
            panic!("expected session layout for {width}x{height}");
        };

        if width >= SESSION_PANEL_SPLIT_MIN_WIDTH {
            let sidebar = session.sidebar.expect("sidebar visible at >=108");
            assert_eq!(sidebar.width, SESSION_SIDEBAR_WIDTH);
            assert_eq!(sidebar.height, height);
            assert_eq!(sidebar.x + sidebar.width, width);
            assert_eq!(
                session.transcript.width,
                width - SESSION_SIDEBAR_WIDTH,
                "main column width"
            );
            assert!(session.transcript.width >= 64, "content preferred min");
            assert_eq!(session.prompt.width, session.transcript.width);
            assert_eq!(session.hints.width, session.transcript.width);
            assert_eq!(session.status_bar.width, session.transcript.width);
            assert!(!session.compact_hints);
        } else {
            assert!(session.sidebar.is_none(), "sidebar hidden below 108");
            assert_eq!(session.transcript.width, width);
            assert!(session.transcript.width >= SESSION_CONTENT_MIN_WIDTH);
            assert_eq!(session.prompt.width, width);
            assert_eq!(session.compact_hints, width < COMPACT_HINTS_BREAKPOINT);
        }

        assert_eq!(session.hints.height, HINTS_HEIGHT);
        assert_eq!(session.status_bar.height, STATUS_BAR_HEIGHT);
        assert_eq!(session.status_bar.y + session.status_bar.height, height);
        assert_eq!(session.hints.y + session.hints.height, session.status_bar.y);
        assert_eq!(session.prompt.y + session.prompt.height, session.hints.y);
        assert_eq!(
            session.transcript.y + session.transcript.height,
            session.prompt.y
        );
        assert!(session.transcript.height >= 1);
        assert!(session.prompt.height <= prompt_max_height(height));
        assert_eq!(session.hide_decorations, height < DECORATION_HIDE_HEIGHT);
        assert_eq!(session.transcript.x, 0);
    }
}

#[test]
fn sidebar_can_be_hidden_even_on_wide_terminals() {
    let layout = compute_layout(
        area(200, 60),
        Screen::Session,
        &LayoutOptions {
            sidebar: SidebarSetting::Hide,
        },
    );
    let Layout::Session(session) = layout else {
        panic!("session layout");
    };
    assert!(session.sidebar.is_none());
    assert_eq!(session.transcript.width, 200);
    assert_eq!(session.prompt.width, 200);
}

#[test]
fn too_small_terminals_only_show_resize_prompt() {
    for (width, height) in [
        (MIN_TERMINAL_WIDTH - 1, 24),
        (MIN_TERMINAL_WIDTH, MIN_TERMINAL_HEIGHT - 1),
        (40, 10),
    ] {
        let outer = area(width, height);
        let layout = compute_layout(outer, Screen::Session, &LayoutOptions::default());
        assert!(layout.is_too_small());
        assert!(layout.rects().is_empty());
        assert_eq!(layout, Layout::TooSmall { area: outer });
    }
    assert_eq!(
        too_small_message(),
        "Terminal too small — resize to at least 60×16"
    );
}

#[test]
fn prompt_height_cap_respects_rows_and_40_percent() {
    assert_eq!(prompt_max_height(16), 6);
    assert_eq!(prompt_max_height(24), 9);
    assert_eq!(prompt_max_height(30), PROMPT_MAX_ROWS);
    assert_eq!(prompt_max_height(60), PROMPT_MAX_ROWS);
    assert_eq!(prompt_max_height(10), 4);
}
