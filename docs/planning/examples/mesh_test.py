"""Offline mesh exercise. One project, synthetic grants, no vendor CLI or network."""
from contextlib import closing
from pathlib import Path
import sqlite3
import tempfile
import unittest


def connect(path):
    db = sqlite3.connect(path)
    db.execute("PRAGMA journal_mode=WAL")
    db.executescript("""
    CREATE TABLE IF NOT EXISTS actors (
        name TEXT PRIMARY KEY, worker TEXT, epoch INTEGER, active INTEGER);
    INSERT OR IGNORE INTO actors VALUES
        ('pi','laptop',1,1), ('codex','vps',1,1),
        ('claude','vps2',1,1), ('opencode','box',1,1);
    CREATE TABLE IF NOT EXISTS resources (
        ref TEXT PRIMARY KEY, body TEXT, allowed INTEGER);
    INSERT OR IGNORE INTO resources VALUES
        ('R9','event 42 was displayed twice',1),
        ('P1','patch for repeated deliveries',1),
        ('private','unrelated transcript',0);
    CREATE TABLE IF NOT EXISTS budget (id INTEGER PRIMARY KEY, slots INTEGER);
    INSERT OR IGNORE INTO budget VALUES (1,2);
    CREATE TABLE IF NOT EXISTS mail (
        seq INTEGER PRIMARY KEY, sender TEXT, mid TEXT, recipient TEXT, kind TEXT,
        ref TEXT, state TEXT DEFAULT 'queued', UNIQUE(sender,mid));
    CREATE TABLE IF NOT EXISTS tasks (
        offer INTEGER PRIMARY KEY REFERENCES mail(seq), owner TEXT, epoch INTEGER);
    """)
    db.execute("PRAGMA foreign_keys=ON")
    return db


# (actor, worker, epoch) is supplied by a trusted adapter in this exercise.
def authenticate(db, binding):
    if not db.execute("SELECT 1 FROM actors WHERE name=? AND worker=? AND epoch=? AND active=1",
                      binding).fetchone():
        raise PermissionError("stale binding")


def project(db, recipient, ref):
    route = db.execute("SELECT worker FROM actors WHERE name=? AND active=1",
                       (recipient,)).fetchone()
    row = db.execute("SELECT body FROM resources WHERE ref=? AND allowed=1", (ref,)).fetchone()
    if not route or route[0] not in {"vps", "vps2", "box", "box2"} or not row:
        raise PermissionError("context unavailable")
    return row[0]


def send(db, binding, mid, recipient, kind, ref):
    sender = binding[0]
    with db:
        db.execute("BEGIN IMMEDIATE")
        authenticate(db, binding)
        prior = db.execute("SELECT seq,recipient,kind,ref FROM mail WHERE sender=? AND mid=?",
                           (sender, mid)).fetchone()
        if prior:
            if prior[1:] != (recipient, kind, ref):
                raise ValueError("conflicting retry")
            return prior[0]
        if (sender, recipient, kind, ref) not in {
            ("pi", "codex", "finding", "R9"),
            ("codex", "claude", "review", "P1"),
            ("codex", "opencode", "test", "P1"),
        }:
            raise PermissionError("out of scope")
        project(db, recipient, ref)
        seq = db.execute("INSERT INTO mail(sender,mid,recipient,kind,ref) VALUES (?,?,?,?,?)",
                         (sender, mid, recipient, kind, ref)).lastrowid
        if kind != "finding":
            if db.execute("UPDATE budget SET slots=slots-1 WHERE id=1 AND slots>0").rowcount != 1:
                raise ValueError("no capacity")
            db.execute("INSERT INTO tasks(offer) VALUES (?)", (seq,))
        return seq


def take(db, binding):
    """Atomically admit one authorized inbox item to a simulated local turn."""
    with db:
        db.execute("BEGIN IMMEDIATE")
        authenticate(db, binding)
        actor, _, epoch = binding
        item = db.execute("""SELECT seq,kind,ref FROM mail WHERE recipient=? AND state='queued'
                             ORDER BY seq LIMIT 1""", (actor,)).fetchone()
        if item is None:
            return None
        seq, kind, ref = item
        text = project(db, actor, ref)
        if kind != "finding":
            if db.execute("UPDATE tasks SET owner=?,epoch=? WHERE offer=? AND owner IS NULL",
                          (actor, epoch, seq)).rowcount != 1:
                raise ValueError("already claimed")
        db.execute("UPDATE mail SET state='admitted' WHERE seq=?", (seq,))
        return (seq, kind, ref, text)


PI = ("pi", "laptop", 1)
CODEX = ("codex", "vps", 1)
CLAUDE = ("claude", "vps2", 1)
OPEN = ("opencode", "box", 1)


class Mesh(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "hub.db"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)

    def test_four_agents_and_two_distinct_claims(self):
        send(self.db, PI, "m1", "codex", "finding", "R9")
        self.assertEqual(take(self.db, CODEX)[2:], ("R9", "event 42 was displayed twice"))
        send(self.db, CODEX, "m2", "claude", "review", "P1")
        send(self.db, CODEX, "m3", "opencode", "test", "P1")
        self.assertEqual(take(self.db, OPEN)[1:3], ("test", "P1"))
        self.assertEqual(take(self.db, CLAUDE)[1:3], ("review", "P1"))
        self.assertIsNone(take(self.db, OPEN))
        self.assertEqual(self.db.execute("SELECT count(owner) FROM tasks").fetchone(), (2,))

    def test_lost_receipt_and_restart(self):
        args = (CODEX, "m2", "claude", "review", "P1")
        seq = send(self.db, *args)
        self.db.close()
        with closing(connect(self.path)) as db:
            self.assertEqual(send(db, *args), seq)
            with self.assertRaisesRegex(ValueError, "conflicting"):
                send(db, CODEX, "m2", "opencode", "test", "P1")
            self.assertEqual(db.execute("SELECT slots FROM budget").fetchone(), (1,))
            self.assertEqual(take(db, CLAUDE)[0], seq)

    def test_move_before_delivery(self):
        seq = send(self.db, CODEX, "m3", "opencode", "test", "P1")
        with self.db:
            self.db.execute("UPDATE actors SET worker='box2',epoch=2 WHERE name='opencode'")
        with self.assertRaises(PermissionError):
            take(self.db, OPEN)
        self.assertEqual(take(self.db, ("opencode", "box2", 2))[0], seq)

    def test_recheck_on_read(self):
        send(self.db, CODEX, "m2", "claude", "review", "P1")
        with self.db:
            self.db.execute("UPDATE resources SET allowed=0 WHERE ref='P1'")
        with self.assertRaises(PermissionError):
            take(self.db, CLAUDE)
        self.assertEqual(self.db.execute("SELECT state FROM mail").fetchone(), ("queued",))
        self.assertEqual(self.db.execute("SELECT owner FROM tasks").fetchone(), (None,))

    def test_capacity_rolls_back_mail(self):
        send(self.db, CODEX, "m2", "claude", "review", "P1")
        send(self.db, CODEX, "m3", "opencode", "test", "P1")
        with self.assertRaisesRegex(ValueError, "capacity"):
            send(self.db, CODEX, "m4", "opencode", "test", "P1")
        self.assertEqual(self.db.execute("SELECT count(*) FROM mail").fetchone(), (2,))

    def test_cannot_forward_private_history_or_delegate_back(self):
        with self.assertRaises(PermissionError):
            send(self.db, PI, "m1", "codex", "finding", "private")
        with self.assertRaises(PermissionError):
            send(self.db, CLAUDE, "m2", "codex", "review", "P1")
        self.assertIsNone(take(self.db, CODEX))


if __name__ == "__main__":
    unittest.main()
