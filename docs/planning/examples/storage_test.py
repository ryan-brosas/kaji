"""One project, one actor, one authorized replica. Synthetic data only."""
import hashlib
import os
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from contextlib import closing
from pathlib import Path


SCHEMA = """
CREATE TABLE IF NOT EXISTS actor (
  id INTEGER PRIMARY KEY CHECK(id=1), epoch INTEGER NOT NULL, head INTEGER NOT NULL
);
INSERT OR IGNORE INTO actor VALUES (1, 1, 0);
CREATE TABLE IF NOT EXISTS events (
  seq INTEGER PRIMARY KEY, command TEXT UNIQUE NOT NULL, epoch INTEGER NOT NULL,
  parent INTEGER NOT NULL, digest TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS outbox (
  seq INTEGER PRIMARY KEY REFERENCES events(seq)
);
"""


def connect(path):
    db = sqlite3.connect(path)
    db.execute("PRAGMA journal_mode=WAL")
    db.execute("PRAGMA synchronous=FULL")
    db.execute("PRAGMA foreign_keys=ON")
    db.executescript(SCHEMA)
    return db


def digest(data):
    return hashlib.sha256(data).hexdigest()


def publish(root, data):
    key = digest(data)
    with tempfile.NamedTemporaryFile(dir=root, delete=False) as tmp:
        tmp.write(data)
        tmp.flush()
        os.fsync(tmp.fileno())
    os.replace(tmp.name, root / key)
    if os.name == "posix":
        directory = os.open(root, os.O_RDONLY)
        try:
            os.fsync(directory)
        finally:
            os.close(directory)
    return key


def commit(root, db, command, epoch, parent, data, crash=None):
    key = publish(root, data)
    with db:
        db.execute("BEGIN IMMEDIATE")
        prior = db.execute("SELECT * FROM events WHERE command=?", (command,)).fetchone()
        if prior:
            if prior[2:] != (epoch, parent, key):
                raise ValueError("command conflict")
            return prior[0]
        seq = parent + 1
        changed = db.execute(
            "UPDATE actor SET head=? WHERE id=1 AND epoch=? AND head=?",
            (seq, epoch, parent),
        )
        if changed.rowcount != 1:
            raise ValueError("stale owner or head")
        db.execute("INSERT INTO events VALUES (?,?,?,?,?)", (seq, command, epoch, parent, key))
        db.execute("INSERT INTO outbox VALUES (?)", (seq,))
        if crash == "before":
            os._exit(71)
    if crash == "after":
        os._exit(72)
    return seq


def receive(root, replica, event, data):
    seq, command, epoch, parent, key = event
    if digest(data) != key:
        raise ValueError("corrupt artifact")
    publish(root, data)
    with replica:
        replica.execute("BEGIN IMMEDIATE")
        old = replica.execute("SELECT * FROM events WHERE seq=?", (seq,)).fetchone()
        if old:
            if old != event:
                raise ValueError("conflicting delivery")
            return seq
        current_epoch, cursor = replica.execute("SELECT epoch,head FROM actor").fetchone()
        if parent != cursor or seq != cursor + 1 or epoch < current_epoch:
            raise ValueError("gap or stale epoch")
        replica.execute("INSERT INTO events VALUES (?,?,?,?,?)", event)
        replica.execute("UPDATE actor SET epoch=?, head=?", (epoch, seq))
    return seq


class Storage(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.copy = self.root / "replica"
        self.copy.mkdir()

    def crash(self, point):
        child = subprocess.run([sys.executable, __file__, "crash", str(self.root), point],
                               timeout=15, check=False)
        self.assertEqual(child.returncode, {"before": 71, "after": 72}[point])

    def test_uncommitted_event_and_notification_roll_back(self):
        self.crash("before")
        with closing(connect(self.root / "main.db")) as db:
            self.assertTrue((self.root / digest(b"P1")).exists())
            self.assertEqual(db.execute("SELECT head FROM actor").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT * FROM outbox").fetchall(), [])
            self.assertEqual(db.execute("SELECT * FROM events").fetchall(), [])
            self.assertEqual(commit(self.root, db, "C1", 1, 0, b"P1"), 1)

    def test_lost_reply_returns_original_receipt(self):
        self.crash("after")
        with closing(connect(self.root / "main.db")) as db:
            self.assertEqual(db.execute("SELECT head FROM actor").fetchone(), (1,))
            self.assertEqual(commit(self.root, db, "C1", 1, 0, b"P1"), 1)
            with self.assertRaisesRegex(ValueError, "conflict"):
                commit(self.root, db, "C1", 1, 0, b"P2")
            self.assertEqual(db.execute("SELECT * FROM outbox").fetchall(), [(1,)])

    def test_owner_and_head_are_both_fenced(self):
        with closing(connect(self.root / "main.db")) as db:
            commit(self.root, db, "C1", 1, 0, b"P1")
            with db:
                db.execute("UPDATE actor SET epoch=2")
            for epoch, head in [(1, 1), (2, 0)]:
                with self.assertRaisesRegex(ValueError, "stale"):
                    commit(self.root, db, "C2", epoch, head, b"P2")
            self.assertEqual(commit(self.root, db, "C2", 2, 1, b"P2"), 2)

    def test_sync_verifies_bytes_and_resumes_after_lost_ack(self):
        with closing(connect(self.root / "main.db")) as db:
            commit(self.root, db, "C1", 1, 0, b"P1")
            commit(self.root, db, "C2", 1, 1, b"P2")
            one, two = db.execute("SELECT * FROM events ORDER BY seq").fetchall()
        with closing(connect(self.copy / "cache.db")) as replica:
            with self.assertRaisesRegex(ValueError, "gap"):
                receive(self.copy, replica, two, b"P2")
            with self.assertRaisesRegex(ValueError, "corrupt"):
                receive(self.copy, replica, one, b"bad")
            self.assertEqual(replica.execute("SELECT head FROM actor").fetchone(), (0,))
            receive(self.copy, replica, one, b"P1")
        with closing(connect(self.copy / "cache.db")) as replica:
            self.assertEqual(receive(self.copy, replica, one, b"P1"), 1)
            with self.assertRaisesRegex(ValueError, "conflicting"):
                receive(self.copy, replica, (1, "other", *one[2:]), b"P1")
            self.assertEqual(receive(self.copy, replica, two, b"P2"), 2)
            self.assertEqual(replica.execute("SELECT COUNT(*) FROM events").fetchone(), (2,))
            self.assertEqual((self.copy / two[4]).read_bytes(), b"P2")


if __name__ == "__main__":
    if sys.argv[1:2] == ["crash"]:
        root = Path(sys.argv[2])
        commit(root, connect(root / "main.db"), "C1", 1, 0, b"P1", sys.argv[3])
    else:
        unittest.main()
