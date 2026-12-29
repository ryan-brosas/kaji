//! Keyboard navigation for the local operator. Only validated identifiers,
//! task state and counts cross into the terminal.
use crate::screen::Screen;
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    terminal,
};
use kaji_runtime::fix::team::{self, Board, Status};
use std::{
    io::{self, IsTerminal},
    path::Path,
};

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Tasks,
    Actors,
    Detail,
}

pub(super) fn show(dir: &Path, id: &str) -> io::Result<()> {
    if !io::stdin().is_terminal()
        || !io::stdout().is_terminal()
        || std::env::var_os("TERM").is_some_and(|value| value == "dumb")
    {
        return Err(io::Error::other(
            "team view needs a terminal. Use team show for JSON",
        ));
    }
    let mut board = snapshot(dir, id, 0)?;
    let mut screen = Screen::open()?;
    let mut page = Page::Tasks;
    let mut selected = 0;
    let mut offset = 0;
    loop {
        let (width, height) = terminal::size()?;
        let small = width < 48 || height < 14;
        let columns = usize::from(width.saturating_sub(1).min(159));
        let (rows, limit) = if small {
            (
                vec![format!(
                    "{:.columns$}",
                    "Resize to 48x14 or press Esc to exit"
                )],
                0,
            )
        } else {
            rows(
                &board,
                page,
                selected,
                offset,
                columns,
                usize::from(height.min(140)),
            )
        };
        offset = offset.min(limit);
        screen.paint(&rows)?;

        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c') {
            return Ok(());
        }
        if !key.modifiers.is_empty() {
            continue;
        }
        let next = match key.code {
            KeyCode::Esc if small || page == Page::Tasks => return Ok(()),
            _ if small => continue,
            KeyCode::Esc | KeyCode::F(3) => Page::Tasks,
            KeyCode::F(2) => Page::Actors,
            KeyCode::Enter if page == Page::Tasks => Page::Detail,
            KeyCode::Up | KeyCode::Down => {
                let (cursor, max) = if page == Page::Tasks {
                    (&mut selected, board.tasks.len() - 1)
                } else {
                    (&mut offset, limit)
                };
                *cursor = if key.code == KeyCode::Up {
                    (*cursor).saturating_sub(1)
                } else {
                    (*cursor + 1).min(max)
                };
                continue;
            }
            KeyCode::Char('r') => {
                // The graph fixes the task IDs at creation. Assignment and
                // ownership can change without changing their sorted order.
                board = snapshot(dir, id, board.revision)?;
                continue;
            }
            _ => continue,
        };
        page = next;
        offset = 0;
    }
}

fn snapshot(dir: &Path, id: &str, revision: u64) -> io::Result<Board> {
    let board = team::show(dir)?;
    if board.board != id || board.revision < revision {
        return Err(io::Error::other("team board changed or moved backwards"));
    }
    Ok(board)
}

// Board and member names are bounded ASCII. Never render plan text, paths,
// message bodies or artifact identifiers from the journal.
fn rows(
    board: &Board,
    page: Page,
    selected: usize,
    offset: usize,
    width: usize,
    height: usize,
) -> (Vec<String>, usize) {
    let mut lines = vec![format!("Team   rev {}   |   {}", board.revision, board.id)];
    let mut body = Vec::new();
    let hint = match page {
        Page::Tasks => {
            lines.push(format!(
                "Tasks   {}/{}   |   {} attempts left",
                selected + 1,
                board.tasks.len(),
                board.remaining
            ));
            for (i, (id, work)) in board.tasks.iter().enumerate() {
                let marker = if i == selected { '>' } else { ' ' };
                let label = if let Some(owner) = &work.owner {
                    format!("  @{owner}")
                } else if let Some(offer) = &work.assignment {
                    format!("  to {}", offer.peer)
                } else {
                    String::new()
                };
                body.push(format!("{marker} {id}  {:?}{label}", work.status));
            }
            "Up/Down select   Enter open   Esc quit"
        }
        Page::Actors => {
            lines.push(format!("Actors   {} peers", board.peers.len()));
            body.push(format!("Lead   {}", board.lead));
            for peer in &board.peers {
                let owned = board
                    .tasks
                    .values()
                    .filter(|t| t.owner.as_ref() == Some(peer))
                    .count();
                body.push(format!("Peer   {peer}   |   {owned} owned"));
            }
            "Up/Down scroll   Esc back   Ctrl-C quit"
        }
        Page::Detail => {
            let (id, task) = board
                .tasks
                .iter()
                .nth(selected)
                .expect("nonempty fixed task graph");
            lines.push(format!("Task {id}"));
            body.push(format!("Status: {:?}", task.status));
            body.push(format!("Owner: {}", task.owner.as_deref().unwrap_or("-")));
            body.push(format!(
                "Offer: {}",
                task.assignment.as_ref().map_or("-", |a| a.peer.as_str())
            ));
            body.push(format!(
                "Reviewer: {}",
                task.reviewer.as_deref().unwrap_or("-")
            ));
            body.push(format!("Epoch: {}", task.epoch));
            for dep in &task.requires {
                let state = if board.tasks[dep].status == Status::Completed {
                    "Done"
                } else {
                    "Waiting"
                };
                body.push(format!("{state}: {dep}"));
            }
            "Up/Down scroll   Esc back   Ctrl-C quit"
        }
    };
    let count = height - 5;
    let limit = body.len().saturating_sub(count);
    let first = if page == Page::Tasks {
        (selected + 1).saturating_sub(count)
    } else {
        offset.min(limit)
    };
    lines.push("-".repeat(width));
    lines.extend(body.into_iter().skip(first).take(count));
    lines.resize(height - 2, String::new());
    lines.push(hint.into());
    lines.push("F2 actors   F3 tasks   r refresh".into());
    for line in &mut lines {
        if line.len() > width {
            line.truncate(width - 3);
            line.push_str("...");
        }
    }
    (lines, limit)
}
