"""Black-box design fixture using Git and SQLite. No network or Kaji runtime."""
import json
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import unittest


def git(root, *args, data=None):
    return subprocess.run(["git", "-C", str(root), *args], input=data,
                          stdout=subprocess.PIPE, check=True).stdout


def transfer(src, dst):
    """Trusted fixture only. Base already present. Never move .git or credentials."""
    base = git(src, "rev-parse", "HEAD")
    assert git(dst, "rev-parse", "HEAD") == base
    for staged in (True, False):
        patch = git(src, "diff", "--binary", "--no-ext-diff", "--no-textconv",
                    *(["--cached"] if staged else []))
        if patch:
            git(dst, "apply", *(["--index"] if staged else []), "-", data=patch)
    # One explicitly approved ordinary file. Other untracked files stay local.
    (dst / "repro.bin").write_bytes((src / "repro.bin").read_bytes())


def move(db, source, epoch, target, checkpoint):
    with db:
        result = db.execute("""
            UPDATE session SET owner=?, epoch=epoch+1, verified=NULL
            WHERE id='s1' AND owner=? AND epoch=? AND checkpoint=? AND verified=?
              AND NOT EXISTS (SELECT 1 FROM effect WHERE state='uncertain')
        """, (target, source, epoch, checkpoint, target))
        if result.rowcount != 1:
            return False
        db.execute("INSERT INTO event(body) VALUES (?)", ("moved to " + target,))
    return True


class Handoff(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.path = self.root / "hub.db"
        self.db = self.connect()
        self.db.executescript("""
            CREATE TABLE session(id PRIMARY KEY,owner,epoch,checkpoint,verified);
            INSERT INTO session VALUES('s1','laptop',4,'c9',NULL);
            CREATE TABLE event(seq INTEGER PRIMARY KEY,body);
            INSERT INTO event(body) VALUES ('user: fix reconnect'),('call:7'),('result:7');
            CREATE TABLE effect(id PRIMARY KEY,state);
            INSERT INTO effect VALUES ('build-42','done');
            CREATE TABLE inbox(command PRIMARY KEY,body);
        """)

    def connect(self):
        db = sqlite3.connect(self.path)
        self.addCleanup(db.close)
        return db

    def verify(self, target="vps"):
        with self.db:
            self.db.execute("UPDATE session SET verified=?", (target,))

    def test_dirty_workspace_round_trip(self):
        src, dst = self.root / "source", self.root / "box"
        src.mkdir()
        git(src, "init", "-q")
        (src / "lib.rs").write_text("base\n")
        (src / "obsolete").write_text("old")
        (src / ".gitignore").write_text(".env\n")
        git(src, "add", ".")
        git(src, "-c", "user.name=Fixture", "-c", "user.email=test@example.invalid",
            "commit", "-qm", "fixture")
        git(self.root, "clone", "-q", "--no-local", str(src), str(dst))
        (src / "lib.rs").write_text("staged\n")
        git(src, "add", "lib.rs")
        (src / "lib.rs").write_text("working\n")
        (src / "obsolete").unlink()
        (src / "repro.bin").write_bytes(bytes(range(256)))
        (src / ".env").write_text("local only")
        (src / "private.txt").write_text("not selected")
        transfer(src, dst)
        for repo in (src, dst):
            self.assertEqual(git(repo, "show", ":lib.rs"), b"staged\n")
            self.assertEqual((repo / "lib.rs").read_text(), "working\n")
            self.assertFalse((repo / "obsolete").exists())
            self.assertEqual((repo / "repro.bin").read_bytes(), bytes(range(256)))
        self.assertFalse((dst / ".env").exists())
        self.assertFalse((dst / "private.txt").exists())
        self.assertEqual(git(src, "write-tree"), git(dst, "write-tree"))

    def test_return_preserves_local_edits_and_flags_overlap(self):
        original = self.root / "original"
        remote = self.root / "remote"
        local = self.root / "local"
        original.write_text("dirty start\nkeep\nend\n")
        remote.write_text("remote fix\nkeep\nend\n")
        local.write_text("dirty start\nkeep\nlocal edit\n")
        command = ["git", "merge-file", "-p", str(local), str(original), str(remote)]
        merged = subprocess.run(command, capture_output=True, check=True)
        self.assertEqual(merged.stdout, b"remote fix\nkeep\nlocal edit\n")
        local.write_text("conflicting fix\nkeep\nend\n")
        conflict = subprocess.run(command, capture_output=True)
        self.assertEqual(conflict.returncode, 1)
        self.assertIn(b"<<<<<<<", conflict.stdout)
        self.assertEqual(local.read_text(), "conflicting fix\nkeep\nend\n")

    def test_unverified_or_wrong_checkpoint_blocks_cutover(self):
        self.assertFalse(move(self.db, "laptop", 4, "vps", "c9"))
        self.verify()
        self.assertFalse(move(self.db, "laptop", 4, "vps", "stale"))
        self.assertFalse(move(self.db, "laptop", 4, "box", "c9"))
        self.assertEqual(self.db.execute("SELECT owner FROM session").fetchone(), ("laptop",))

    def test_lost_reply_and_competing_destination(self):
        self.verify()
        rival = self.connect()
        self.assertTrue(move(self.db, "laptop", 4, "vps", "c9"))
        self.db.close()  # caller never receives the receipt
        self.assertFalse(move(rival, "laptop", 4, "box", "c9"))
        self.assertFalse(move(rival, "laptop", 4, "vps", "c9"))
        phone = self.connect()
        self.assertEqual(phone.execute("SELECT id,owner,epoch FROM session").fetchone(),
                         ("s1", "vps", 5))
        self.assertEqual(phone.execute("SELECT body FROM event ORDER BY seq").fetchall(),
                         [("user: fix reconnect",), ("call:7",), ("result:7",), ("moved to vps",)])
        self.assertEqual(phone.execute("SELECT * FROM effect").fetchall(), [("build-42","done")])

    def test_old_owner_cannot_append_after_move(self):
        self.verify()
        self.assertTrue(move(self.db, "laptop", 4, "vps", "c9"))
        with self.db:
            for owner, epoch, expected in [("laptop",4,0), ("vps",5,1)]:
                change = self.db.execute("""
                    INSERT INTO event(body) SELECT 'next turn' FROM session
                    WHERE id='s1' AND owner=? AND epoch=?
                """, (owner, epoch))
                self.assertEqual(change.rowcount, expected)
        self.assertFalse(move(self.db, "vps", 5, "box", "c9"))

    def test_uncertain_job_blocks_move(self):
        self.verify("box")
        with self.db:
            self.db.execute("UPDATE effect SET state='uncertain'")
        self.assertFalse(move(self.db, "laptop", 4, "box", "c9"))

    def test_queued_phone_message_survives_restart_and_retry(self):
        body = json.dumps({"text": "also test timeout"})
        for db in (self.db, self.connect()):
            with db:
                db.execute("INSERT OR IGNORE INTO inbox VALUES('phone-3',?)", (body,))
        self.verify()
        self.assertTrue(move(self.db, "laptop", 4, "vps", "c9"))
        self.assertEqual(self.connect().execute("SELECT body FROM inbox").fetchall(), [(body,)])


if __name__ == "__main__":
    unittest.main()
