use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode as K, KeyEventKind,
        KeyModifiers as M,
    },
    execute, queue,
    style::{Attribute, Print, SetAttribute},
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use std::io::{self, Write};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const WHO: [&str; 3] = ["Lead / laptop", "Builder / VPS", "Reviewer / box"];
#[derive(Default, PartialEq, Debug)]
enum View {
    #[default]
    Chat,
    Actors,
    Team,
    Run,
    Review,
    Confirm,
}
#[derive(Default)]
struct App {
    view: View,
    target: usize,
    peek: usize,
    drafts: [String; 3],
    sent: [String; 3],
    assigned: bool,
    reviewed: bool,
    decision: Option<&'static str>,
    offline: bool,
    note: String,
}
impl App {
    fn paste(&mut self, s: &str) {
        if self.view == View::Chat {
            let d = &mut self.drafts[self.target];
            let mut next = d.clone();
            next.extend(s.chars().filter(|c| !c.is_control()).take(513));
            if next.width() <= 42 && next.len() <= 512 {
                *d = next
            } else {
                self.note = "Demo limit reached. Input ignored.".into()
            }
        }
    }
    fn key(&mut self, k: K) {
        use View::*;
        self.note.clear();
        match k {
            K::Esc => {
                self.view = match self.view {
                    Confirm => Review,
                    Review => Run,
                    _ => Chat,
                }
            }
            K::F(2) => {
                self.peek = self.target;
                self.view = Actors
            }
            K::F(3) => self.view = Team,
            K::F(4) => self.view = Run,
            K::F(5) => {
                if self.reviewed && self.decision.is_none() {
                    self.decision = Some("phone");
                    self.note = "Phone approved P1. Previous request closed.".into()
                } else {
                    self.note = "No open approval".into()
                }
            }
            K::F(6) => {
                self.offline = !self.offline;
                if self.view == Confirm {
                    self.view = Review
                }
            }
            K::Up if self.view == Actors => self.peek = (self.peek + 2) % 3,
            K::Down if self.view == Actors => self.peek = (self.peek + 1) % 3,
            K::Enter if self.view == Actors => {
                self.target = self.peek;
                self.view = Chat
            }
            K::Enter if self.view == Run => self.view = Review,
            K::Enter if self.offline => {
                self.note = "Offline. Draft retained. F6 reconnects.".into()
            }
            K::Enter if self.view == Team && !self.assigned => self.assigned = true,
            K::Enter if self.view == Team && !self.reviewed => self.reviewed = true,
            K::Enter if self.view == Review && self.reviewed && self.decision.is_none() => {
                self.view = Confirm
            }
            K::Enter if self.view == Confirm && self.decision.is_some() => {
                self.view = Run;
                self.note = "Stale decision refused. Already resolved.".into()
            }
            K::Enter if self.view == Confirm => {
                self.decision = Some("terminal");
                self.view = Run
            }
            K::Enter if self.view == Chat && !self.drafts[self.target].trim().is_empty() => {
                self.sent[self.target] = std::mem::take(&mut self.drafts[self.target]);
                self.note = "Simulated inbox delivery".into()
            }
            K::Backspace if self.view == Chat => {
                let d = &mut self.drafts[self.target];
                if let Some((i, _)) = d.grapheme_indices(true).next_back() {
                    d.truncate(i)
                }
            }
            K::Char(c) => self.paste(&c.to_string()),
            _ => {}
        }
    }
    fn lines(&self) -> Vec<String> {
        use View::*;
        let mut v = vec![
            format!(
                "KAJI   /   offline demo   /   {}   /   {:?}",
                if self.offline {
                    "disconnected"
                } else {
                    "connected"
                },
                self.view
            ),
            format!("To {}    |    reconnect bug #17", WHO[self.target]),
            String::new(),
        ];
        let status = match self.decision {
            Some(who) => format!("Approved by {who}. Apply pending."),
            None if self.reviewed => "Awaiting operator approval for P1".into(),
            None if self.assigned => "Blocked on Reviewer for P1".into(),
            None => "Blocked on unassigned review for P1".into(),
        };
        match self.view {
            Chat => v.extend([
                status,
                format!("Last sent   {}", self.sent[self.target]),
                format!("> {}_", self.drafts[self.target]),
                "Enter send   F3 start team exercise".into(),
            ]),
            Actors => {
                for (i, w) in WHO.iter().enumerate() {
                    v.push(format!(
                        "{} {w}  {}",
                        if i == self.peek { ">" } else { " " },
                        ["Coordinating", "Patch ready", "Independent check"][i]
                    ))
                }
                v.push("Up/down peek   Enter switch   Esc back".into())
            }
            Team => v.extend([
                "Team   /   Fix reconnect".into(),
                "Builder     patch P1 ready on VPS".into(),
                status,
                if !self.assigned {
                    "Enter assign review to Reviewer"
                } else if !self.reviewed {
                    "Enter simulate passing review"
                } else {
                    "F4 inspect workflow"
                }
                .into(),
            ]),
            Run => v.extend([
                "Build P1 -> tests + review -> approval".into(),
                "Tests passed on disposable box".into(),
                status,
                "Enter inspect P1".into(),
            ]),
            Review | Confirm => v.extend([
                "P1 on base B   /   src/events.rs".into(),
                "+ ignore previously delivered event IDs".into(),
                "Tests passed   /   local apply separate".into(),
                status,
                if self.decision.is_some() {
                    "Closed   Esc back"
                } else if !self.reviewed {
                    "F3 resolve blocker"
                } else if self.view == Review {
                    "Enter review approval"
                } else {
                    "Enter approve P1 once   F5 phone wins"
                }
                .into(),
            ]),
        }
        v.extend([
            String::new(),
            self.note.clone(),
            "F2 actors   F3 team   F4 workflow   Esc back".into(),
            "F5 phone   F6 connection   Ctrl-C quit".into(),
        ]);
        v
    }
}
fn fit(s: &str, w: usize) -> String {
    if s.width() <= w {
        return s.into();
    }
    let mut out = String::new();
    for g in s.graphemes(true) {
        if out.width() + g.width() >= w {
            break;
        }
        out.push_str(g)
    }
    out.push('…');
    out
}
struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            SetAttribute(Attribute::Reset),
            DisableBracketedPaste,
            Show,
            LeaveAlternateScreen
        );
        let _ = terminal::disable_raw_mode();
    }
}
fn main() -> io::Result<()> {
    let mut out = io::stdout();
    terminal::enable_raw_mode()?;
    let _guard = Restore;
    execute!(out, EnterAlternateScreen, Hide, EnableBracketedPaste)?;
    let mut app = App::default();
    loop {
        let (w, h) = terminal::size()?;
        queue!(out, Clear(ClearType::All))?;
        let lines = if w < 48 || h < 14 {
            vec!["Need 48x14   Ctrl-C quit".into()]
        } else {
            app.lines()
        };
        for (i, line) in lines.iter().enumerate() {
            queue!(
                out,
                MoveTo(0, i as u16),
                SetAttribute(if i == 0 || i == 1 {
                    Attribute::Bold
                } else {
                    Attribute::Reset
                }),
                Print(fit(line, w.saturating_sub(1) as usize))
            )?;
        }
        out.flush()?;
        match event::read()? {
            Event::Key(e) if e.kind == KeyEventKind::Press => {
                if e.code == K::Char('c') && e.modifiers.contains(M::CONTROL) {
                    return Ok(());
                }
                if w >= 48 && h >= 14 && (e.modifiers - M::SHIFT).is_empty() {
                    app.key(e.code)
                }
            }
            Event::Paste(s) if w >= 48 && h >= 14 => app.paste(&s),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn peek_switch_return() {
        let mut a = App::default();
        a.paste("lead");
        a.key(K::F(2));
        a.key(K::Down);
        assert_eq!(a.target, 0);
        a.key(K::Enter);
        a.paste("builder");
        a.key(K::F(2));
        a.key(K::Up);
        a.key(K::Enter);
        assert_eq!(a.drafts, ["lead", "builder", ""]);
    }
    #[test]
    fn disconnected() {
        let mut a = App::default();
        a.key(K::F(6));
        a.paste("hello");
        a.key(K::Enter);
        a.key(K::F(3));
        a.key(K::Enter);
        a.key(K::F(6));
        assert!(!a.assigned);
        assert_eq!(a.drafts[0], "hello");
        assert!(a.sent[0].is_empty());
    }
    #[test]
    fn decision_race() {
        for phone in [false, true] {
            let mut a = App::default();
            for k in [K::F(4), K::Enter, K::Enter] {
                a.key(k)
            }
            assert_eq!(a.view, View::Review);
            for k in [K::F(3), K::Enter, K::Enter, K::F(4), K::Enter, K::Enter] {
                a.key(k)
            }
            assert_eq!(a.view, View::Confirm);
            if phone {
                a.key(K::F(5))
            }
            a.key(K::Enter);
            assert_eq!(a.decision, Some(if phone { "phone" } else { "terminal" }));
            assert_eq!(a.view, View::Run);
        }
    }
    #[test]
    fn paste_and_width() {
        let mut a = App::default();
        a.paste("\x1b\r\n界e\u{301}");
        a.key(K::Backspace);
        assert_eq!(a.drafts[0], "界");
        assert_eq!(fit("a界b", 3), "a…");
    }
}
