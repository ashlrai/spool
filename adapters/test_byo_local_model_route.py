import json
from pathlib import Path
import subprocess
import sys
import unittest

PROGRAM = Path(__file__).resolve().parent / "byo_local_model_route.py"


def job(name="j", **more):
    return {"id": name, "user_id": "u", "kind": "routine", "context_tokens": 100,
            "capabilities": ["code"], "locations": ["local"], **more}


def model(name="m", host="h", **more):
    return {"id": name, "user_id": "u", "slots": 1, "context_tokens": 200,
            "capabilities": ["code"], "memory_mb": 50, "loaded": False, "host_id": host, **more}


def host(name="h", free=100, online=True):
    return {"id": name, "free_memory_mb": free, "online": online}


def request(jobs=None, models=None, hosts=None):
    return {"user_id": "u", "jobs": [job()] if jobs is None else jobs,
            "models": [model()] if models is None else models,
            "hosts": [host()] if hosts is None else hosts}


def run(text):
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(PROGRAM)], input=text,
                          capture_output=True, encoding="utf-8", timeout=30)


def route(**kwargs):
    done = run(json.dumps(request(**kwargs)))
    assert done.returncode == 0, done.stderr
    return json.loads(done.stdout)


def reasons(**kwargs):
    return [row["reason"] for row in route(**kwargs)["unassigned"]]


class ByoLocalModelRoute(unittest.TestCase):
    def test_a_routine_job_goes_to_the_customers_model_at_no_spool_charge(self):
        report = route(models=[model("a", capabilities=[]), model("b"), model("c", slots=2)])
        self.assertEqual(report["assignments"], [{
            "job_id": "j", "model_id": "c", "host_id": "h", "compute": "customer_owned",
            "spool_compute_charge": 0}])

    def test_planning_and_elsewhere_jobs_stay_for_the_ordinary_router(self):
        jobs = [job("1", kind="planning"), job("2", locations=["cloud"])]
        self.assertEqual(reasons(jobs=jobs), ["not routine", "local not allowed"])

    def test_another_users_model_and_job_are_left_out(self):
        theirs = model("x", "other", user_id="v", slots=9)
        hosts = [host(), host("other")]
        self.assertEqual(reasons(models=[theirs], hosts=hosts), ["no compatible model"])
        report = route(jobs=[job(), job("z", user_id="v")], models=[theirs, model()], hosts=hosts)
        self.assertEqual([row["model_id"] for row in report["assignments"]], ["m"])
        self.assertEqual(report["unassigned"], [])

    def test_context_memory_slots_and_offline_hosts_prevent_it(self):
        self.assertEqual(reasons(jobs=[job(context_tokens=201)]), ["no compatible model"])
        self.assertEqual(reasons(hosts=[host(online=False)]), ["host offline"])
        self.assertEqual(reasons(hosts=[host(free=49)]), ["not enough host memory"])
        self.assertEqual(reasons(jobs=[job("1"), job("2")]), ["no free slot"])

    def test_host_memory_is_taken_once_for_each_active_model(self):
        jobs = [job("1"), job("2"), job("3")]
        report = route(jobs=jobs, models=[model("a", slots=2), model("b")],
                       hosts=[host(free=50)])
        self.assertEqual([row["model_id"] for row in report["assignments"]], ["a", "a"])
        self.assertEqual(report["unassigned"], [{"job_id": "3", "reason": "not enough host memory"}])
        self.assertEqual(reasons(models=[model(loaded=True)], hosts=[host(free=0)]), [])

    def test_malformed_input_exits_2_with_nothing_on_stdout(self):
        good = request()
        bad = ["", "[]", "{}", "[" * 100000]
        bad += [json.dumps({**good, **change}) for change in (
            {"user_id": " "}, {"jobs": {}}, {"jobs": [job(), job()]}, {"jobs": [job("\ud800")]},
            {"models": [model(host="none")]}, {"models": [model(slots=-1)]},
            {"models": [model(), model("n", user_id="v")]}, {"hosts": [host(free=1.5)]})]
        for text in bad:
            with self.subTest(text=text[:80]):
                done = run(text)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertTrue(done.stderr.startswith("byo local model route:"), done.stderr)


if __name__ == "__main__":
    unittest.main()
