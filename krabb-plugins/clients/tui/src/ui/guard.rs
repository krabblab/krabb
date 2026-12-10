//! Puts the terminal into the window mode and restores it on exit or panic.

use super::*;

pub(super) struct TerminalGuard {
    output: File,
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
        let previous = std::panic::take_hook();

        std::panic::set_hook(Box::new(move |info| {
            let tui = thread::current().id() == tui_thread;

            if tui {
                leave(&restore);
            }

            previous(info);

            if tui {
                eprintln!("{PANICKED}");
            }
        }));

        Ok(Self { output })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if thread::panicking() {
            return;
        }

        let _ = std::panic::take_hook();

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
