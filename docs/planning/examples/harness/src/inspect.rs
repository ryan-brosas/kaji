//! One read-only question, with a scripted stream over a private copy of tests/cli.rs.
//! Reopen SQLite on every tick. No arbitrary paths, external inference or guest rustc.
use super::journal;
use kaji_provider_experiment::{Attempt, Event::*};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

type Result<T> = std::result::Result<T, &'static str>;
const QUESTION: &str = "Does rejects_extra_arguments check stderr or only the exit code?";
const QUERY: &str = "fn rejects_extra_arguments";
const GUEST: &str = r#"{
    let line = kaji.grep("fn rejects_extra_arguments").await?;
    let page = kaji.read(line, 3).await?;
    Ok(page)
}"#;
const SENTINEL: &str = "PRIVATE_UNRELATED_LINE";

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
enum Mode {
    Direct,
    Guest,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Grep { query: String },
    Read { line: u32, limit: u32 },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Direct(Action),
    FabricExec { source: String },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
enum Output {
    Hit(u32),
    Page { line: u32, text: String },
}

// Only this small checked plan crosses the admission seam. The guest's first
// result supplies a line to the second action without a model round trip.
#[derive(Debug, Serialize, Deserialize)]
struct Call {
    wire: String,
    request: Request,
    first: Action,
    read_after_hit: Option<u32>,
}

fn admit(mode: Mode, wire: String, raw: &str) -> Result<Call> {
    let request = serde_json::from_str(raw).map_err(|_| "schema")?;
    let (first, read_after_hit) = match (mode, &request) {
        (Mode::Direct, Request::Direct(action)) => (action.clone(), None),
        (Mode::Guest, Request::FabricExec { source }) => {
            let plan = kaji_native_guest::compile_interactive(source)?;
            (Action::Grep { query: plan.query }, Some(plan.limit))
        }
        _ => return Err("outside catalog"),
    };
    match &first {
        Action::Grep { query } if (1..=128).contains(&query.len()) => (),
        Action::Read { line, limit } if *line > 0 && (1..=8).contains(limit) => (),
        _ => return Err("invalid arguments"),
    }
    Ok(Call {
        wire,
        request,
        first,
        read_after_hit,
    })
}

#[derive(Debug, Serialize, Deserialize)]
enum Fact {
    Question(Mode, String),
    Reserved(u64),
    Requested(Call),
    Receipt(Action, Output),
    Rejected(String),
    Answer(String),
}

#[derive(Serialize, Deserialize)]
struct Prompt {
    mode: Mode,
    question: String,
    exchanges: Vec<(String, Request, Output)>,
}

enum Next {
    Prepare(Prompt),
    Wait,
    Rejected,
    Dispatch(Action),
    Done(String),
}

// Replay consumes each receipt against its exact pending operation. Only the
// final output of an outer call joins the model-visible exchange.
fn decide(log: &[Fact]) -> Result<Next> {
    let [Fact::Question(mode, question), events @ ..] = log else {
        return Err("missing question");
    };
    let mut rest = events;
    let mut prompt = Prompt {
        mode: *mode,
        question: question.clone(),
        exchanges: vec![],
    };
    while !rest.is_empty() {
        let [Fact::Reserved(id), tail @ ..] = rest else {
            return Err("missing reservation");
        };
        if *id != prompt.exchanges.len() as u64 + 1 || *id > 3 {
            return Err("attempt order");
        }
        let (call, tail) = match tail {
            [] => return Ok(Next::Wait),
            [Fact::Rejected(_)] => return Ok(Next::Rejected),
            [Fact::Answer(text)] => return Ok(Next::Done(text.clone())),
            [Fact::Requested(call), tail @ ..] => (call, tail),
            _ => return Err("invalid terminal"),
        };
        rest = tail;
        let mut op = call.first.clone();
        let output = loop {
            let (value, tail) = match rest {
                [] => return Ok(Next::Dispatch(op)),
                [Fact::Receipt(actual, value), tail @ ..] if *actual == op => (value, tail),
                _ => return Err("wrong receipt"),
            };
            rest = tail;
            match (&op, value, call.read_after_hit) {
                (Action::Grep { .. }, Output::Hit(line), Some(limit)) => {
                    op = Action::Read { line: *line, limit };
                }
                (Action::Grep { .. }, Output::Hit(_), None) => break value,
                (Action::Read { line, .. }, Output::Page { line: start, .. }, _)
                    if line == start =>
                {
                    break value;
                }
                _ => return Err("wrong result"),
            }
        };
        prompt
            .exchanges
            .push((call.wire.clone(), call.request.clone(), output.clone()));
    }
    Ok(Next::Prepare(prompt))
}

// The provider sees only serialized context. Fragment the call arguments and
// require the terminal frame even when all of the JSON has already arrived.
fn stream(id: u64, context: &[u8], source: &str, interrupted: bool) -> Result<Fact> {
    let prompt: Prompt = serde_json::from_slice(context).unwrap();
    assert_eq!(prompt.question, QUESTION);
    let mut a = Attempt::new(id);
    let wire = format!("wire-{id}");
    let request = match prompt.exchanges.last() {
        None => match prompt.mode {
            Mode::Direct => Request::Direct(Action::Grep {
                query: QUERY.into(),
            }),
            Mode::Guest => Request::FabricExec {
                source: source.into(),
            },
        },
        Some((_, _, Output::Hit(line))) => Request::Direct(Action::Read {
            line: *line,
            limit: 3,
        }),
        Some((_, _, Output::Page { line, text })) => {
            if !text.contains("Some(2)")
                || !text.contains(QUERY)
                || text.contains("stderr")
                || text.lines().last() != Some("}")
            {
                return Err("unexpected fixture evidence");
            }
            a.push(id, Text("Only the exit code. "))?;
            a.push(id, Text(&format!("tests/cli.rs:{line}")))?;
            let answer = a.push(id, Finish)?.ok_or("no terminal")?;
            return Ok(Fact::Answer(answer.text));
        }
    };
    let args = serde_json::to_string(&request).unwrap();
    let (first, second) = args.split_at(1);
    for part in [Start(0, &wire), Delta(0, first), Delta(0, second), End(0)] {
        assert!(a.push(id, part)?.is_none());
    }
    let terminal = if interrupted { Interrupted } else { Finish };
    let complete = a.push(id, terminal)?.ok_or("no terminal")?;
    let [(wire, raw)] = complete.calls.as_slice() else {
        return Err("expected one call");
    };
    Ok(match admit(prompt.mode, wire.clone(), raw) {
        Ok(call) => Fact::Requested(call),
        Err(reason) => Fact::Rejected(reason.into()),
    })
}

struct Fixture {
    root: PathBuf,
    owns_dir: bool,
    snapshot: String,
    allowed: bool,
    calls: Vec<Action>,
    prompts: Vec<String>,
    source: &'static str,
    interrupt: bool,
    budget: usize,
}

impl Fixture {
    fn new(mode: Mode) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "kaji-inspect-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("tests")).unwrap();
        let mut run = Self::attach(root);
        run.owns_dir = true;
        fs::write(run.root.join("tests/cli.rs"), &run.snapshot).unwrap();
        let mut db = journal::open(&run.root.join("turn.db"));
        journal::append(&mut db, 0, Fact::Question(mode, QUESTION.into()), validate).unwrap();
        run
    }

    fn attach(root: PathBuf) -> Self {
        Self {
            root,
            owns_dir: false,
            snapshot: format!(
                "{}\n// {SENTINEL}\n",
                include_str!("../../../../../apps/cli/tests/cli.rs")
            ),
            allowed: true,
            calls: vec![],
            prompts: vec![],
            source: GUEST,
            interrupt: false,
            budget: 2048,
        }
    }

    fn checked_source(&self) -> Result<String> {
        use std::io::Read;
        if !self.allowed {
            return Err("read revoked");
        }
        let mut file = String::new();
        fs::File::open(self.root.join("tests/cli.rs"))
            .map_err(|_| "io")?
            .take(self.snapshot.len() as u64 + 1)
            .read_to_string(&mut file)
            .map_err(|_| "io")?;
        if file != self.snapshot {
            return Err("snapshot changed");
        }
        Ok(file)
    }

    fn dispatch(&mut self, op: &Action) -> Result<Output> {
        let file = self.checked_source()?;
        self.calls.push(op.clone());
        match op {
            Action::Grep { query } => file
                .lines()
                .position(|s| s.contains(query))
                .map(|i| Output::Hit(i as u32 + 1))
                .ok_or("no hit"),
            Action::Read { line, limit } => {
                let text = file
                    .lines()
                    .skip(*line as usize - 1)
                    .take(*limit as usize)
                    .collect::<Vec<_>>()
                    .join("\n");
                if text.len() > 512 {
                    return Err("page limit");
                }
                Ok(Output::Page { line: *line, text })
            }
        }
    }

    fn tick(&mut self) -> Result<Option<String>> {
        let mut db = journal::open(&self.root.join("turn.db"));
        let log = journal::load::<Fact>(&db)?;
        let mut rev = log.len();
        let event = match decide(&log)? {
            Next::Prepare(prompt) => {
                if !prompt.exchanges.is_empty() {
                    self.checked_source()?;
                }
                let id = prompt.exchanges.len() as u64 + 1;
                let context = serde_json::to_string(&prompt).unwrap();
                if context.len() > self.budget {
                    return Err("context full");
                }
                assert!(!context.contains(SENTINEL));
                journal::append(&mut db, rev, Fact::Reserved(id), validate)?;
                rev += 1;
                self.prompts.push(context.clone());
                stream(id, context.as_bytes(), self.source, self.interrupt)?
            }
            Next::Dispatch(op) => {
                let output = self.dispatch(&op)?;
                Fact::Receipt(op, output)
            }
            Next::Wait => return Err("reconcile inference"),
            Next::Rejected => return Err("call rejected"),
            Next::Done(answer) => return Ok(Some(answer)),
        };
        journal::append(&mut db, rev, event, validate)?;
        Ok(None)
    }

    fn finish(&mut self) -> Result<String> {
        loop {
            if let Some(answer) = self.tick()? {
                return Ok(answer);
            }
        }
    }
}

fn validate(log: &[Fact]) -> Result<()> {
    decide(log).map(|_| ())
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if self.owns_dir {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[test]
fn restart_after_grep_commit() {
    use std::{
        env,
        process::{Command, Stdio},
    };
    if let Some(root) = env::var_os("KAJI_INSPECT_DIR") {
        Fixture::attach(root.into()).finish().unwrap();
        panic!("child missed the grep commit");
    }
    for mode in [Mode::Direct, Mode::Guest] {
        let mut run = Fixture::new(mode);
        let status = Command::new(env::current_exe().unwrap())
            .args(["--exact", "inspect::restart_after_grep_commit"])
            .env_clear()
            .env("KAJI_INSPECT_DIR", &run.root)
            .env("KAJI_TURN_CUT", "after-4")
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(71));
        let log = journal::load::<Fact>(&journal::open(&run.root.join("turn.db"))).unwrap();
        let [
            _,
            Fact::Reserved(1),
            Fact::Requested(_),
            Fact::Receipt(Action::Grep { .. }, Output::Hit(line)),
        ] = log.as_slice()
        else {
            panic!("missing durable grep receipt");
        };
        assert_eq!(
            run.finish().unwrap(),
            format!("Only the exit code. tests/cli.rs:{line}")
        );
        assert_eq!(
            run.calls,
            [Action::Read {
                line: *line,
                limit: 3
            }]
        );
        assert_eq!(run.prompts.len(), if mode == Mode::Direct { 2 } else { 1 });
    }
}

#[test]
fn both_routes_resume_with_the_same_page_and_one_read() {
    let mut direct = Fixture::new(Mode::Direct);
    let mut guest = Fixture::new(Mode::Guest);
    let answer = direct.finish().unwrap();
    assert_eq!(guest.finish().unwrap(), answer);
    assert_eq!(guest.finish().unwrap(), answer);
    let line = guest
        .snapshot
        .lines()
        .position(|s| s.contains(QUERY))
        .unwrap() as u32
        + 1;
    assert_eq!(answer, format!("Only the exit code. tests/cli.rs:{line}"));
    assert_eq!(
        guest.calls,
        [
            Action::Grep {
                query: QUERY.into()
            },
            Action::Read { line, limit: 3 }
        ]
    );
    assert_eq!(direct.calls, guest.calls);
    assert_eq!((direct.prompts.len(), guest.prompts.len()), (3, 2));
    let direct_view: Prompt = serde_json::from_str(direct.prompts.last().unwrap()).unwrap();
    let guest_view: Prompt = serde_json::from_str(guest.prompts.last().unwrap()).unwrap();
    let [(wire, Request::FabricExec { .. }, page @ Output::Page { .. })] =
        guest_view.exchanges.as_slice()
    else {
        panic!("expected only the final guest projection")
    };
    assert_eq!(wire, "wire-1");
    let [(first, _, Output::Hit(hit)), (second, _, direct_page)] = direct_view.exchanges.as_slice()
    else {
        panic!("expected both direct results")
    };
    assert_eq!(
        (first.as_str(), second.as_str(), *hit),
        ("wire-1", "wire-2", line)
    );
    assert_eq!(direct_page, page);
    for run in [&direct, &guest] {
        println!(
            "{} sends, {} actions, {} model input bytes",
            run.prompts.len(),
            run.calls.len(),
            run.prompts.iter().map(String::len).sum::<usize>()
        );
    }
}

#[test]
fn interrupted_call_end_cannot_run_or_trigger_another_send() {
    let mut run = Fixture::new(Mode::Guest);
    run.interrupt = true;
    assert_eq!(run.tick(), Err("interrupted"));
    assert_eq!(run.tick(), Err("reconcile inference"));
    assert!(run.calls.is_empty());
    assert_eq!(run.prompts.len(), 1);
}

#[test]
fn bad_guest_data_flow_is_rejected_before_grep() {
    let mut run = Fixture::new(Mode::Guest);
    run.source =
        r#"{ let n = kaji.grep("test").await?; let p = kaji.read(other, 3).await?; Ok(p) }"#;
    assert_eq!(run.finish(), Err("call rejected"));
    let db = journal::open(&run.root.join("turn.db"));
    assert!(matches!(journal::load::<Fact>(&db).unwrap().last(),
        Some(Fact::Rejected(reason)) if reason == "invalid data flow"));
    assert_eq!(run.tick(), Err("call rejected"));
    assert_eq!(run.prompts.len(), 1);
    assert!(run.calls.is_empty());
}

#[test]
fn comparison_syntax_cannot_enter_an_interactive_session() {
    let mut run = Fixture::new(Mode::Guest);
    run.source = include_str!("../../native-guest/guest.rs");
    assert_eq!(run.finish(), Err("call rejected"));
    assert!(run.calls.is_empty());
    assert!(kaji_native_guest::compile(GUEST).is_err());
}

#[test]
fn revoked_evidence_cannot_leave_the_session_after_a_completed_read() {
    let mut run = Fixture::new(Mode::Guest);
    for _ in 0..3 {
        assert_eq!(run.tick(), Ok(None));
    }
    run.allowed = false;
    assert_eq!(run.tick(), Err("read revoked"));
    assert_eq!((run.calls.len(), run.prompts.len()), (2, 1));
}

#[test]
fn drift_or_revocation_blocks_the_dependent_read() {
    for revoked in [false, true] {
        let mut run = Fixture::new(Mode::Guest);
        run.tick().unwrap();
        run.tick().unwrap();
        assert_eq!(run.calls.len(), 1);
        if revoked {
            run.allowed = false;
            assert_eq!(run.tick(), Err("read revoked"));
        } else {
            fs::write(run.root.join("tests/cli.rs"), "unrelated version").unwrap();
            assert_eq!(run.tick(), Err("snapshot changed"));
        }
        assert_eq!((run.calls.len(), run.prompts.len()), (1, 1));
    }
}

#[test]
fn oversized_context_does_not_reserve_or_repeat_the_tools() {
    let mut run = Fixture::new(Mode::Guest);
    run.budget = 128;
    assert_eq!(run.finish(), Err("context full"));
    assert_eq!((run.calls.len(), run.prompts.len()), (2, 1));
    run.budget = 2048;
    run.finish().unwrap();
    assert_eq!((run.calls.len(), run.prompts.len()), (2, 2));
}
