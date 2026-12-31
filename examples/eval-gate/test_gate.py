import hashlib
import unittest

from gate import promote


def digest(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


TRAIN = [{"task_id": "train-1", "input_sha256": digest("training snapshot")}]


def pair(task_id, text, incumbent, challenger):
    return {"task_id": task_id, "input_sha256": digest(text),
            "incumbent": incumbent, "challenger": challenger}


REGRESSION = [
    pair("a", "input A", True, False),
    pair("b", "input B", False, True),
    pair("c", "input C", False, True),
]
LEAKED = REGRESSION + [pair("renamed-train", "training snapshot", False, True)]
WIN = [
    pair("a", "input A", True, True),
    pair("b", "input B", False, True),
    pair("c", "input C", False, False),
]


class EvaluationGate(unittest.TestCase):
    def test_baseline_lets_renamed_training_input_in(self):
        self.assertTrue(promote(TRAIN, LEAKED, "task-id"))
        with self.assertRaisesRegex(ValueError, "duplicate input snapshot"):
            promote(TRAIN, LEAKED, "digest")
        with self.assertRaisesRegex(ValueError, "duplicate input snapshot"):
            promote(TRAIN, LEAKED)

    def test_baseline_and_partial_fix_accept_regression(self):
        self.assertTrue(promote(TRAIN, REGRESSION, "task-id"))
        self.assertTrue(promote(TRAIN, REGRESSION, "digest"))
        self.assertFalse(promote(TRAIN, REGRESSION))

    def test_clean_improvement_is_not_always_rejected(self):
        self.assertTrue(promote(TRAIN, WIN))

    def test_tie_keeps_incumbent(self):
        tied = [pair("a", "input A", True, True), pair("b", "input B", False, False)]
        self.assertFalse(promote(TRAIN, tied))

    def test_repeated_holdout_snapshot_is_not_extra_evidence(self):
        with self.assertRaisesRegex(ValueError, "duplicate input snapshot"):
            promote(TRAIN, WIN + [pair("alias", "input B", False, True)])

    def test_invalid_data_fails_closed(self):
        for bad in ([], [dict(WIN[0], challenger="verified")],
                    [dict(WIN[0], input_sha256="bad")],
                    [dict(WIN[0], incumbent=None)], WIN + [WIN[0]]):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                promote(TRAIN, bad)


if __name__ == "__main__":
    unittest.main()
