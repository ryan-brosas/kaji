//! One trusted invocation, one move, two processes and three independent databases.
//! Loopback carries fixture data only. The coordinator compares the entire export.
#[path = "transport.rs"]
mod transport;
use super::*;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::Command,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_FRAME: usize = 64 * 1024;
const TARGET: &str = "worker-b/boot-1";

fn send(stream: &mut impl Write, body: &[u8]) {
    assert!(body.len() <= MAX_FRAME);
    stream
        .write_all(&(body.len() as u32).to_be_bytes())
        .unwrap();
    stream.write_all(body).unwrap();
    stream.flush().unwrap();
}

fn receive(stream: &mut impl Read) -> Vec<u8> {
    let mut header = [0; 4];
    stream.read_exact(&mut header).unwrap();
    let len = u32::from_be_bytes(header) as usize;
    assert!(len <= MAX_FRAME);
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes).unwrap();
    bytes
}

#[derive(Serialize, Deserialize)]
struct Checkpoint {
    version: u32,
    snapshot: String,
    image: String,
    revision: usize,
    frame: String,
    ops: Vec<(usize, usize, String, Option<String>)>,
    events: Vec<(usize, String)>,
}

fn export(db: &mut Connection) -> Vec<u8> {
    let tx = db.transaction().unwrap();
    let (image, revision, frame) = tx
        .query_row("SELECT image,revision,frame FROM vm", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    let ops = tx
        .prepare("SELECT g,l,request,receipt FROM ops ORDER BY g,l")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let events = tx
        .prepare("SELECT revision,kind FROM events ORDER BY revision")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    tx.commit().unwrap();
    serde_json::to_vec(&Checkpoint {
        version: 1,
        snapshot: FILE.into(),
        image,
        revision,
        frame,
        ops,
        events,
    })
    .unwrap()
}

fn stage(path: &Path, v: &Verified, bytes: &[u8]) -> Result<()> {
    let c: Checkpoint = serde_json::from_slice(bytes).map_err(|_| "invalid export")?;
    if c.version != 1 || c.image != serde_json::to_string(&v.image).unwrap() || c.snapshot != FILE {
        return Err("incompatible");
    }
    let f: Frame = serde_json::from_str(&c.frame).map_err(|_| "frame")?;
    f.validate(v);
    let p = f.pending.ok_or("pending group")?;
    if (p.group, p.width) != (0, 2) || c.ops.len() != 2 || c.events.len() != c.revision {
        return Err("incomplete");
    }
    if path.exists() {
        return Err("occupied");
    }
    let mut db = open(path, v);
    let tx = db.transaction().unwrap();
    tx.execute_batch(
        "CREATE TABLE owner(id INTEGER PRIMARY KEY, epoch INTEGER, phase TEXT);
                      INSERT INTO owner VALUES(1,1,'standby');",
    )
    .unwrap();
    tx.execute(
        "UPDATE vm SET revision=?,frame=?",
        params![c.revision, c.frame],
    )
    .unwrap();
    for (group, lane, request, receipt) in c.ops {
        tx.execute(
            "INSERT INTO ops VALUES(?,?,?,?)",
            params![group, lane, request, receipt],
        )
        .unwrap();
    }
    for (revision, kind) in c.events {
        tx.execute("INSERT INTO events VALUES(?,?)", params![revision, kind])
            .unwrap();
    }
    tx.commit().unwrap();
    Ok(())
}

// The pinned bytes stand in for a manifest root. Each file models exactly one move.
fn freeze(hub: &Connection, bytes: &[u8]) {
    hub.execute_batch(
        "CREATE TABLE assignment(owner TEXT, epoch INTEGER, phase TEXT,
                       target TEXT, checkpoint BLOB, recovery BLOB);",
    )
    .unwrap();
    hub.execute(
        "INSERT INTO assignment VALUES('worker-a',1,'frozen',?,?,NULL)",
        params![TARGET, bytes],
    )
    .unwrap();
}

fn promote(hub: &Connection, instance: &str, ready: &[u8], action: Recovery) -> Result<()> {
    let changed = hub
        .execute(
            "UPDATE assignment SET owner=target,epoch=epoch+1,phase='active',recovery=?
          WHERE owner='worker-a' AND epoch=1 AND phase='frozen'
            AND target=? AND checkpoint=?",
            params![serde_json::to_vec(&action).unwrap(), instance, ready],
        )
        .unwrap();
    (changed == 1).then_some(()).ok_or("not authorized")
}

// Retry delivery by reading the decision committed with the ownership change.
fn activation(hub: &Connection, instance: &str, ready: &[u8]) -> Result<(u32, Recovery)> {
    let (epoch, raw): (u32, Vec<u8>) = hub
        .query_row(
            "SELECT epoch,recovery FROM assignment WHERE phase='active'
               AND owner=? AND checkpoint=?",
            params![instance, ready],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| "no activation")?;
    Ok((epoch, serde_json::from_slice(&raw).unwrap()))
}

fn can_dispatch(hub: &Connection, instance: &str, epoch: u32) -> bool {
    hub.query_row(
        "SELECT EXISTS(SELECT 1 FROM assignment
                   WHERE phase='active' AND owner=? AND epoch=?)",
        params![instance, epoch],
        |r| r.get(0),
    )
    .unwrap()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Recovery {
    Adopt(V),
    RepeatLookup,
}

enum Effect {
    SnapshotLookup,
    OpaqueMutation,
}

enum Attempt {
    Finished(Reply),
    Running,
    Lost,
}

// The only outstanding attempt here is epoch 1, group 0, lane 0.
fn reconcile(effect: Effect, attempt: Attempt, same_snapshot: bool) -> Result<Recovery> {
    if !same_snapshot {
        return Err("snapshot changed");
    }
    match (effect, attempt) {
        (_, Attempt::Running) => Err("attach to attempt"),
        (Effect::OpaqueMutation, _) => Err("needs reconciliation"),
        (Effect::SnapshotLookup, Attempt::Lost) => Ok(Recovery::RepeatLookup),
        (
            Effect::SnapshotLookup,
            Attempt::Finished(Reply {
                epoch: 1,
                group: 0,
                lane: 0,
                value: value @ V::Row(_),
            }),
        ) => Ok(Recovery::Adopt(value)),
        _ => Err("unrelated receipt"),
    }
}

fn destination(addr: std::net::SocketAddr) {
    let (mut stream, body) = transport::download(addr);
    let v = frontend::compile(LOOP).unwrap();
    let limits = resources::admitted_fixture(&v);
    let path = Path::new("target.sqlite");
    stage(path, &v, &body).unwrap();
    let mut db = attach(path, &v);
    assert_eq!(quantum(&mut db, &v, &limits, 1, TWO), Err("blocked"));
    send(&mut stream, &export(&mut db));
    let (epoch, action): (u32, Recovery) = serde_json::from_slice(&receive(&mut stream)).unwrap();
    assert_eq!(epoch, 2);
    send(&mut stream, &serde_json::to_vec(&(epoch, 1)).unwrap());
    let ack: (u32, u32, u32) = serde_json::from_slice(&receive(&mut stream)).unwrap();
    assert_eq!(ack, (epoch, 1, 40));
    assert_eq!(
        db.execute(
            "UPDATE owner SET epoch=?,phase='running'
                           WHERE epoch=1 AND phase='standby'",
            [epoch]
        )
        .unwrap(),
        1
    );
    runtime().block_on(async {
        let reply = match action {
            Recovery::Adopt(value) => Reply {
                epoch,
                group: 0,
                lane: 0,
                value,
            },
            Recovery::RepeatLookup => {
                let mut group = Group::start(&mut db, &limits, epoch).unwrap();
                assert_eq!(group.gates.keys().copied().collect::<Vec<_>>(), [0]);
                group.release(0).await
            }
        };
        assert!(settle(&mut db, &v, reply).unwrap());
        complete(&mut db, &v, &limits, epoch).await;
    });
    send(&mut stream, &export(&mut db));
}

fn exercise(source: &Path, late: bool) {
    let root = source.parent().unwrap();
    let v = frontend::compile(LOOP).unwrap();
    let limits = resources::admitted_fixture(&v);
    let mut db = attach(source, &v);
    let attempt = runtime().block_on(async {
        assert_eq!(quantum(&mut db, &v, &limits, 1, LONG), Ok(Slice::Park));
        let mut group = Group::start(&mut db, &limits, 1).unwrap();
        assert!(settle(&mut db, &v, group.release(1).await).unwrap());
        let attempt = if late {
            Attempt::Finished(group.release(0).await)
        } else {
            assert_eq!(group.abort_and_drain().await, 1);
            Attempt::Lost
        };
        close_gate(&mut db, 1, "frozen").unwrap();
        attempt
    });
    let body = export(&mut db);
    drop(db);
    let authority = root.join("authority.sqlite");
    let hub = Connection::open(&authority).unwrap();
    freeze(&hub, &body);
    assert!(!can_dispatch(&hub, "worker-a", 1));
    let dir = root.join("worker-b");
    std::fs::create_dir(&dir).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .env_clear()
        .env(
            "KAJI_MIGRATION_PORT",
            listener.local_addr().unwrap().port().to_string(),
        )
        .args([
            "--exact",
            "unified::async_runtime::migration::worker_transfer",
        ])
        .spawn()
        .unwrap();
    let pipe = child.stdin.take().unwrap();
    let accept = || {
        let until = Instant::now() + TIMEOUT;
        loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(child.try_wait().unwrap().is_none() && Instant::now() < until);
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("{e}"),
            }
        }
    };
    let mut stream = transport::serve(accept, pipe, &body);
    let ready = receive(&mut stream);
    let action = reconcile(Effect::SnapshotLookup, attempt, true).unwrap();
    promote(&hub, TARGET, &ready, action).unwrap();
    drop(hub); // Lose the activation reply and restart the authority.
    let mut hub = Connection::open(&authority).unwrap();
    let (epoch, action) = activation(&hub, TARGET, &ready).unwrap();
    assert_eq!(matches!(&action, Recovery::Adopt(_)), late);
    assert_eq!(
        activation(&hub, TARGET, &ready).unwrap(),
        (epoch, action.clone())
    );
    assert!(promote(&hub, TARGET, &ready, Recovery::RepeatLookup).is_err());
    assert_eq!(epoch, 2);
    assert!(!can_dispatch(&hub, "worker-a", 1));
    assert!(can_dispatch(&hub, TARGET, epoch));
    let mut old = attach(source, &v);
    assert_eq!(quantum(&mut old, &v, &limits, 1, TWO), Err("frozen"));
    transport::grant(&hub);
    send(&mut stream, &serde_json::to_vec(&(epoch, action)).unwrap());
    let (owner, seq) = serde_json::from_slice(&receive(&mut stream)).unwrap();
    let expires = transport::renew(&mut hub, owner, seq, 10).unwrap();
    send(
        &mut stream,
        &serde_json::to_vec(&(owner, seq, expires)).unwrap(),
    );
    let result = receive(&mut stream);
    assert!(child.wait().unwrap().success());
    let mut oracle = open(Path::new(":memory:"), &v);
    finish(&mut oracle, &v);
    assert_eq!(result, export(&mut oracle));
    assert_eq!(export(&mut old), body);
}

#[test]
fn worker_transfer() {
    if let Ok(port) = std::env::var("KAJI_MIGRATION_PORT") {
        let addr = ([127, 0, 0, 1], port.parse::<u16>().unwrap()).into();
        destination(addr);
        return;
    }
    for late in [false, true] {
        with_db(|path| exercise(path, late));
    }
}

#[test]
fn cutover_requires_pinned_bytes_target_and_open_control_gate() {
    let hub = Connection::open_in_memory().unwrap();
    freeze(&hub, b"checkpoint");
    assert!(promote(&hub, TARGET, b"truncated", Recovery::RepeatLookup).is_err());
    assert!(
        promote(
            &hub,
            "worker-b/boot-2",
            b"checkpoint",
            Recovery::RepeatLookup
        )
        .is_err()
    );
    assert!(!can_dispatch(&hub, TARGET, 2));
    hub.execute("UPDATE assignment SET phase='stopped'", [])
        .unwrap();
    assert!(promote(&hub, TARGET, b"checkpoint", Recovery::RepeatLookup).is_err());
    assert!(!can_dispatch(&hub, TARGET, 2));
    assert!(activation(&hub, TARGET, b"checkpoint").is_err());
}

#[test]
fn uncertainty_does_not_authorize_a_second_mutation() {
    use Attempt::*;
    use Effect::*;
    assert_eq!(
        reconcile(OpaqueMutation, Lost, true),
        Err("needs reconciliation")
    );
    assert_eq!(
        reconcile(SnapshotLookup, Running, true),
        Err("attach to attempt")
    );
    assert_eq!(
        reconcile(SnapshotLookup, Lost, false),
        Err("snapshot changed")
    );
    let wrong = Reply {
        epoch: 1,
        group: 0,
        lane: 1,
        value: V::Row(None),
    };
    assert_eq!(
        reconcile(SnapshotLookup, Finished(wrong), true),
        Err("unrelated receipt")
    );
}

#[test]
fn partial_or_incompatible_import_never_creates_a_runnable_store() {
    with_db(|path| {
        let v = frontend::compile(LOOP).unwrap();
        let limits = resources::admitted_fixture(&v);
        let mut db = attach(Path::new(":memory:"), &v);
        assert_eq!(quantum(&mut db, &v, &limits, 1, LONG), Ok(Slice::Park));
        close_gate(&mut db, 1, "frozen").unwrap();
        let body = export(&mut db);
        assert_eq!(
            stage(path, &v, &body[..body.len() / 2]),
            Err("invalid export")
        );
        let mut c: Checkpoint = serde_json::from_slice(&body).unwrap();
        c.ops.pop();
        assert_eq!(
            stage(path, &v, &serde_json::to_vec(&c).unwrap()),
            Err("incomplete")
        );
        c.snapshot.clear();
        assert_eq!(
            stage(path, &v, &serde_json::to_vec(&c).unwrap()),
            Err("incompatible")
        );
        assert!(!path.exists());
        stage(path, &v, &body).unwrap();
        assert_eq!(stage(path, &v, &body), Err("occupied"));
    });
}
