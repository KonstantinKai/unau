//! Raw mode and the alternate screen. Release builds abort on panic, so
//! destructors never run then: a panic hook restores the terminal instead.
//!
//! The interface draws on stderr, so `--out -` can send the review down
//! stdout into a file or a pipe while the screen stays on the terminal.

use crossterm::{
    cursor::{Hide, Show},
    event::{DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange},
    execute, queue,
    terminal::{
        BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen,
        disable_raw_mode, enable_raw_mode,
    },
};
use ratatui::{
    Frame, Terminal,
    backend::{Backend, CrosstermBackend},
    layout::Rect,
};
use std::io::{self, Stderr};

pub type Tui = Terminal<CrosstermBackend<Stderr>>;

/// Installs the restoring panic hook, then takes over the terminal. The hook
/// goes in first so a panic during setup still leaves a usable shell.
pub fn start() -> io::Result<Tui> {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = leave();
        previous(info);
    }));
    enter()?;
    Terminal::new(CrosstermBackend::new(io::stderr()))
}

pub fn enter() -> io::Result<()> {
    enable_raw_mode()?;
    // The cursor goes before anything is drawn; otherwise it is seen running
    // across the first frame.
    execute!(
        io::stderr(),
        EnterAlternateScreen,
        Hide,
        EnableBracketedPaste,
        // Lets the working-tree check pause while another window has focus.
        // Terminals that never report focus simply keep it checking.
        EnableFocusChange
    )
}

/// Draws one frame as a synchronized update, so terminals that support it
/// show the frame whole instead of line by line; others ignore the markers.
pub fn draw(tui: &mut Tui, render: impl FnOnce(&mut Frame)) -> io::Result<()> {
    queue!(tui.backend_mut(), BeginSynchronizedUpdate)?;
    tui.draw(render)?;
    execute!(tui.backend_mut(), EndSynchronizedUpdate)
}

pub fn leave() -> io::Result<()> {
    let raw = disable_raw_mode();
    execute!(
        io::stderr(),
        DisableFocusChange,
        DisableBracketedPaste,
        LeaveAlternateScreen,
        Show
    )?;
    raw
}

/// Gives the terminal to another program, then takes it back.
pub fn suspend<T>(tui: &mut Tui, run: impl FnOnce() -> T) -> io::Result<T> {
    leave()?;
    let result = run();
    enter()?;
    redraw_whole(tui)?;
    Ok(result)
}

/// Clears the screen and makes the next frame draw every cell.
///
/// `Terminal::clear` asks the terminal where its cursor is and gives up after
/// two seconds; an answer lost behind the editor's exit ended the whole
/// session. A resize clears and forces a full redraw without asking, and
/// picks up a window resized while the editor had it.
fn redraw_whole<B: Backend>(tui: &mut Terminal<B>) -> Result<(), B::Error> {
    let size = tui.size()?;
    tui.resize(Rect::new(0, 0, size.width, size.height))
}

/// Restores the terminal when `main` returns early with an error.
pub struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = leave();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{
        backend::{ClearType, TestBackend, WindowSize},
        buffer::Cell,
        layout::{Position, Size},
    };
    use std::convert::Infallible;

    /// A terminal that never answers a cursor query, like one whose answer
    /// was lost while an editor had the screen.
    struct Silent(TestBackend);

    /// The test backend cannot fail; its error type has no values.
    // Every caller returns it as a `Backend` method, which must be a result.
    #[allow(clippy::unnecessary_wraps)]
    fn sure<T>(result: Result<T, Infallible>) -> io::Result<T> {
        Ok(result.unwrap_or_else(|never| match never {}))
    }

    impl Backend for Silent {
        type Error = io::Error;

        fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a Cell)>,
        {
            sure(self.0.draw(content))
        }
        fn hide_cursor(&mut self) -> io::Result<()> {
            sure(self.0.hide_cursor())
        }
        fn show_cursor(&mut self) -> io::Result<()> {
            sure(self.0.show_cursor())
        }
        fn get_cursor_position(&mut self) -> io::Result<Position> {
            Err(io::Error::other(
                "the terminal was asked where its cursor is",
            ))
        }
        fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
            sure(self.0.set_cursor_position(position))
        }
        fn clear(&mut self) -> io::Result<()> {
            sure(self.0.clear())
        }
        fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
            sure(self.0.clear_region(clear_type))
        }
        fn size(&self) -> io::Result<Size> {
            sure(self.0.size())
        }
        fn window_size(&mut self) -> io::Result<WindowSize> {
            sure(self.0.window_size())
        }
        fn flush(&mut self) -> io::Result<()> {
            sure(self.0.flush())
        }
    }

    #[test]
    fn taking_the_screen_back_never_waits_on_a_cursor_query() {
        let mut tui = Terminal::new(Silent(TestBackend::new(20, 4))).unwrap();
        tui.draw(|frame| frame.render_widget("before", frame.area()))
            .unwrap();
        redraw_whole(&mut tui).unwrap();
        tui.draw(|frame| frame.render_widget("after", frame.area()))
            .unwrap();
        let first = tui.backend().0.buffer().content[..5]
            .iter()
            .map(Cell::symbol)
            .collect::<String>();
        assert_eq!(first, "after");
    }
}
