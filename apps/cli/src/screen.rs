//! Restore the controlling terminal on every exit from an interactive panel.
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{DisableBracketedPaste, EnableBracketedPaste},
    execute, queue,
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use std::io::{self, Write};

pub(crate) struct Screen<W: Write = io::Stdout>(W);

impl Screen {
    pub(crate) fn open() -> io::Result<Self> {
        Self::with_output(io::stdout())
    }
}

impl<W: Write> Screen<W> {
    pub(crate) fn with_output(output: W) -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let mut screen = Self(output);
        // Register the resize listener before the first frame. Otherwise a
        // resize between painting and the first read can go unnoticed.
        crossterm::event::poll(std::time::Duration::ZERO)?;
        execute!(screen.0, EnterAlternateScreen, Hide, EnableBracketedPaste)?;
        Ok(screen)
    }

    pub(crate) fn paint(&mut self, rows: &[String]) -> io::Result<()> {
        let out = &mut self.0;
        queue!(out, Clear(ClearType::All))?;
        for (index, row) in rows.iter().enumerate() {
            queue!(out, MoveTo(0, index as u16))?;
            out.write_all(row.as_bytes())?;
        }
        out.flush()
    }
}

impl<W: Write> Drop for Screen<W> {
    fn drop(&mut self) {
        let _ = execute!(self.0, DisableBracketedPaste, Show, LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
    }
}
