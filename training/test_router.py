import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import router


def record(action, passed, cost, **fields):
    row = {"task": "a", "family": "capacity", "goal": "Pack free machine slots efficiently",
           "action": action, "verified": passed, "units": cost, "split": "train"}
    row.update(fields)
    return row


def encode(*rows):
    return "\n".join(json.dumps(row) for row in rows).encode()


SOLO = record("solo", True, 1)
PAIR = record("pair", True, 2)


class Examples(unittest.TestCase):
    def test_cheapest_verified_and_unresolved(self):
        rows = encode(SOLO, PAIR,
                      record("solo", False, 1, task="b"), record("pair", True, 3, task="b"),
                      record("solo", False, 1, task="c"), record("pair", False, 2, task="c"))
        examples, skipped, labels = router.examples(rows)
        self.assertEqual([answer for _, answer in examples], ["solo", "pair"])
        self.assertEqual(skipped, 1)
        self.assertEqual(labels, ["pair", "solo"])

    def test_tie_break_and_additional_choices(self):
        rows = [SOLO, record("pair", True, 1), record("remote", True, 3)]
        examples, _, labels = router.examples(encode(*reversed(rows)))
        self.assertEqual(examples[0][1], "solo")
        self.assertEqual(labels, ["pair", "remote", "solo"])
        self.assertEqual(router.examples(encode(*rows)), router.examples(encode(*reversed(rows))))

    def test_unusable_data(self):
        for override in [{"split": "test"}, {"goal": "different"}, {"family": "other"},
                         {"action": "sh -c command"}, {"units": -1}, {"units": True},
                         {"verified": "false"}, {"unexpected": True}]:
            with self.subTest(override=override), self.assertRaises(ValueError):
                router.examples(encode(SOLO, PAIR | override))
        for data in [b"", encode(SOLO), encode(SOLO, PAIR, SOLO),
                     encode(SOLO, PAIR, SOLO | {"task": "b"}),
                     encode(record("solo", False, 1), record("pair", False, 2)),
                     encode(SOLO, PAIR).replace(b'"split":', b'"split": "test", "split":')]:
            with self.subTest(data=data), self.assertRaises(ValueError):
                router.examples(data)

    def test_no_extra_mission_fields(self):
        for bad in [b'{}', b'{"family":"a","goal":"b","argv":["x"]}', b'null',
                    b'{"family":"a","goal":"","goal":"b"}', b'x' * 131073]:
            with self.subTest(mission=bad[:50]), self.assertRaises(ValueError):
                router.predict(Path("unused"), bad)


@unittest.skipUnless((router.CACHE / "model.safetensors").exists(), "Run router.py fetch first")
class OfflineModel(unittest.TestCase):
    def test_local_train_freeze_reload(self):
        with TemporaryDirectory() as work, patch("socket.socket.connect", side_effect=AssertionError):
            root = Path(work)
            data = root / "train.jsonl"
            model = root / "model"
            other = {"task": "b", "family": "handoff", "goal": "Summarize the latest messages"}
            data.write_bytes(encode(SOLO, PAIR, record("solo", False, 1, **other), PAIR | other))
            manifest = router.train(data, model, 8)
            self.assertGreater(manifest["encoder_max_change"], 0)
            self.assertEqual(manifest["targets"], {"solo": 1, "pair": 1})
            with self.assertRaises(ValueError):
                router.train(data, model, 1)
            for sample, label in [(SOLO, "solo"), (other, "pair")]:
                raw = json.dumps({k: sample[k] for k in ("family", "goal")}).encode()
                result = router.predict(model, raw, manifest["manifest_sha256"])
                self.assertEqual(result, {"action": label})
            with self.assertRaises(ValueError):
                router.predict(model, raw, "0" * 64)
            self.assertEqual(router.digest(model / "model.safetensors"), manifest["weights_sha256"])
            with (model / "model.safetensors").open("ab") as out:
                out.write(b"x")
            with self.assertRaises(ValueError):
                router.predict(model, raw)


if __name__ == "__main__":
    unittest.main()
