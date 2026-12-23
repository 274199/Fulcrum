use agent_tui::term::{TerminalControl, TerminalGuard, TerminalOptions, make_panic_hook};
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex};

struct FakeControl {
    calls: Arc<Mutex<Vec<String>>>,
    fail_at: Option<String>,
    size: (u16, u16),
}

impl FakeControl {
    fn new(fail_at: Option<&str>, size: (u16, u16)) -> (Self, Arc<Mutex<Vec<String>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                calls: calls.clone(),
                fail_at: fail_at.map(str::to_owned),
                size,
            },
            calls,
        )
    }

    fn record(&self, call: &str) -> io::Result<()> {
        self.calls.lock().unwrap().push(call.to_owned());
        if self.fail_at.as_deref() == Some(call) {
            Err(io::Error::other(format!("injected failure: {call}")))
        } else {
            Ok(())
        }
    }
}

impl TerminalControl for FakeControl {
    fn enable_raw_mode(&mut self) -> io::Result<()> {
        self.record("enable_raw")
    }

    fn disable_raw_mode(&mut self) -> io::Result<()> {
        self.record("disable_raw")
    }

    fn enter_alternate_screen(&mut self) -> io::Result<()> {
        self.record("enter_alt")
    }

    fn leave_alternate_screen(&mut self) -> io::Result<()> {
        self.record("leave_alt")
    }

    fn enable_mouse_capture(&mut self) -> io::Result<()> {
        self.record("enable_mouse")
    }

    fn disable_mouse_capture(&mut self) -> io::Result<()> {
        self.record("disable_mouse")
    }

    fn set_title(&mut self, title: &str) -> io::Result<()> {
        self.record(&format!("set_title:{title}"))
    }

    fn size(&mut self) -> io::Result<(u16, u16)> {
        Ok(self.size)
    }
}

fn recorded(calls: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    calls.lock().unwrap().clone()
}

#[test]
fn terminal_guard_enters_and_restores_in_order() {
    let (control, calls) = FakeControl::new(None, (120, 40));
    let mut guard = TerminalGuard::enter(
        control,
        TerminalOptions {
            title: "Fulcrum · project".to_owned(),
            mouse: true,
            restore_title: Some("previous".to_owned()),
        },
    )
    .expect("enter terminal");
    assert_eq!(
        recorded(&calls),
        vec![
            "enable_raw",
            "enter_alt",
            "enable_mouse",
            "set_title:Fulcrum · project"
        ]
    );
    assert!(!guard.is_restored());
    assert_eq!(guard.resize().expect("size"), (120, 40));

    guard.restore().expect("restore terminal");
    assert!(guard.is_restored());
    assert_eq!(
        recorded(&calls),
        vec![
            "enable_raw",
            "enter_alt",
            "enable_mouse",
            "set_title:Fulcrum · project",
            "disable_mouse",
            "leave_alt",
            "disable_raw",
            "set_title:previous",
        ]
    );
    // Explicit restore followed by Drop must not repeat cleanup.
    guard.restore().expect("second restore is idempotent");
    drop(guard);
    assert_eq!(recorded(&calls).len(), 8);
}

#[test]
fn terminal_guard_without_mouse_and_default_restore_title() {
    let (control, calls) = FakeControl::new(None, (80, 24));
    let guard = TerminalGuard::enter(control, TerminalOptions::new("Fulcrum · project", false))
        .expect("enter terminal");
    assert_eq!(
        recorded(&calls),
        vec!["enable_raw", "enter_alt", "set_title:Fulcrum · project"]
    );
    drop(guard);
    assert_eq!(
        recorded(&calls),
        vec![
            "enable_raw",
            "enter_alt",
            "set_title:Fulcrum · project",
            "leave_alt",
            "disable_raw",
            "set_title:",
        ]
    );
}

#[test]
fn terminal_enter_failures_roll_back_partial_setup() {
    let (control, calls) = FakeControl::new(Some("enable_mouse"), (80, 24));
    let error = TerminalGuard::enter(control, TerminalOptions::new("Fulcrum", true))
        .err()
        .expect("mouse failure propagates");
    assert!(error.to_string().contains("enable_mouse"));
    assert_eq!(
        recorded(&calls),
        vec![
            "enable_raw",
            "enter_alt",
            "enable_mouse",
            "leave_alt",
            "disable_raw",
        ]
    );

    let (control, calls) = FakeControl::new(Some("set_title:Fulcrum"), (80, 24));
    assert!(
        TerminalGuard::enter(control, TerminalOptions::new("Fulcrum", true))
            .err()
            .is_some()
    );
    assert_eq!(
        recorded(&calls),
        vec![
            "enable_raw",
            "enter_alt",
            "enable_mouse",
            "set_title:Fulcrum",
            "disable_mouse",
            "leave_alt",
            "disable_raw",
        ]
    );

    let (control, calls) = FakeControl::new(Some("enter_alt"), (80, 24));
    assert!(
        TerminalGuard::enter(control, TerminalOptions::new("Fulcrum", true))
            .err()
            .is_some()
    );
    assert_eq!(
        recorded(&calls),
        vec!["enable_raw", "enter_alt", "disable_raw"]
    );
}

#[test]
fn panic_hook_runs_terminal_cleanup_before_previous_hook() {
    let order = Arc::new(Mutex::new(Vec::new()));
    let previous_order = order.clone();
    let cleanup_order = order.clone();
    let previous = move |_: &panic::PanicHookInfo<'_>| {
        previous_order.lock().unwrap().push(2);
    };
    let hook = make_panic_hook(previous, move || {
        cleanup_order.lock().unwrap().push(1);
    });
    let old_hook = panic::take_hook();
    panic::set_hook(Box::new(hook));
    let result = panic::catch_unwind(AssertUnwindSafe(|| panic!("boom")));
    panic::set_hook(old_hook);
    assert!(result.is_err());
    assert_eq!(*order.lock().unwrap(), vec![1, 2]);
}
