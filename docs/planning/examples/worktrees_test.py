"""Real Git, synthetic files and disposable local directories. Requires Git 2.38+."""
from dataclasses import dataclass, replace
from hashlib import sha256
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


def git(path, *args, data=None, status=0):
    # Keep Git state, identity and configuration independent of the invoking repo.
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
               GIT_AUTHOR_NAME="Fixture", GIT_COMMITTER_NAME="Fixture",
               GIT_AUTHOR_EMAIL="fixture@example.invalid",
               GIT_COMMITTER_EMAIL="fixture@example.invalid",
               GIT_TERMINAL_PROMPT="0", LC_ALL="C")
    result = subprocess.run(["git", "-C", str(path), *args], env=env, input=data,
                            capture_output=True, timeout=15)
    if result.returncode != status:
        raise AssertionError((args, result.returncode, result.stderr, result.stdout))
    return result.stdout


def oid(path, ref="HEAD"):
    return git(path, "rev-parse", "--verify", ref).strip().decode("ascii")


@dataclass(frozen=True)
class Patch:
    base: str
    tree: str
    digest: bytes
    data: bytes


def export(path, base):
    # The synthetic author has already staged every intended file.
    data = git(path, "diff", "--cached", "--binary", "--full-index",
               "--no-ext-diff", "--no-textconv", base, "--")
    return Patch(base, git(path, "write-tree").strip().decode(), sha256(data).digest(), data)


def materialize(path, patch):
    # Only for the fixture's trusted manifests and fresh disposable clones.
    if oid(path) != patch.base or git(path, "status", "--porcelain=v1", "-z"):
        raise ValueError("destination drift")
    if sha256(patch.data).digest() != patch.digest:
        raise ValueError("corrupt patch")
    git(path, "apply", "--index", "--check", "-", data=patch.data)
    git(path, "apply", "--index", "-", data=patch.data)
    if git(path, "write-tree").strip().decode() != patch.tree:
        raise ValueError("unexpected tree")


class Worktrees(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.repo = self.root / "user"
        git(self.root, "init", "-b", "main", "user")
        (self.repo / "code.txt").write_text("base\n")
        (self.repo / "user.txt").write_text("committed\n")
        git(self.repo, "add", "--", "code.txt", "user.txt")
        git(self.repo, "commit", "-m", "base")
        self.base = oid(self.repo)
        self.box = self.root / "box"
        git(self.root, "clone", "--no-local", str(self.repo), "box")
        (self.repo / "user.txt").write_text("staged\n")
        git(self.repo, "add", "--", "user.txt")
        (self.repo / "user.txt").write_text("working\n")
        (self.repo / "notes").write_text("private\n")
        self.before = self.user_state()
        self.a, self.b = self.root / "a", self.root / "b"
        git(self.repo, "worktree", "add", "-b", "kaji/T1/A1", str(self.a), self.base)
        git(self.repo, "worktree", "add", "--detach", str(self.b), self.base)

    def user_state(self):
        return (oid(self.repo), git(self.repo, "symbolic-ref", "HEAD"),
                git(self.repo, "write-tree"), git(self.repo, "diff", "--binary"),
                git(self.repo, "status", "--porcelain=v1", "-z"),
                (self.repo / "notes").read_bytes())

    def tearDown(self):
        self.assertEqual(self.user_state(), self.before)

    def edit(self, path, name, content):
        (path / name).write_bytes(content)
        git(path, "add", "--", name)
        patch = export(path, self.base)
        git(path, "commit", "-m", "candidate")
        return patch

    def test_parallel_candidates_merge_in_fresh_tree(self):
        left = self.edit(self.a, "code.txt", b"fixed\n")
        self.assertEqual((self.b / "code.txt").read_bytes(), b"base\n")
        self.assertEqual((self.a / "user.txt").read_bytes(), b"committed\n")
        self.assertFalse((self.b / "notes").exists())
        right = self.edit(self.b, "test file", b"assert fixed\n")
        tree = git(self.repo, "merge-tree", "--write-tree", oid(self.a), oid(self.b)).strip().decode()
        self.assertNotIn(tree, (left.tree, right.tree))
        self.assertEqual(git(self.repo, "show", tree + ":code.txt"), b"fixed\n")
        self.assertEqual(git(self.repo, "show", tree + ":test file"), b"assert fixed\n")

    def test_conflict_does_not_touch_user_index(self):
        self.edit(self.a, "code.txt", b"first\n")
        self.edit(self.b, "code.txt", b"second\n")
        report = git(self.repo, "merge-tree", "--write-tree", oid(self.a), oid(self.b), status=1)
        self.assertIn(b"code.txt", report)
        self.assertEqual(oid(self.repo), self.base)

    def test_binary_patch_crosses_independent_object_stores(self):
        data = b"\0\xff" * 512
        patch = self.edit(self.a, "new file.bin", data)
        materialize(self.box, patch)
        self.assertEqual((self.box / "new file.bin").read_bytes(), data)
        self.assertEqual(oid(self.box), self.base)

    def test_drift_and_corruption_block_import(self):
        patch = self.edit(self.a, "code.txt", b"change\n")
        with self.assertRaisesRegex(ValueError, "corrupt"):
            materialize(self.box, replace(patch, data=patch.data + b"x"))
        (self.box / "code.txt").write_text("other work\n")
        with self.assertRaisesRegex(ValueError, "drift"):
            materialize(self.box, patch)
        self.assertEqual((self.box / "code.txt").read_text(), "other work\n")

    def test_stale_target_cannot_overwrite_winner(self):
        target = "refs/heads/kaji/integration"
        git(self.repo, "update-ref", target, self.base)
        self.edit(self.a, "code.txt", b"winner\n")
        self.edit(self.b, "code.txt", b"late\n")
        git(self.repo, "update-ref", target, oid(self.a), self.base)
        with self.assertRaises(AssertionError):
            git(self.repo, "update-ref", target, oid(self.b), self.base)
        self.assertEqual(oid(self.repo, target), oid(self.a))

    def test_git_refuses_dirty_worktree_cleanup(self):
        (self.b / "unsaved").write_text("keep me\n")
        with self.assertRaises(AssertionError):
            git(self.repo, "worktree", "remove", str(self.b))
        self.assertTrue((self.b / "unsaved").exists())


if __name__ == "__main__":
    unittest.main()
