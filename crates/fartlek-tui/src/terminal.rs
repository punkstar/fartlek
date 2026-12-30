//! The terminal: taken over while the interface is open, and given back as it was (TUI-8).

use std::io::{self, BufWriter, Stdout, Write, stdout};
use std::mem::ManuallyDrop;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::backend::CrosstermBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect, Size};
use ratatui::{TerminalOptions, Viewport};

/// The size of a terminal that does not say how large it is.
const USUAL: Size = Size::new(80, 24);

/// Whether there is something to give back.
static TAKEN: AtomicBool = AtomicBool::new(false);

/// The terminal while it is taken over. It is given back when this is dropped, and before the message
/// of a panic is printed.
pub struct Terminal {
    /// Never dropped. What it has not written yet must not come after the terminal was given back.
    inner: ManuallyDrop<ratatui::Terminal<CrosstermBackend<BufWriter<Stdout>>>>,
    size: Size,
}

impl Terminal {
    pub fn take() -> io::Result<Self> {
        give_back_on_panic();
        // First, so that whatever fails after this is put right too.
        TAKEN.store(true, Ordering::SeqCst);
        let taken = Self::set_up();
        if taken.is_err() {
            give_back();
        }
        taken
    }

    fn set_up() -> io::Result<Self> {
        enable_raw_mode()?;
        execute!(
            stdout(),
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste,
            Hide
        )?;
        // The frames have no colour if none is wanted. This library would look at NO_COLOR by itself,
        // and not at `--color`.
        crossterm::style::force_color_output(true);
        let size = size();
        let backend = CrosstermBackend::new(BufWriter::new(stdout()));
        // Not the whole screen as ratatui understands it, because it would ask `/dev/tty` how large
        // that is, and not the terminal that is drawn on.
        let viewport = Viewport::Fixed(Rect::from((Position::ORIGIN, size)));
        let inner = ratatui::Terminal::with_options(backend, TerminalOptions { viewport })?;
        Ok(Self {
            inner: ManuallyDrop::new(inner),
            size,
        })
    }

    /// How large it is now.
    pub fn size(&self) -> Size {
        size()
    }

    /// Draws what is different from the last frame.
    pub fn draw(&mut self, size: Size, draw: impl FnOnce(&mut Buffer)) -> io::Result<()> {
        if size != self.size {
            self.inner.resize(Rect::from((Position::ORIGIN, size)))?;
            self.size = size;
        }
        self.inner.draw(|frame| draw(frame.buffer_mut()))?;
        Ok(())
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        give_back();
    }
}

fn size() -> Size {
    match rustix::termios::tcgetwinsize(stdout()) {
        Ok(size) if size.ws_col > 0 && size.ws_row > 0 => Size::new(size.ws_col, size.ws_row),
        _ => USUAL,
    }
}

/// Undoes everything, in the reverse order. Does nothing if that has happened.
fn give_back() {
    if !TAKEN.swap(false, Ordering::SeqCst) {
        return;
    }
    // If the terminal is gone, there is nothing to give back, and nobody to tell.
    let _ = execute!(
        stdout(),
        Show,
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen
    );
    let _ = disable_raw_mode();
    let _ = stdout().flush();
}

/// Has a panic, in any thread, give the terminal back before anything is said about it. Otherwise that
/// would be on a screen that goes away.
fn give_back_on_panic() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let say = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic| {
            give_back();
            say(panic);
        }));
    });
}
