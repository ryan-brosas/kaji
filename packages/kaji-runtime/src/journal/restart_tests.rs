//! Real process exits on both sides of each commit, including before the
//! caller receives an acknowledgement. The mock provider lives outside SQLite.
#![cfg(target_os = "linux")]
use super::{
    recovery::{Fact, Step, Trace},
    sqlite::Store,
};
use crate::session::Error;
use std::{env, fs, io::Write, path::Path, process::Command};

const BINDING: &str = "fixture-workspace";
const QUESTION: &str = "Where does this CLI reject extra arguments, and which test covers it?";
const ANSWER: &str = "src/main.rs exits with 2, covered by tests/cli.rs::rejects_extra_arguments.";
const SOURCES: [&str; 2] = [
    include_str!("../../../../tests/fixtures/inspect/repo/src/main.rs"),
    include_str!("../../../../tests/fixtures/inspect/repo/tests/cli.rs"),
];

fn read(slot: u64) -> Fact {
    let needle = ["ExitCode::from(2)", "fn rejects_extra_arguments"][slot as usize];
    let text = SOURCES[slot as usize]
        .lines()
        .find(|line| line.contains(needle))
        .unwrap();
    Fact::Read {
        slot,
        text: text.trim().to_owned(),
    }
}

fn baseline() -> Vec<Vec<u8>> {
    let mut rows = Vec::new();
    for fact in [
        Fact::Asked(QUESTION.into()),
        Fact::Reserved(1),
        Fact::Searches,
        read(0),
        read(1),
        Fact::Reserved(2),
        Fact::Answer(ANSWER.into()),
    ] {
        rows.push(Trace::replay(&rows).unwrap().encode(&fact).unwrap());
    }
    rows
}

fn commit(store: &mut Store, fact: Fact) {
    let rows = store.load().unwrap();
    let bytes = Trace::replay(&rows).unwrap().encode(&fact).unwrap();
    store.append(rows.len() as u64, &bytes).unwrap();
}

// Only the stack frame that committed the reservation may send. A fresh
// invocation returns the unresolved step, even if status lookup is possible.
fn drive(store: &mut Store, root: &Path) -> Step {
    loop {
        let trace = Trace::replay(&store.load().unwrap()).unwrap();
        match trace.next() {
            Step::Reserve(id) => {
                commit(store, Fact::Reserved(id));
                let mut reply = fs::File::create_new(root.join(format!("reply-{id}")))
                    .expect("duplicate provider send");
                let fact = match id {
                    1 => Fact::Searches,
                    2 => Fact::Answer(ANSWER.into()),
                    _ => panic!("unexpected attempt {id}"),
                };
                let waiting = Trace::replay(&store.load().unwrap()).unwrap();
                reply.write_all(&waiting.encode(&fact).unwrap()).unwrap();
                reply.sync_all().unwrap();
                commit(store, fact);
            }
            Step::Read(slot) => {
                fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(root.join(format!("read-{slot}")))
                    .unwrap()
                    .write_all(b"x")
                    .unwrap();
                commit(store, read(slot));
            }
            step => return step,
        }
    }
}

fn child(root: &Path, test: &str) -> Command {
    let mut cmd = Command::new(env::current_exe().unwrap());
    cmd.env_clear()
        .stdout(std::process::Stdio::null())
        .env("KAJI_RESTART_DIR", root)
        .args([
            "--exact",
            &format!("journal::restart_tests::{test}"),
            "--nocapture",
        ]);
    cmd
}

fn restart(test: &str, side: &str, sequence: usize) {
    if let Some(root) = env::var_os("KAJI_RESTART_DIR") {
        let root = Path::new(&root);
        let mut store = Store::open(&root.join("state"), BINDING).unwrap();
        commit(&mut store, Fact::Asked(QUESTION.into()));
        drive(&mut store, root);
        panic!("missed interruption");
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let state = root.join("state");
    let status = child(root, test)
        .env("KAJI_TEST_CUT", format!("{side}-{sequence}"))
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(71));
    let full = baseline();
    let count = sequence - usize::from(side == "before");
    let mut store = Store::open(&state, BINDING).unwrap();
    assert_eq!(store.load().unwrap(), full[..count]);
    if count == 0 {
        assert!(matches!(drive(&mut store, root), Step::Ask));
        commit(&mut store, Fact::Asked(QUESTION.into()));
    }

    let mut expected = &full[..];
    if count == 2 || count == 6 {
        let attempt = if count == 2 { 1 } else { 2 };
        assert!(matches!(drive(&mut store, root), Step::Reconcile(id) if id == attempt));
        assert_eq!(store.load().unwrap(), full[..count]);
        let reply = root.join(format!("reply-{attempt}"));
        if side == "after" {
            assert!(!reply.try_exists().unwrap());
            expected = &full[..count];
        } else {
            // Recover only the external service's original terminal response.
            let bytes = fs::read(reply).unwrap();
            assert_eq!(bytes, full[count]);
            store.append(count as u64, &bytes).unwrap();
        }
    }
    let done = expected.len() == full.len();
    if done {
        assert!(matches!(drive(&mut store, root), Step::Done));
    }
    // A second attachment observes the exact prefix without owning or scheduling work.
    assert_eq!(Store::inspect(&state, BINDING).unwrap().1, expected);
    let step = drive(&mut store, root);
    assert!(matches!(
        (done, step),
        (true, Step::Done) | (false, Step::Reconcile(_))
    ));
    assert_eq!(store.load().unwrap(), expected);
    for attempt in [1, 2] {
        assert_eq!(
            root.join(format!("reply-{attempt}")).is_file(),
            done || (attempt == 1 && count == 6)
        );
    }
    for slot in [0, 1] {
        // Only an interrupted, uncommitted immutable read may run twice.
        let expected_reads =
            u64::from(done || count == 6) + u64::from(side == "before" && sequence == slot + 4);
        let path = root.join(format!("read-{slot}"));
        if expected_reads == 0 {
            assert!(!path.try_exists().unwrap());
        } else {
            assert_eq!(fs::metadata(path).unwrap().len(), expected_reads);
        }
    }
}

macro_rules! cuts {
    ($($seq:literal: $before:ident, $after:ident;)*) => {$(
        #[test]
        fn $before() { restart(stringify!($before), "before", $seq); }
        #[test]
        fn $after() { restart(stringify!($after), "after", $seq); }
    )*};
}

cuts! {
    1: before_ask, after_ask;
    2: before_first_reservation, after_first_reservation;
    3: before_searches, after_searches;
    4: before_first_read, after_first_read;
    5: before_second_read, after_second_read;
    6: before_second_reservation, after_second_reservation;
    7: before_answer, after_answer;
}

#[test]
fn second_process_can_inspect_but_cannot_write() {
    if let Some(root) = env::var_os("KAJI_RESTART_DIR") {
        let state = Path::new(&root).join("state");
        assert!(matches!(Store::open(&state, BINDING), Err(Error::Busy)));
        assert_eq!(Store::inspect(&state, BINDING).unwrap().1, baseline()[..1]);
        fs::File::create_new(Path::new(&root).join("inspected")).unwrap();
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("state"), BINDING).unwrap();
    commit(&mut store, Fact::Asked(QUESTION.into()));
    let status = child(dir.path(), "second_process_can_inspect_but_cannot_write")
        .status()
        .unwrap();
    assert!(status.success());
    assert!(dir.path().join("inspected").is_file());
    commit(&mut store, Fact::Reserved(1));
    assert_eq!(store.load().unwrap(), baseline()[..2]);
}

#[test]
fn replay_rejects_a_missing_or_repeated_settlement_and_unknown_versions() {
    let rows = baseline();
    let mut gap = rows.clone();
    gap.remove(3);
    assert!(matches!(Trace::replay(&gap), Err(Error::Conflict)));
    let mut duplicate = rows.clone();
    duplicate.insert(4, rows[3].clone());
    assert!(matches!(Trace::replay(&duplicate), Err(Error::Conflict)));
    let mut unknown = rows;
    unknown[0] = br#"{"version":2,"fact":{"Asked":"question"}}"#.to_vec();
    assert!(matches!(Trace::replay(&unknown), Err(Error::Conflict)));
}
