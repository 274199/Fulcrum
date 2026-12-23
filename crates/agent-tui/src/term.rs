//! Terminal lifecycle: raw mode, alternate screen, mouse capture, title, panic cleanup.

use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, SetTitle, disable_raw_mode, enable_raw_mode,
};
use std::io::{self, stdout};
use std::panic::{self, PanicHookInfo};
use std::sync::atomic::{AtomicBool, Ordering};

static TERMINAL_ACTIVE: AtomicBool = AtomicBool::new(false);
static MOUSE_CAPTURE_ENABLED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalOptions {
    pub title: String,
    pub mouse: bool,
    /// Title written when restoring; empty string clears it when `None`.
    pub restore_title: Option<String>,
}

impl TerminalOptions {
    pub fn new(title: impl Into<String>, mouse: bool) -> Self {
        Self {
            title: title.into(),
            mouse,
            restore_title: None,
        }
    }
}

pub trait TerminalControl {
    fn enable_raw_mode(&mut self) -> io::Result<()>;
    fn disable_raw_mode(&mut self) -> io::Result<()>;
    fn enter_alternate_screen(&mut self) -> io::Result<()>;
    fn leave_alternate_screen(&mut self) -> io::Result<()>;
    fn enable_mouse_capture(&mut self) -> io::Result<()>;
    fn disable_mouse_capture(&mut self) -> io::Result<()>;
    fn set_title(&mut self, title: &str) -> io::Result<()>;
    fn size(&mut self) -> io::Result<(u16, u16)>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CrosstermControl;

impl TerminalControl for CrosstermControl {
    fn enable_raw_mode(&mut self) -> io::Result<()> {
        enable_raw_mode()
    }

    fn disable_raw_mode(&mut self) -> io::Result<()> {
        disable_raw_mode()
    }

    fn enter_alternate_screen(&mut self) -> io::Result<()> {
        execute!(stdout(), EnterAlternateScreen).map(|_| ())
    }

    fn leave_alternate_screen(&mut self) -> io::Result<()> {
        execute!(stdout(), LeaveAlternateScreen).map(|_| ())
    }

    fn enable_mouse_capture(&mut self) -> io::Result<()> {
        execute!(stdout(), EnableMouseCapture).map(|_| ())
    }

    fn disable_mouse_capture(&mut self) -> io::Result<()> {
        execute!(stdout(), DisableMouseCapture).map(|_| ())
    }

    fn set_title(&mut self, title: &str) -> io::Result<()> {
        execute!(stdout(), SetTitle(title)).map(|_| ())
    }

    fn size(&mut self) -> io::Result<(u16, u16)> {
        crossterm::terminal::size()
    }
}

pub struct TerminalGuard<C: TerminalControl = CrosstermControl> {
    control: C,
    options: TerminalOptions,
    restored: bool,
}

impl<C: TerminalControl> TerminalGuard<C> {
    pub fn enter(mut control: C, options: TerminalOptions) -> io::Result<Self> {
        control.enable_raw_mode()?;
        if let Err(error) = control.enter_alternate_screen() {
            let _ = control.disable_raw_mode();
            return Err(error);
        }
        if options.mouse
            && let Err(error) = control.enable_mouse_capture()
        {
            let _ = control.leave_alternate_screen();
            let _ = control.disable_raw_mode();
            return Err(error);
        }
        if let Err(error) = control.set_title(&options.title) {
            if options.mouse {
                let _ = control.disable_mouse_capture();
            }
            let _ = control.leave_alternate_screen();
            let _ = control.disable_raw_mode();
            return Err(error);
        }
        TERMINAL_ACTIVE.store(true, Ordering::SeqCst);
        MOUSE_CAPTURE_ENABLED.store(options.mouse, Ordering::SeqCst);
        Ok(Self {
            control,
            options,
            restored: false,
        })
    }

    pub fn restore(&mut self) -> io::Result<()> {
        if self.restored {
            return Ok(());
        }
        self.restored = true;
        let mut first_error = None;
        let mut record = |result: io::Result<()>| {
            if let Err(error) = result
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        };
        if self.options.mouse {
            record(self.control.disable_mouse_capture());
        }
        record(self.control.leave_alternate_screen());
        record(self.control.disable_raw_mode());
        let restore_title = self.options.restore_title.as_deref().unwrap_or("");
        record(self.control.set_title(restore_title));
        TERMINAL_ACTIVE.store(false, Ordering::SeqCst);
        MOUSE_CAPTURE_ENABLED.store(false, Ordering::SeqCst);
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    pub fn resize(&mut self) -> io::Result<(u16, u16)> {
        self.control.size()
    }

    pub fn is_restored(&self) -> bool {
        self.restored
    }

    pub fn options(&self) -> &TerminalOptions {
        &self.options
    }
}

impl<C: TerminalControl> Drop for TerminalGuard<C> {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

pub fn make_panic_hook<P>(
    previous: P,
    cleanup: impl Fn() + Send + Sync + 'static,
) -> impl Fn(&PanicHookInfo<'_>) + Send + Sync + 'static
where
    P: Fn(&PanicHookInfo<'_>) + Send + Sync + 'static,
{
    move |info| {
        cleanup();
        previous(info);
    }
}

pub fn install_panic_hook() {
    let previous = panic::take_hook();
    panic::set_hook(Box::new(make_panic_hook(
        previous,
        cleanup_stdout_best_effort,
    )));
}

pub fn cleanup_stdout_best_effort() {
    if !TERMINAL_ACTIVE.swap(false, Ordering::SeqCst) {
        return;
    }
    let mut control = CrosstermControl;
    if MOUSE_CAPTURE_ENABLED.swap(false, Ordering::SeqCst) {
        let _ = control.disable_mouse_capture();
    }
    let _ = control.leave_alternate_screen();
    let _ = control.disable_raw_mode();
    let _ = control.set_title("Fulcrum");
}
