#![cfg(feature = "local")]
use kaji_runtime::session::*;
use serde::Deserialize;
use std::{
    future::Future,
    task::{Context, Poll, Waker},
};

const INTENT: &str = include_str!("../../../tests/fixtures/inspect/intent.json");
const FACTS: &str = include_str!("../../../tests/fixtures/inspect/facts.jsonl");

#[derive(Deserialize)]
#[serde(try_from = "u8")]
struct V1;
impl TryFrom<u8> for V1 {
    type Error = &'static str;
    fn try_from(v: u8) -> Result<Self, Self::Error> {
        if v == 1 {
            Ok(Self)
        } else {
            Err("unsupported version")
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    #[serde(rename = "v")]
    _version: V1,
    id: CommandId,
    command: Command,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fact {
    #[serde(rename = "v")]
    _version: V1,
    event: Committed,
}

// Time of delivery must never affect request identity.
#[derive(Default)]
struct FakeWriter {
    clock: u64,
    admitted: Option<(u64, Intent, Receipt)>,
}
impl FakeWriter {
    fn submit(&mut self, intent: Intent, events: &[Committed]) -> Result<Receipt, Error> {
        if let Some((_, old, receipt)) = &self.admitted {
            return if old.id == intent.id && old.command == intent.command {
                Ok(receipt.clone())
            } else {
                Err(Error::Conflict)
            };
        }
        let last = events.last().unwrap();
        let receipt = Receipt {
            command: intent.id,
            turn: last.turn,
            revision: last.revision,
            cursor: last.cursor.clone(),
        };
        self.admitted = Some((self.clock, intent, receipt.clone()));
        Ok(receipt)
    }
}

#[derive(Clone)]
struct Client(Receipt);

struct Empty;
impl<T> Feed<T> for Empty {
    async fn next(&mut self) -> Result<Option<T>, Error> {
        Ok(None)
    }
}
impl SessionHandle for Client {
    type Events = Empty;
    type Previews = Empty;
    async fn submit(&self, id: CommandId, command: Command) -> Result<Receipt, Error> {
        let expected: Intent = serde_json::from_str(INTENT).unwrap();
        if expected.id == id && expected.command == command {
            Ok(self.0.clone())
        } else {
            Err(Error::Conflict)
        }
    }
    async fn receipt(&self, id: CommandId) -> Result<Option<Receipt>, Error> {
        Ok((self.0.command == id).then(|| self.0.clone()))
    }
    async fn snapshot(&self) -> Result<Snapshot, Error> {
        Err(Error::Closed)
    }
    fn subscribe(&self, _: Option<Cursor>) -> Empty {
        Empty
    }
    fn previews(&self) -> Empty {
        Empty
    }
}

fn on_another_thread(handle: impl SessionHandle) -> Receipt {
    let task = async move {
        let intent: Intent = serde_json::from_str(INTENT).unwrap();
        handle.submit(intent.id, intent.command).await
    };
    std::thread::spawn(move || {
        let mut context = Context::from_waker(Waker::noop());
        match std::pin::pin!(task).poll(&mut context) {
            Poll::Ready(result) => result.unwrap(),
            Poll::Pending => panic!("fixture must reply immediately"),
        }
    })
    .join()
    .unwrap()
}

#[test]
fn replay_preserves_identity_and_distinguishes_positions() {
    let events: Vec<_> = FACTS
        .lines()
        .map(|line| serde_json::from_str::<Fact>(line).unwrap().event)
        .collect();
    let [first, last] = events.as_slice() else {
        panic!("expected one two-event commit")
    };
    let intent: Intent = serde_json::from_str(INTENT).unwrap();
    let Command::Resume { turn, expected } = intent.command else {
        panic!("resume fixture")
    };
    assert_eq!(expected.to_string(), "7");
    assert_eq!(first.revision.to_string(), "8");
    assert_eq!(first.turn, Some(turn));
    assert_eq!(last.turn, Some(turn));
    assert_eq!(first.revision, last.revision);
    assert_ne!(first.cursor, last.cursor);
    assert_eq!(first.change, Change::Accepted(CommandId(7)));
    assert_eq!(last.change, Change::Resumed(CommandId(7)));
    let mut writer = FakeWriter::default();
    let mut submit = |s: &str| {
        writer.clock += 1;
        writer.submit(serde_json::from_str(s).unwrap(), &events)
    };
    let receipt = submit(INTENT).unwrap();
    assert_eq!(on_another_thread(Client(receipt.clone())), receipt);
    assert_eq!(receipt.cursor.as_str(), "c12");
    assert_eq!(
        submit(r#"{"command":{"Resume":{"turn":1,"expected":7}},"v":1,"id":7}"#),
        Ok(receipt)
    );
    assert_eq!(
        submit(&INTENT.replace("expected\":7", "expected\":8")),
        Err(Error::Conflict)
    );
    let ask = r#"{"v":1,"id":7,"command":{"Ask":{"text":"ask"}}}"#;
    assert_eq!(submit(ask), Err(Error::Conflict));
    assert_eq!(writer.admitted.unwrap().0, 1);
    let mut writer = FakeWriter::default();
    writer
        .submit(serde_json::from_str(ask).unwrap(), &events)
        .unwrap();
    assert_eq!(
        writer.submit(
            serde_json::from_str(&ask.replace("ask", "ask ")).unwrap(),
            &events
        ),
        Err(Error::Conflict)
    );
}

#[test]
fn rejects_unsupported_or_ambiguous_records() {
    for bad in [
        INTENT.replace("\"v\":1", "\"v\":2"),
        INTENT.replace("\"id\":7", "\"id\":7,\"id\":7"),
        INTENT.replace("\"turn\":1", "\"turn\":-1"),
        INTENT.replace("\"turn\":1", "\"turn\":1,\"other\":2"),
    ] {
        assert!(serde_json::from_str::<Intent>(&bad).is_err());
    }
    for line in FACTS.lines() {
        assert!(serde_json::from_str::<Fact>(&line.replace("\"v\":1", "\"v\":2")).is_err());
    }
}
