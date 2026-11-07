use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter};

use crossterm::cursor::Show;
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use crossterm::terminal::{
    self, BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen,
    LeaveAlternateScreen,
};
use crossterm::{execute, queue};
use ratatui::backend::CrosstermBackend;

use crate::picker::PickError;
use crate::render::draw;
use crate::state::State;

const TTY: &str = "/dev/tty";

/// The controlling terminal in raw mode on the alternate screen. Stdout is left alone so the
/// shell can capture the picked value; the terminal is restored however the picker ends.
pub(crate) struct Terminal {
    screen: ratatui::Terminal<CrosstermBackend<BufWriter<File>>>,
    active: bool,
}

impl Terminal {
    pub fn open() -> Result<Self, PickError> {
        let tty = OpenOptions::new()
            .read(true)
            .write(true)
            .open(TTY)
            .map_err(PickError::NoTty)?;
        let screen = ratatui::Terminal::new(CrosstermBackend::new(BufWriter::new(tty)))?;
        terminal::enable_raw_mode()?;
        let mut opened = Self {
            screen,
            active: true,
        };
        execute!(
            opened.screen.backend_mut(),
            EnterAlternateScreen,
            EnableBracketedPaste
        )?;
        Ok(opened)
    }

    pub fn size(&self) -> io::Result<(u16, u16)> {
        let size = self.screen.size()?;
        Ok((size.width, size.height))
    }

    pub fn draw(&mut self, state: &State) -> io::Result<()> {
        queue!(self.screen.backend_mut(), BeginSynchronizedUpdate)?;
        self.screen.draw(|frame| draw(frame, state))?;
        execute!(self.screen.backend_mut(), EndSynchronizedUpdate)
    }

    pub fn restore(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        let screen = execute!(
            self.screen.backend_mut(),
            DisableBracketedPaste,
            LeaveAlternateScreen,
            Show
        );
        let mode = terminal::disable_raw_mode();
        screen.and(mode)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if let Err(err) = self.restore() {
            eprintln!("perilune: could not restore the terminal: {err}");
        }
    }
}
