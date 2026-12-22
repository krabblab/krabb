//! Puts the terminal into the window mode and restores it on exit or panic.

use super::*;
use std::io::Write as _;

type Hook = Arc<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync>;

pub(super) struct TerminalGuard {
    output: File,
    /// The panic hook from before, which also saves crash reports.
    previous: Hook,
}

impl TerminalGuard {
    pub(super) fn enter(mut output: File) -> std::io::Result<Self> {
        let restore = output.try_clone()?;

        terminal::enable_raw_mode()?;

        #[cfg(not(windows))]
        let enter = execute!(
            output,
            EnterAlternateScreen,
            event::EnableMouseCapture,
            event::EnableBracketedPaste,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        );

        #[cfg(windows)]
        let enter = execute!(output, EnterAlternateScreen, event::EnableMouseCapture);

        if let Err(error) = enter {
            let _ = terminal::disable_raw_mode();

            return Err(error);
        }

        let tui_thread = thread::current().id();
        let previous = Hook::from(std::panic::take_hook());
        let report = Arc::clone(&previous);

        std::panic::set_hook(Box::new(move |info| {
            let tui = thread::current().id() == tui_thread;

            if tui {
                leave(&restore);
            }

            report(info);

            if tui {
                // `eprintln!` would panic again when the terminal is already gone.
                let _ = writeln!(std::io::stderr(), "{PANICKED}");
            }
        }));

        Ok(Self { output, previous })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if thread::panicking() {
            return;
        }

        let previous = Arc::clone(&self.previous);

        std::panic::set_hook(Box::new(move |info| previous(info)));

        leave(&self.output);
    }
}

const PANICKED: &str =
    concat!("The TUI closed because of an internal error.\n", "Run `krabb tui` to open it again.");

/// Restores the terminal the TUI took over, so later output reaches the person's shell.
pub(super) fn leave(mut output: &File) {
    #[cfg(not(windows))]
    let _ = execute!(output, PopKeyboardEnhancementFlags, event::DisableBracketedPaste);
    let _ = execute!(output, LeaveAlternateScreen, event::DisableMouseCapture);
    let _ = terminal::disable_raw_mode();
}

/// Whether EVENT only moves the pointer, which changes the frame only by what it hovers.
pub(super) fn is_mouse_motion(event: &Event) -> bool {
    matches!(
        event,
        Event::Mouse(mouse) if matches!(mouse.kind, MouseEventKind::Moved | MouseEventKind::Drag(_))
    )
}
