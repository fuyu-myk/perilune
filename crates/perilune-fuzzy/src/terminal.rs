use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use crossterm::style::{ContentStyle, PrintStyledContent, Stylize};
use crossterm::terminal::{
    self, BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen,
    LeaveAlternateScreen,
};
use crossterm::{execute, queue};

use crate::picker::PickError;
use crate::render::{Frame, Style};

const TTY: &str = "/dev/tty";

/// The controlling terminal in raw mode on the alternate screen. Stdout is left alone so the
/// shell can capture the picked value; the terminal is restored however the picker ends.
pub(crate) struct Terminal {
    tty: BufWriter<File>,
    active: bool,
}

impl Terminal {
    pub fn open() -> Result<Self, PickError> {
        let tty = OpenOptions::new()
            .read(true)
            .write(true)
            .open(TTY)
            .map_err(PickError::NoTty)?;
        terminal::enable_raw_mode()?;
        let mut opened = Self {
            tty: BufWriter::new(tty),
            active: true,
        };
        execute!(opened.tty, EnterAlternateScreen, EnableBracketedPaste)?;
        Ok(opened)
    }

    pub fn size() -> io::Result<(usize, usize)> {
        let (columns, rows) = terminal::size()?;
        Ok((usize::from(columns), usize::from(rows)))
    }

    pub fn draw(&mut self, frame: &Frame) -> io::Result<()> {
        queue!(self.tty, BeginSynchronizedUpdate, Hide)?;
        for (row, line) in (0u16..).zip(&frame.lines) {
            queue!(self.tty, MoveTo(0, row))?;
            for span in &line.spans {
                let styled = content_style(span.style).apply(span.text.as_str());
                queue!(self.tty, PrintStyledContent(styled))?;
            }
        }
        let (column, row) = frame.cursor;
        let column = u16::try_from(column).unwrap_or(u16::MAX);
        let row = u16::try_from(row).unwrap_or(u16::MAX);
        queue!(self.tty, MoveTo(column, row), Show, EndSynchronizedUpdate)?;
        self.tty.flush()
    }

    pub fn restore(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        let screen = execute!(self.tty, DisableBracketedPaste, LeaveAlternateScreen, Show);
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

fn content_style(style: Style) -> ContentStyle {
    let plain = ContentStyle::new();
    match style {
        Style::Plain => plain,
        Style::Prompt => plain.blue().bold(),
        Style::Counter | Style::Header | Style::Border => plain.dark_grey(),
        Style::Marker => plain.magenta().bold().on_dark_grey(),
        Style::Selected => plain.bold().on_dark_grey(),
        Style::Match => plain.green().bold(),
        Style::SelectedMatch => plain.green().bold().on_dark_grey(),
    }
}
