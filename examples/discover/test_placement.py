import json
from itertools import permutations, product
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import placement


EXAMPLES = json.loads(Path(__file__).with_name("placements.json").read_bytes())


class Placement(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve() / "suite"

    def test_fifo_and_two_different_forms_of_shared_capacity(self):
        self.assertEqual(placement.optimum([1, 1, 2], 0), (True, False, True))
        for name in ("alias", "shared"):
            _, pair, _ = placement.CASES[name]
            jobs = EXAMPLES[name]
            self.assertEqual(placement.head(jobs, pair), 2 if name == "alias" else 1)
            self.assertEqual(placement.after_head(jobs, pair), (True, True, False))
            self.assertEqual(placement.after_head(jobs, 0), (True,) * 3)
            self.assertEqual(placement.optimum(jobs, pair), (True,) * 3)

    def test_every_accepted_queue_has_an_independent_full_assignment(self):
        counts = {}
        for name, (full, shared, widths) in placement.CASES.items():
            counts[name] = 0
            # Permutations, with no skips, independently establish that a
            # full placement exists but cannot begin with the old choice.
            writers = [w for w in (1, 2, 4, 8) if full & w]
            legal = [
                order
                for order in permutations(writers, len(widths) + 1)
                if not shared or sum(order) & shared != shared
            ]
            for tail in product(range(1, full + 1), repeat=len(widths)):
                jobs = [full, *tail]
                try:
                    placement.validate(name, json.dumps(jobs).encode())
                except placement.InvalidExample:
                    continue
                counts[name] += 1
                feasible = {
                    order[0]
                    for order in legal
                    if all(w & mask for w, mask in zip(order, jobs))
                }
                self.assertTrue(feasible, jobs)
                self.assertNotIn(placement.head(jobs, shared), feasible)
                for i in range(1, len(jobs)):
                    reduced = jobs[:i] + jobs[i + 1 :]
                    self.assertTrue(all(placement.after_head(reduced, shared)))
                if shared:
                    self.assertTrue(all(placement.after_head(jobs, 0)))
        self.assertEqual(counts, {"overlap": 2, "alias": 2, "shared": 8, "chain": 18})

    def test_rejects_non_witnesses_and_unsafe_data(self):
        for data in (
            b"null",
            b"{}",
            b"[]",
            b"[7,3]",
            b"[7,3,3,3]",
            b"[3,3,3]",
            b"[7,0,3]",
            b"[7,8,3]",
            b"[7,-1,3]",
            b"[7,3,3.0]",
            b"[7,3,true]",
            b"[7,3,NaN]",
            b"[7,3,3]" + b" " * 122,
            b"[7,3,3]\xff",
            b"[7,3,3] []",
        ):
            with self.assertRaisesRegex(placement.InvalidExample, "shape"):
                placement.validate("overlap", data)
        for name, data, label in (
            ("alias", b"[15,1,3]", "peers"),
            ("shared", b"[15,3,12]", "peers"),
            ("chain", b"[15,3,3,6]", "peers"),
            ("chain", b"[15,3,5,9]", "choice"),
            ("overlap", b"[7,3,5]", "choice"),
        ):
            with self.assertRaisesRegex(placement.InvalidExample, label):
                placement.validate(name, data)

    def test_isolated_discovery_and_separate_team(self):
        team = ["r1", "r2", "w"]
        placement.prepare(self.root, ["solo"], team=team)
        with self.assertRaises(FileExistsError):
            placement.prepare(self.root, ["solo"])
        profile = json.loads((self.root / "profile.json").read_bytes())
        self.assertEqual((profile["budget"], profile["max_jobs"]), (9, 3))
        self.assertNotIn("chain-mission.json", profile["missions"])
        for file in [*profile["missions"], "chain-mission.json"]:
            mission = json.loads((self.root / file).read_bytes())
            (target,) = mission["files"]
            name = Path(target).stem
            self.assertEqual(mission["writable"], [target])
            self.assertEqual(mission["budget"], 3)
            self.assertEqual(mission["attempts"], 1 if name == "chain" else 3)
            self.assertEqual(mission["requires"], ["python"])
            expected = team if name == "chain" else ["solo"]
            self.assertEqual(mission["allow_resources"], expected)
            script = str(self.root / "placement.py")
            self.assertEqual(mission["verify_files"], [script])
            self.assertEqual(
                mission["verify"], ["python3", "-I", "-S", script, "--check", name]
            )

            def invoke():
                result = subprocess.run(
                    [sys.executable, *mission["verify"][1:]],
                    cwd=self.root,
                    capture_output=True,
                    timeout=5,
                )
                self.assertEqual(result.stderr, b"")
                return result.returncode, result.stdout

            path = self.root / target
            self.assertEqual(path.read_bytes(), b"[]\n")
            first = invoke()
            self.assertEqual(invoke(), first)
            self.assertEqual(first[0], 1)
            self.assertEqual(json.loads(first[1]), {"version": 1, "failed": ["shape"]})
            self.assertIn("shape", mission["verify_hints"])
            path.write_text("open('should-never-exist', 'w').close()")
            self.assertEqual(invoke(), first)
            self.assertFalse((self.root / "should-never-exist").exists())
            path.write_text(json.dumps(EXAMPLES[name]))
            self.assertEqual(invoke(), (0, b""))
            path.unlink()
            self.assertEqual(invoke(), (2, b""))

    def test_seeded_profile_includes_all_four_jobs_without_a_separate_team(self):
        for bad in ({"extra": []}, {"shared": [True]}, {"chain": [16]}):
            with self.assertRaises(ValueError):
                placement.prepare(self.root, ["worker"], seeds=bad)
        for resources, team in (([], None), (["a", "a"], None), (["a"], ["x", "y"])):
            with self.assertRaises(ValueError):
                placement.prepare(self.root, resources, team=team)
        placement.prepare(self.root, ["worker"], EXAMPLES)
        profile = json.loads((self.root / "profile.json").read_bytes())
        self.assertEqual((profile["budget"], profile["max_jobs"]), (12, 4))
        self.assertIn("chain-mission.json", profile["missions"])
        for name in EXAMPLES:
            placement.validate(name, (self.root / (name + ".json")).read_bytes())
