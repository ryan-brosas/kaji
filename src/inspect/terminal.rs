//! The host owns the terminal and the grant. The panel sees only public fields.
mod panel;

use super::Result;
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind,
        KeyModifiers,
    },
    execute, queue,
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use kaji_runtime::session::InspectorGrant;
use std::io::{self, IsTerminal, Write};

struct Screen;

impl Screen {
    fn open() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let screen = Self;
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            Hide,
            EnableBracketedPaste
        )?;
        Ok(screen)
    }

    fn paint(&self, rows: &[String]) -> io::Result<()> {
        let mut out = io::stdout().lock();
        queue!(out, Clear(ClearType::All))?;
        for (index, row) in rows.iter().enumerate() {
            queue!(out, MoveTo(0, index as u16))?;
            out.write_all(row.as_bytes())?;
        }
        out.flush()
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            DisableBracketedPaste,
            Show,
            LeaveAlternateScreen
        );
        let _ = terminal::disable_raw_mode();
    }
}

// The caller prints the same plain summary on detach and on terminals without a panel.
pub(super) async fn show(grant: &InspectorGrant) -> Result<()> {
    if !io::stdout().is_terminal() || std::env::var_os("TERM").is_some_and(|s| s == "dumb") {
        return Ok(());
    }
    let Ok(screen) = Screen::open() else {
        return Ok(());
    };
    let mut selected = 0;
    let mut detail = None;
    let mut offset = 0;
    loop {
        let report = grant.report()?;
        let Ok((width, height)) = terminal::size() else {
            break;
        };
        let small = width < 48 || height < 14;
        let (rows, max_offset) = if small {
            let message = "Resize to 48x14 or press Esc to exit";
            (
                vec![message[..message.len().min(width.saturating_sub(1) as usize)].into()],
                offset,
            )
        } else {
            panel::rows(
                report,
                selected,
                detail.as_ref(),
                offset,
                width.min(160),
                height.min(140),
            )
        };
        offset = offset.min(max_offset);
        if screen.paint(&rows).is_err() {
            break;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c') {
            break;
        }
        if !key.modifiers.is_empty() {
            continue;
        }
        match key.code {
            KeyCode::F(2) => break,
            KeyCode::Esc if small || detail.is_none() => break,
            KeyCode::Esc => detail = None,
            _ if small => continue,
            KeyCode::Up if detail.is_some() => offset = offset.saturating_sub(1),
            KeyCode::Down if detail.is_some() => offset = (offset + 1).min(max_offset),
            KeyCode::Up => selected = selected.saturating_sub(1),
            KeyCode::Down if selected + 1 < report.total => selected += 1,
            KeyCode::Enter if detail.is_none() && report.total > 0 => {
                detail = Some(
                    grant
                        .expand(&report.trace, report.repeated[selected])
                        .await?,
                );
                offset = 0;
            }
            _ => {}
        }
    }
    Ok(())
}
