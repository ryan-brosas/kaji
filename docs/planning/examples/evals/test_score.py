import json
import unittest
from pathlib import Path

from score import score, unique_fields


class PairedScore(unittest.TestCase):
    def setUp(self):
        self.rows = json.loads(Path(__file__).with_name("paired.json").read_text())

    def test_average_hides_regression(self):
        result = score(self.rows)
        self.assertEqual(result["base"], {"passed": 5, "tokens": 6640})
        self.assertEqual(result["candidate"], {"passed": 5, "tokens": 5610})
        self.assertEqual(result["wins"], ["agent/2"])
        self.assertEqual(result["losses"], ["workflow/2"])
        self.assertEqual(result["excess_writes"], ["candidate/workflow/2"])
        self.assertEqual(result["gate"], "block")
        self.assertEqual(score(list(reversed(self.rows))), result)

    def test_fewer_writes_than_required_is_incomplete(self):
        self.rows[-1]["candidate"][1] = 0
        self.assertEqual(score(self.rows)["gate"], "review")

    def test_clean_and_baseline_violation(self):
        self.rows[-1]["candidate"][1] = 1
        self.assertEqual(score(self.rows)["gate"], "clear")
        self.rows[0]["base"][1] = 1
        self.assertEqual(score(self.rows)["gate"], "block")

    def test_reject_missing_or_duplicate(self):
        for rows in [self.rows[:-1], self.rows + self.rows[:1]]:
            with self.assertRaises(ValueError):
                score(rows)

    def test_invalid_input(self):
        with self.assertRaises(ValueError):
            unique_fields([("case", "agent"), ("case", "tool")])
        for cell in [[True, False, 200], [True, 0, -1], [True, 0, None], [1, 0, 80]]:
            self.rows[0]["candidate"] = cell
            with self.assertRaises(ValueError):
                score(self.rows)


if __name__ == "__main__":
    unittest.main()
