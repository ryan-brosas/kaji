"""A3/A5/A8 session admission experiment, not a Kaji runtime implementation.

Uses synthetic, preauthorized callers, a SQLite file, and a fake provider. The
lost acknowledgement is simulated after commit. Numeric cursors stand in for
opaque cursors. Threads share one process. Authentication, cursor retention,
actual process crashes, migrations, provider status lookup, and explicit
replacement authorization are out of scope.
"""
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
from pathlib import Path
import sqlite3
import tempfile
import threading
import unittest


SCHEMA = """
PRAGMA journal_mode=WAL;
PRAGMA synchronous=FULL;
CREATE TABLE session (
  id TEXT PRIMARY KEY, revision INTEGER NOT NULL, epoch INTEGER NOT NULL,
  turn TEXT NOT NULL, status TEXT NOT NULL, attempt TEXT
);
CREATE TABLE event (
  cursor INTEGER PRIMARY KEY, session TEXT NOT NULL REFERENCES session(id),
  revision INTEGER NOT NULL, kind TEXT NOT NULL
);
CREATE TABLE receipt (
  session TEXT NOT NULL REFERENCES session(id), caller TEXT NOT NULL,
  command TEXT NOT NULL, payload TEXT NOT NULL, revision INTEGER NOT NULL,
  cursor INTEGER NOT NULL REFERENCES event(cursor),
  PRIMARY KEY (session, caller, command)
);
INSERT INTO session VALUES ('s1', 3, 1, 'turn-1', 'held', NULL);
INSERT INTO event(session, revision, kind) VALUES
  ('s1', 1, 'asked'), ('s1', 2, 'stopped'), ('s1', 3, 'held');
"""


def connect(path):
    db = sqlite3.connect(path, timeout=5)
    db.execute("PRAGMA foreign_keys=ON")
    return db


def resume(db, session, caller, command, turn, expected, epoch):
    payload = json.dumps(["resume", turn, expected], separators=(",", ":"))
    with db:
        db.execute("BEGIN IMMEDIATE")
        prior = db.execute(
            "SELECT payload, revision, cursor FROM receipt "
            "WHERE session=? AND caller=? AND command=?", (session, caller, command)
        ).fetchone()
        if prior:
            if prior[0] != payload:
                raise ValueError("command ID conflict")
            return prior[1:]

        row = db.execute(
            "SELECT revision, epoch, turn, status FROM session WHERE id=?", (session,)
        ).fetchone()
        if row is None:
            raise ValueError("unknown session")
        revision, owner, current_turn, status = row
        if epoch != owner:
            raise ValueError("stale owner")
        if expected != revision:
            raise ValueError("stale revision")
        if turn != current_turn:
            raise ValueError("wrong turn")
        if status == "uncertain":
            raise ValueError("reconciliation required")
        if status != "held":
            raise ValueError("turn not held")

        changed = db.execute(
            "UPDATE session SET revision=revision+1, status='running' "
            "WHERE id=? AND revision=? AND epoch=? AND turn=? AND status='held'",
            (session, expected, epoch, turn),
        )
        if changed.rowcount != 1:
            raise ValueError("fenced")
        revision += 1
        db.execute("INSERT INTO event(session, revision, kind) VALUES (?, ?, 'accepted')",
                   (session, revision))
        cursor = db.execute(
            "INSERT INTO event(session, revision, kind) VALUES (?, ?, 'resumed')",
            (session, revision),
        ).lastrowid
        db.execute("INSERT INTO receipt VALUES (?, ?, ?, ?, ?, ?)",
                   (session, caller, command, payload, revision, cursor))
        return revision, cursor


def advance(db, session, epoch, provider):
    """Reserve once, then let the fake send lose its response."""
    with db:
        db.execute("BEGIN IMMEDIATE")
        revision, owner, status = db.execute(
            "SELECT revision, epoch, status FROM session WHERE id=?", (session,)
        ).fetchone()
        if epoch != owner:
            raise ValueError("stale owner")
        if status == "uncertain":
            return "reconcile"
        if status != "running":
            raise ValueError("turn not running")
        db.execute("UPDATE session SET revision=revision+1, status='uncertain', "
                   "attempt='attempt-2' WHERE id=?", (session,))
        db.execute("INSERT INTO event(session, revision, kind) VALUES (?, ?, ?)",
                   (session, revision + 1, "reconciliation required"))
    provider.send("attempt-2")
    return "reconcile"


def readonly(path):
    db = sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)
    db.execute("PRAGMA query_only=ON")
    return db


def inspect(path, session):
    with closing(readonly(path)) as db:
        db.execute("BEGIN")
        view = db.execute("SELECT revision, epoch, turn, status, attempt "
                          "FROM session WHERE id=?", (session,)).fetchone()
        cursor = db.execute("SELECT COALESCE(MAX(cursor), 0) FROM event WHERE session=?",
                            (session,)).fetchone()[0]
        return view, cursor


def events_after(db, session, cursor):
    return db.execute("SELECT cursor, revision, kind FROM event "
                      "WHERE session=? AND cursor>? ORDER BY cursor",
                      (session, cursor)).fetchall()


class LostReplyProvider:
    def __init__(self):
        self.sends = []

    def send(self, attempt):
        self.sends.append(attempt)


class SessionReceipts(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "session.db"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)

    def state(self):
        return tuple(self.db.execute(f"SELECT * FROM {table} ORDER BY rowid").fetchall()
                     for table in ("session", "event", "receipt"))

    def race(self, commands):
        gate = threading.Barrier(2)

        def worker(command):
            with closing(connect(self.path)) as db:
                gate.wait(timeout=5)
                try:
                    return "ok", resume(db, "s1", "cli", command, "turn-1", 3, 2)
                except ValueError as error:
                    return "error", str(error)

        with ThreadPoolExecutor(max_workers=2) as pool:
            return list(pool.map(worker, commands))

    def test_lost_ack_returns_receipt_and_rejects_changed_payload(self):
        resume(self.db, "s1", "cli", "c1", "turn-1", 3, 1)  # response lost
        self.db.close()
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.assertEqual(resume(self.db, "s1", "cli", "c1", "turn-1", 3, 1), (4, 5))
        before = self.state()
        for turn, expected in [("other-turn", 3), ("turn-1", 4)]:
            with self.assertRaisesRegex(ValueError, "command ID conflict"):
                resume(self.db, "s1", "cli", "c1", turn, expected, 1)
        self.assertEqual(self.state(), before)
        self.assertEqual(len(before[2]), 1)

    def test_command_identity_is_scoped_to_caller_and_session(self):
        resume(self.db, "s1", "cli", "c1", "turn-1", 3, 1)
        with self.assertRaisesRegex(ValueError, "stale revision"):
            resume(self.db, "s1", "other", "c1", "turn-1", 3, 1)
        with self.db:
            self.db.execute("INSERT INTO session VALUES ('s2', 3, 1, 'turn-1', 'held', NULL)")
            self.db.executemany("INSERT INTO event(session, revision, kind) VALUES ('s2', ?, ?)",
                                [(1, "asked"), (2, "stopped"), (3, "held")])
        self.assertEqual(resume(self.db, "s2", "cli", "c1", "turn-1", 3, 1), (4, 10))
        self.assertEqual(self.db.execute("SELECT COUNT(*) FROM receipt").fetchone()[0], 2)

    def test_competing_resumes_and_stale_owner_are_fenced(self):
        with self.db:
            self.db.execute("UPDATE session SET epoch=2 WHERE id='s1'")
        before = self.state()
        with self.assertRaisesRegex(ValueError, "stale owner"):
            resume(self.db, "s1", "cli", "old", "turn-1", 3, 1)
        with self.assertRaisesRegex(ValueError, "stale revision"):
            resume(self.db, "s1", "cli", "stale", "turn-1", 2, 2)
        self.assertEqual(self.state(), before)
        outcomes = self.race(("left", "right"))
        self.assertEqual(sum(kind == "ok" for kind, _ in outcomes), 1)
        self.assertIn(("error", "stale revision"), outcomes)
        self.assertEqual(self.db.execute("SELECT revision, status FROM session").fetchone(),
                         (4, "running"))
        self.assertEqual(self.db.execute("SELECT COUNT(*) FROM receipt").fetchone()[0], 1)
        self.assertEqual(len(events_after(self.db, "s1", 3)), 2)
        before = self.state()
        with self.assertRaisesRegex(ValueError, "stale owner"):
            resume(self.db, "s1", "cli", "old-again", "turn-1", 4, 1)
        self.assertEqual(self.state(), before)

    def test_concurrent_duplicate_submission_returns_one_receipt(self):
        with self.db:
            self.db.execute("UPDATE session SET epoch=2 WHERE id='s1'")
        self.assertEqual(self.race(("c1", "c1")), [("ok", (4, 5)), ("ok", (4, 5))])
        self.assertEqual(self.db.execute("SELECT COUNT(*) FROM receipt").fetchone()[0], 1)
        self.assertEqual(len(events_after(self.db, "s1", 3)), 2)

    def test_cursor_is_not_a_revision(self):
        self.assertEqual(resume(self.db, "s1", "cli", "c1", "turn-1", 3, 1), (4, 5))
        self.assertEqual(events_after(self.db, "s1", 3),
                         [(4, 4, "accepted"), (5, 4, "resumed")])
        self.assertEqual(events_after(self.db, "s1", 4), [(5, 4, "resumed")])
        self.assertEqual(events_after(self.db, "s1", 5), [])
        self.assertEqual(inspect(self.path, "s1")[1], 5)

    def test_inspect_is_read_only(self):
        before = self.state()
        self.assertEqual(inspect(self.path, "s1"), ((3, 1, "turn-1", "held", None), 3))
        with closing(readonly(self.path)) as db:
            with self.assertRaises(sqlite3.OperationalError):
                db.execute("UPDATE session SET epoch=epoch+1")
        self.assertEqual(self.state(), before)

    def test_unknown_attempt_is_not_resent_on_retry_or_reconnect(self):
        provider = LostReplyProvider()
        receipt = resume(self.db, "s1", "cli", "c1", "turn-1", 3, 1)
        self.assertEqual(advance(self.db, "s1", 1, provider), "reconcile")
        self.db.close()
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        before = self.state()
        self.assertEqual(inspect(self.path, "s1")[0][3:], ("uncertain", "attempt-2"))
        self.assertEqual(resume(self.db, "s1", "cli", "c1", "turn-1", 3, 1), receipt)
        with self.assertRaisesRegex(ValueError, "reconciliation required"):
            resume(self.db, "s1", "cli", "new", "turn-1", 5, 1)
        self.assertEqual(advance(self.db, "s1", 1, provider), "reconcile")
        self.assertEqual(provider.sends, ["attempt-2"])
        self.assertEqual(self.state(), before)


if __name__ == "__main__":
    unittest.main(verbosity=2)
