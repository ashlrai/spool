import json
from pathlib import Path
import subprocess
import sys
import unittest

PROGRAM = Path(__file__).resolve().parent / "cloud_region_placement.py"
REGIONS = [{"id": "eu", "transfer_cost_per_gb": 0.05, "latency_ms": 30},
           {"id": "uk", "transfer_cost_per_gb": 0.02, "latency_ms": 40},
           {"id": "us", "transfer_cost_per_gb": 0.0, "latency_ms": 10}]


def job(name="j", allowed=("eu", "uk"), preferred="eu"):
    return {"id": name, "user_id": "u", "allowed_regions": list(allowed),
            "preferred_region": preferred, "data_gb": 2}


def worker(name, region, slots=1, healthy=True, owner=None):
    return {"id": name, "region": region, "slots": slots, "healthy": healthy,
            "owner_user_id": owner}


def run(text):
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(PROGRAM)], input=text,
                          capture_output=True, encoding="utf-8", timeout=30)


def place(jobs, workers):
    done = run(json.dumps({"jobs": jobs, "workers": workers, "regions": REGIONS}))
    assert done.returncode == 0, done.stderr
    return json.loads(done.stdout)


def chosen(report):
    return [row["worker_id"] for row in report["assignments"]]


class CloudRegionPlacement(unittest.TestCase):
    def test_a_healthy_worker_in_the_preferred_region_is_first(self):
        report = place([job()], [worker("a", "uk"), worker("b", "eu"),
                                 worker("c", "eu", healthy=False, slots=9)])
        self.assertEqual(report["assignments"], [
            {"job_id": "j", "worker_id": "b", "region": "eu", "transfer_cost": 0.1}])
        self.assertEqual(chosen(place([job(preferred=None)],
                                      [worker("a", "eu"), worker("b", "uk")])), ["b"])

    def test_a_cheaper_worker_in_a_disallowed_region_is_never_chosen(self):
        report = place([job()], [worker("cheap", "us"), worker("a", "uk")])
        self.assertEqual(chosen(report), ["a"])
        self.assertEqual(place([job()], [worker("cheap", "us")])["unassigned"],
                         [{"job_id": "j", "reason": "no allowed region"}])

    def test_another_customers_worker_is_never_chosen(self):
        workers = [worker("theirs", "eu", owner="v"), worker("mine", "uk", owner="u")]
        self.assertEqual(chosen(place([job()], workers)), ["mine"])

    def test_slots_are_used_up_in_input_order(self):
        report = place([job("1"), job("2"), job("3"), job("4")],
                       [worker("a", "eu"), worker("b", "eu", slots=2)])
        self.assertEqual(chosen(report), ["b", "a", "b"])
        self.assertEqual(report["unassigned"], [{"job_id": "4", "reason": "no available slot"}])
        self.assertEqual(place([job()], [worker("a", "eu", healthy=False)])["unassigned"],
                         [{"job_id": "j", "reason": "no healthy worker"}])

    def test_malformed_input_exits_2_with_nothing_on_stdout(self):
        good = {"jobs": [job()], "workers": [worker("a", "eu")], "regions": REGIONS}
        bad = ["", "[]", "{}", "[" * 100000]
        bad += [json.dumps({**good, **change}) for change in (
            {"jobs": {}}, {"jobs": [job(), job()]}, {"jobs": [job("\ud800")]},
            {"jobs": [{**job(), "data_gb": 10 ** 400}]},
            {"jobs": [{**job(), "allowed_regions": "eu"}]},
            {"workers": [worker("a", "mars")]}, {"workers": [worker("a", "eu", slots=-1)]},
            {"regions": [{**REGIONS[0], "latency_ms": float("nan")}]})]
        for text in bad:
            with self.subTest(text=text[:80]):
                done = run(text)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertTrue(done.stderr.startswith("cloud region placement:"), done.stderr)


if __name__ == "__main__":
    unittest.main()
