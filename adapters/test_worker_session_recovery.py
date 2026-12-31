import json
import subprocess
import sys
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("worker_session_recovery.py")


def run(payload):
    return subprocess.run(
        [sys.executable, "-B", str(SCRIPT)],
        input=json.dumps(payload),
        capture_output=True,
        text=True,
    )


def session(issue=1317, state="exited", last_activity=90, branch="agent/1317", result=None):
    return {"issue": issue, "state": state, "last_activity": last_activity,
            "branch": branch, "result": result}


def issue(number=1317, state="open"):
    return {"number": number, "state": state}


def request(number=42, closes=1317, state="open", branch="agent/1317"):
    return {"number": number, "closes": closes, "state": state, "branch": branch}


def payload(now=100, retry_limit=2, sessions=(), pull_requests=(), issues=()):
    return {"now": now, "retry_limit": retry_limit, "sessions": list(sessions),
            "pull_requests": list(pull_requests), "issues": list(issues)}


WORK = {"finished": False, "uncommitted": True, "pushed": False}
PUSHED = {"finished": False, "uncommitted": False, "pushed": True}
DEAD = {"finished": False, "uncommitted": False, "pushed": False}


class WorkerSessionRecovery(unittest.TestCase):
    def plans(self, data):
        out = run(data)
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertEqual(out.stderr, "")
        return json.loads(out.stdout)["plans"]

    def test_an_exited_session_with_an_open_pr_continues_that_pr(self):
        plans = self.plans(payload(
            sessions=[session(result=DEAD)], pull_requests=[request()], issues=[issue()]))
        self.assertEqual(plans, [{"issue": 1317, "action": "continue",
                                  "pull_request": 42, "branch": "agent/1317"}])

    def test_a_merged_issue_is_done(self):
        plans = self.plans(payload(
            sessions=[session(result=DEAD)], pull_requests=[request(state="merged")],
            issues=[issue()]))
        self.assertEqual(plans, [{"issue": 1317, "action": "done", "pull_request": 42}])

    def test_uncommitted_work_is_preserved_by_resuming_the_same_working_copy(self):
        plans = self.plans(payload(sessions=[session(result=WORK)], issues=[issue()]))
        self.assertEqual(plans, [{"issue": 1317, "action": "resume", "branch": "agent/1317",
                                  "preserve": True, "idle_seconds": 10}])

    def test_pushed_work_is_preserved_the_same_way(self):
        plans = self.plans(payload(sessions=[session(result=PUSHED)], issues=[issue()]))
        self.assertEqual(plans[0]["action"], "resume")
        self.assertTrue(plans[0]["preserve"])

    def test_the_retry_limit_prevents_another_start(self):
        plans = self.plans(payload(
            sessions=[session(result=DEAD), session(result=DEAD, last_activity=80)],
            issues=[issue()]))
        self.assertEqual(plans, [{"issue": 1317, "action": "repair", "starts": 2,
                                  "reason": "retry limit reached"}])

    def test_no_work_under_the_limit_proposes_one_fresh_start(self):
        plans = self.plans(payload(sessions=[session(result=DEAD)], issues=[issue()]))
        self.assertEqual(plans, [{"issue": 1317, "action": "start", "attempt": 2}])

    def test_a_running_session_is_ignored(self):
        plans = self.plans(payload(sessions=[session(state="running")], issues=[issue()]))
        self.assertEqual(plans, [])

    def test_a_closed_issue_is_ignored(self):
        plans = self.plans(payload(
            sessions=[session(result=WORK)], issues=[issue(state="closed")]))
        self.assertEqual(plans, [])

    def test_a_finished_session_needs_no_recovery(self):
        plans = self.plans(payload(
            sessions=[session(result={"finished": True, "uncommitted": False, "pushed": True})],
            issues=[issue()]))
        self.assertEqual(plans, [])

    def test_malformed_input_exits_2_and_writes_no_stdout(self):
        out = subprocess.run(
            [sys.executable, "-B", str(SCRIPT)],
            input="not json",
            capture_output=True,
            text=True,
        )
        self.assertEqual(out.returncode, 2)
        self.assertEqual(out.stdout, "")
        self.assertTrue(out.stderr)

    def test_bad_shape_also_exits_2_and_writes_no_stdout(self):
        out = run({"now": "soon"})
        self.assertEqual(out.returncode, 2)
        self.assertEqual(out.stdout, "")
        self.assertTrue(out.stderr)


if __name__ == "__main__":
    unittest.main()
