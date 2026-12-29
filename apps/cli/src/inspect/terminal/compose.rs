//! In-memory terminal drafts. Only submitted text enters the session.
pub(super) mod guide;
use super::{
    Event, IsTerminal, KeyCode, KeyEventKind, KeyModifiers, Result, Screen, event, io, terminal,
};
use crate::render::unsafe_terminal_char;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const LIMIT: usize = 2048;

#[derive(Clone, Default)]
struct Draft {
    text: String,
    // Always points at an extended grapheme boundary.
    cursor: usize,
}

impl Draft {
    fn align_cursor(&mut self) {
        // Edits can join text on either side into one grapheme.
        let cursor = self.cursor;
        self.cursor = self
            .text
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .chain(std::iter::once(self.text.len()))
            .find(|&index| index >= cursor)
            .unwrap_or(self.text.len());
    }

    fn insert(&mut self, text: &str) -> bool {
        if text.len() > LIMIT - self.text.len() || text.chars().any(unsafe_terminal_char) {
            return false;
        }
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
        self.align_cursor();
        true
    }

    fn edit(&mut self, key: KeyCode) {
        match key {
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.len(),
            KeyCode::Left | KeyCode::Backspace => {
                if let Some((previous, _)) = self
                    .text
                    .grapheme_indices(true)
                    .take_while(|(index, _)| *index < self.cursor)
                    .last()
                {
                    if key == KeyCode::Backspace {
                        self.text.replace_range(previous..self.cursor, "");
                        self.cursor = previous;
                        self.align_cursor();
                    } else {
                        self.cursor = previous;
                    }
                }
            }
            KeyCode::Right | KeyCode::Delete => {
                let next = self
                    .text
                    .grapheme_indices(true)
                    .map(|(index, _)| index)
                    .find(|&index| index > self.cursor)
                    .unwrap_or(self.text.len());
                if next > self.cursor {
                    if key == KeyCode::Delete {
                        self.text.replace_range(self.cursor..next, "");
                        self.align_cursor();
                    } else {
                        self.cursor = next;
                    }
                }
            }
            _ => {}
        }
    }

    fn line(&self, width: usize) -> String {
        let mut room = width.saturating_sub(1);
        let (left, right) = self.text.split_at(self.cursor);
        let mut line = String::new();
        let before = left
            .graphemes(true)
            .rev()
            .take_while(|grapheme| {
                let cells = UnicodeWidthStr::width(*grapheme);
                if cells > room {
                    return false;
                }
                room -= cells;
                true
            })
            .map(str::len)
            .sum::<usize>();
        line.push_str(&left[left.len() - before..]);
        line.push('|');
        for grapheme in right.graphemes(true) {
            let cells = UnicodeWidthStr::width(grapheme);
            if cells > room {
                break;
            }
            room -= cells;
            line.push_str(grapheme);
        }
        line
    }
}

#[derive(Default)]
struct Editor {
    draft: Draft,
    undo: Option<Draft>,
}

enum Input {
    Enter,
    FollowUp,
    Escape,
    Stop,
    Withdraw,
    WithdrawFollowUp,
    Updated(&'static str),
}

impl Editor {
    // A pending Enter must not steer the promoted turn with the old text.
    // Keep that text in the existing one-step undo slot until the next edit.
    fn switch_turn(&mut self) {
        if !self.draft.text.is_empty() {
            self.undo = Some(std::mem::take(&mut self.draft));
        }
    }

    fn input(&mut self, event: Event, small: bool) -> Input {
        let previous = self.draft.clone();
        match event {
            Event::Paste(text) if !small => {
                if text.is_empty() || !self.draft.insert(&text) {
                    return Input::Updated("Paste rejected");
                }
            }
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                let plain = key.modifiers.is_empty();
                let control = key.modifiers == KeyModifiers::CONTROL;
                match key.code {
                    KeyCode::Esc if plain => return Input::Escape,
                    KeyCode::Char('c') if control => return Input::Stop,
                    _ if small => {}
                    KeyCode::Char('u') if control => return Input::Withdraw,
                    KeyCode::Char('x') if control => return Input::WithdrawFollowUp,
                    KeyCode::Enter if key.modifiers == KeyModifiers::ALT => return Input::FollowUp,
                    KeyCode::Char('z') if control => {
                        if let Some(draft) = self.undo.take() {
                            self.draft = draft;
                        }
                        return Input::Updated("");
                    }
                    KeyCode::Char(c)
                        if key.modifiers.difference(KeyModifiers::SHIFT).is_empty() =>
                    {
                        if !self.draft.insert(c.encode_utf8(&mut [0; 4])) {
                            return Input::Updated("Character rejected");
                        }
                    }
                    KeyCode::Enter if plain => return Input::Enter,
                    code if plain => self.draft.edit(code),
                    _ => {}
                }
            }
            _ => {}
        }
        if self.draft.text != previous.text {
            self.undo = Some(previous);
        }
        Input::Updated("")
    }
}

async fn read() -> Result<Event> {
    // Yield even under continuous input so the owner can service interrupts.
    tokio::task::yield_now().await;
    while !event::poll(std::time::Duration::ZERO)? {
        tokio::time::sleep(std::time::Duration::from_millis(16)).await;
    }
    Ok(event::read()?)
}

pub(in crate::inspect) fn interactive() -> bool {
    io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && !std::env::var_os("TERM").is_some_and(|s| s == "dumb")
}

pub(in crate::inspect) async fn compose(profile: &str, guest: bool) -> Result<Option<String>> {
    if !interactive() {
        return Err("compose needs an interactive terminal".into());
    }
    let mode = if guest { "guest" } else { "direct" };
    let mut screen = Screen::open()?;
    let mut editor = Editor::default();
    let mut discard = false;
    let mut notice = "";
    loop {
        let (cols, rows) = terminal::size()?;
        let small = cols < 48 || rows < 14;
        let width = usize::from(cols.saturating_sub(1));
        if small {
            let hint = if discard {
                "Discard draft? Esc again"
            } else {
                "Resize to 48x14 or press Esc to cancel"
            };
            screen.paint(&[hint.chars().take(width).collect()])?;
        } else {
            screen.paint(&[
                format!("Compose  {profile}  {mode}"),
                if profile == "scripted" {
                    "Use a recorded question."
                } else {
                    "Sending may incur a provider charge."
                }
                .into(),
                String::new(),
                editor.draft.line(width),
                format!("{}/{LIMIT} bytes", editor.draft.text.len()),
                String::new(),
                "Enter send   Esc cancel   Ctrl-Z undo".into(),
                if discard {
                    "Discard draft? Esc or Ctrl-C again"
                } else {
                    notice
                }
                .into(),
            ])?;
        }
        let event = read().await?;
        if matches!(event, Event::Resize(..)) {
            continue;
        }
        match editor.input(event, small) {
            Input::Escape | Input::Stop => {
                if editor.draft.text.is_empty() || discard {
                    return Ok(None);
                }
                discard = true;
                continue;
            }
            Input::Enter => {
                let text = &editor.draft.text;
                notice = if text.trim().is_empty() {
                    "Enter a question"
                } else if profile == "scripted"
                    && super::super::scripted::recording(text, guest).is_none()
                {
                    "No recording for this question"
                } else {
                    return Ok(Some(editor.draft.text));
                }
            }
            Input::Updated(message) => notice = message,
            Input::Withdraw | Input::WithdrawFollowUp | Input::FollowUp => {}
        }
        discard = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_turns_requires_explicit_undo_to_reuse_unsent_guidance() {
        let mut editor = Editor::default();
        let undo = || {
            Event::Key(event::KeyEvent::new(
                KeyCode::Char('z'),
                KeyModifiers::CONTROL,
            ))
        };
        editor.input(Event::Paste("old 界".into()), false);
        editor.draft.edit(KeyCode::Left);
        editor.switch_turn();
        assert!(editor.draft.text.is_empty());
        editor.switch_turn();
        assert!(editor.draft.text.is_empty());
        editor.input(undo(), false);
        assert_eq!(editor.draft.line(12), "old |界");

        editor.switch_turn();
        editor.input(Event::Paste("new".into()), false);
        editor.input(undo(), false);
        assert!(editor.draft.text.is_empty());
        editor.input(undo(), false);
        assert!(editor.draft.text.is_empty());
    }

    #[test]
    fn paste_is_atomic_at_the_utf8_limit_and_never_splits_a_character() {
        let mut draft = Draft::default();
        assert!(draft.insert("a界b"));
        draft.edit(KeyCode::Left);
        assert_eq!(draft.line(5), "a界|b");
        assert_eq!(draft.line(3), "界|");
        draft.edit(KeyCode::Backspace);
        assert_eq!(draft.line(5), "a|b");
        for bad in ["\x1b[2J", "a\nb", "\u{202e}override", "\u{009b}"] {
            assert!(!draft.insert(bad));
            assert_eq!(draft.line(5), "a|b");
        }
        assert!(draft.insert(&"x".repeat(LIMIT - 4)));
        assert!(!draft.insert("界"));
        assert!(draft.insert("é"));
        assert_eq!(draft.text.len(), LIMIT);
        assert!(!draft.insert("x"));
        draft.edit(KeyCode::Delete);
        assert_eq!(draft.text.len(), LIMIT - 1);
        assert_eq!(draft.line(4), "xxé|");
    }

    #[test]
    fn navigation_and_deletion_keep_combining_and_wide_graphemes_whole() {
        let mut draft = Draft::default();
        assert!(draft.insert("ae\u{301}界b"));
        draft.edit(KeyCode::Left);
        assert_eq!(draft.line(8), "ae\u{301}界|b");
        draft.edit(KeyCode::Left);
        assert_eq!(draft.line(8), "ae\u{301}|界b");
        draft.edit(KeyCode::Left);
        assert_eq!(draft.line(8), "a|e\u{301}界b");
        draft.edit(KeyCode::Delete);
        assert_eq!(draft.line(8), "a|界b");
        draft.edit(KeyCode::Right);
        draft.edit(KeyCode::Backspace);
        assert_eq!(draft.line(8), "a|b");
    }

    #[test]
    fn insertion_moves_the_cursor_past_newly_joined_graphemes() {
        let mut accent = Draft::default();
        assert!(accent.insert("\u{301}b"));
        accent.edit(KeyCode::Home);
        assert!(accent.insert("e"));
        assert_eq!(accent.line(8), "e\u{301}|b");

        let mut emoji = Draft::default();
        assert!(emoji.insert("👩💻"));
        emoji.edit(KeyCode::Left);
        assert_eq!(emoji.line(8), "👩|💻");
        assert!(emoji.insert("\u{200d}"));
        assert_eq!(emoji.line(8), "👩‍💻|");
        emoji.edit(KeyCode::Left);
        assert_eq!(emoji.line(8), "|👩‍💻");
        emoji.edit(KeyCode::Delete);
        assert_eq!(emoji.line(8), "|");
    }

    #[test]
    fn deletion_moves_the_cursor_past_newly_joined_graphemes() {
        let mut backwards = Draft::default();
        assert!(backwards.insert("🇦x🇧"));
        backwards.edit(KeyCode::Left);
        backwards.edit(KeyCode::Backspace);
        assert_eq!(backwards.line(8), "🇦🇧|");
        backwards.edit(KeyCode::Backspace);
        assert_eq!(backwards.line(8), "|");

        let mut forwards = Draft::default();
        assert!(forwards.insert("🇦x🇧"));
        forwards.edit(KeyCode::Home);
        forwards.edit(KeyCode::Right);
        forwards.edit(KeyCode::Delete);
        assert_eq!(forwards.line(8), "🇦🇧|");
        forwards.edit(KeyCode::Left);
        forwards.edit(KeyCode::Delete);
        assert_eq!(forwards.line(8), "|");
    }

    #[test]
    fn viewport_clips_whole_graphemes_by_terminal_cells() {
        let mut draft = Draft::default();
        assert!(draft.insert("ae\u{301}界👩‍💻z"));
        assert_eq!(draft.line(1), "|");
        assert_eq!(draft.line(4), "👩‍💻z|");
        assert_eq!(draft.line(6), "界👩‍💻z|");
        assert_eq!(draft.line(7), "e\u{301}界👩‍💻z|");
        draft.edit(KeyCode::Home);
        assert_eq!(draft.line(4), "|ae\u{301}");
        assert_eq!(draft.line(5), "|ae\u{301}界");
        draft.edit(KeyCode::Right);
        draft.edit(KeyCode::Right);
        assert_eq!(draft.line(4), "ae\u{301}|");
    }
}
