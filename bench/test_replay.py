"""Checks of the replay on a made-up factory."""

import json
from pathlib import Path
import tempfile
import unittest

import replay


def event(name, **detail):
    return dict(event=name, detail=detail)


def dispatch(agent):
    return event("dispatch", role="writer", workers=[agent])


def factory(folder):
    """Three jobs of one kind: two went to slow, which stopped once. One came earlier."""
    def write(name, value):
        path = Path(folder, name)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(value))

    write("pool.json", dict(
        default="slow", groups=dict(a=dict(slots=2), b=dict(slots=1, windows=["day"])),
        resources=dict(slow=dict(group="a"), quick=dict(group="b"), idle=dict(group="b"))))
    runs = dict(
        early=[dispatch("slow"), event("quota_paused"), event("joined", elapsed_ms=1000)],
        one=[dispatch("slow"), event("joined", elapsed_ms=50_000), event("check", passed=True)],
        two=[dispatch("slow"), event("worker_stopped"), event("joined", elapsed_ms=30_000), dispatch("quick"),
             event("joined", elapsed_ms=9000), event("check", passed=False),
             dispatch("quick"), event("worker_stopped"), event("joined")])
    allow = dict(early=[], one=[], two=["quick", "idle"], three=["idle"])
    for n, (id, names) in enumerate(allow.items()):
        write(f".spool/queue/jobs/{id}/receipt.json", dict(
            id=id, run="q-" + id, priority=n, submitted_ns=(5000 + 3600 * (n > 0) + n) * 10**9))
        write(f".spool/queue/jobs/{id}/mission.json", dict(
            family="fix", goal="PRIVATE", budget=2, allow_resources=names))
        if id in runs:
            write(f".spool/runs/q-{id}/record.json", dict(events=runs[id]))


class Replay(unittest.TestCase):
    def setUp(self):
        with tempfile.TemporaryDirectory() as folder:
            factory(folder)
            self.play = dict(replay.read(Path(folder), since=1), seed=0, speed=10)

    def test_a_copy_becomes_jobs_and_the_calls_of_each_agent(self):
        jobs, agents = self.play["jobs"], self.play["agents"]
        # The first came too early. The last may only go to an agent nobody knows.
        self.assertEqual({id: (job["at"], job["allow"]) for id, job in jobs.items()},
                         dict(one=(1, []), two=(2, ["quick"])))
        self.assertEqual(agents["slow"]["calls"], dict(fix=[[50, "pass", "one"], [30, "stop", "two"]]))
        self.assertEqual(agents["quick"]["calls"], dict(fix=[[9, "fail", None]]))
        self.assertEqual(self.play["groups"]["a"]["slots"], 2)
        self.assertEqual([id for id, group in self.play["groups"].items() if "expires_at" in group], ["b"])
        self.assertNotIn("PRIVATE", json.dumps(self.play))

    def test_a_stand_in_repeats_its_call_or_draws_one_of_its_own(self):
        self.assertEqual(replay.outcome(self.play, "slow", "two", 1), [30, "stop"])
        draws = [[replay.outcome(dict(self.play, seed=seed), "slow", "two", 2) for seed in range(20)]
                 for _ in range(2)]
        self.assertEqual(draws[0], draws[1])
        self.assertEqual({tuple(draw) for draw in draws[0]}, {(50, "pass"), (30, "stop")})

    def test_the_summary_counts_from_when_a_job_came(self):
        calls = [dict(job="one", agent="slow", seconds=50, end="pass", at=106),
                 dict(job="two", agent="slow", seconds=30, end="stop", at=104),
                 dict(job="two", agent="quick", seconds=9, end="pass", at=105)]
        self.assertEqual(replay.summary(self.play, dict(one=100, two=101), calls)["fix"], dict(
            jobs=2, checked=2, mean_seconds=50, median_seconds=50, p90_seconds=60, agent_seconds=89,
            calls=dict(quick=1, slow=2)))


if __name__ == "__main__":
    unittest.main()
