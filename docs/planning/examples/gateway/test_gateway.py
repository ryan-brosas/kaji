import unittest
from gateway import Gateway


class GatewayTests(unittest.TestCase):
    def setUp(self):
        self.host = Gateway()

    def start(self, key="r1"):
        return self.host.submit("start", key, "review", "P1")

    def test_receipt_and_double_start(self):
        a = self.start()
        self.assertEqual(a, self.start())
        with self.assertRaisesRegex(ValueError, "already"):
            self.start("r2")
        self.assertEqual(len(self.host.runs), 1)

    def test_changed_request(self):
        self.host.submit("ask", "q1", "scout", "P1")
        with self.assertRaisesRegex(ValueError, "conflict"):
            self.start("q1")
        self.assertFalse(self.host.runs)

    def test_patch_change(self):
        original = self.start()
        self.host.patch = "P2"
        self.assertEqual(original, self.start())
        with self.assertRaisesRegex(ValueError, "stale"):
            self.start("new")

    def test_revocation_blocks_receipt_and_reads(self):
        self.start()
        self.host.active = False
        for call in (self.start, lambda: self.host.read_evidence("R9"),
                     lambda: self.host.status("W1")):
            with self.assertRaises(PermissionError):
                call()

    def test_hint_is_not_approval(self):
        self.start()
        self.host.observe("e7", "turn_stopped")
        self.host.observe("e7", "turn_stopped")
        self.assertEqual(len(self.host.observations), 1)
        self.assertEqual(self.host.status("W1")["state"], "queued")
        with self.assertRaises(ValueError):
            self.host.observe("e8", "approve")

    def test_scope_and_recipient(self):
        with self.assertRaises(PermissionError):
            self.host.read_evidence("private")
        with self.assertRaises(PermissionError):
            self.host.submit("ask", "q1", "operator", "P1")
        self.assertFalse(self.host.mail)


if __name__ == "__main__":
    unittest.main()
