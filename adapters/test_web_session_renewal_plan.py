import json
import subprocess
import sys
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("web_session_renewal_plan.py")


def run(text):
    return subprocess.run(
        [sys.executable, "-I", "-S", str(SCRIPT)],
        input=text, capture_output=True, text=True, timeout=30)


def session(name, **more):
    return {"id": f"rec-{name}", "user_id": "planted-user", "created_at": 100,
            "last_activity_at": 900, "expires_at": 2000, "revoked": False, **more}


def request(*ids, sessions=(), **more):
    return {"now": 1000, "idle_timeout": 600, "absolute_lifetime": 5000,
            "min_renewal_interval": 60,
            "sessions": list(sessions), "requests": list(ids), **more}


class WebSessionRenewalPlan(unittest.TestCase):
    def plan(self, req):
        done = run(json.dumps(req))
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return done.stdout, json.loads(done.stdout)

    def test_active_session_renews_without_passing_its_absolute_lifetime(self):
        _, result = self.plan(request(
            "rec-web", sessions=[session("web", last_activity_at=940, expires_at=1100)],
            absolute_lifetime=1050))
        # now + idle_timeout would be 1600, but created_at + lifetime is 1150.
        self.assertEqual(result["decisions"], [
            {"id": "rec-web", "action": "renew",
             "last_activity_at": 1000, "expires_at": 1150}])

    def test_renewal_never_shortens_a_valid_expiry(self):
        _, result = self.plan(request(
            "rec-web", sessions=[session("web", expires_at=3000)]))
        self.assertEqual(result["decisions"][0]["expires_at"], 3000)

    def test_idle_expired_revoked_and_too_old_sessions_sign_out(self):
        _, result = self.plan(request(
            "rec-idle", "rec-ended", "rec-out", "rec-old",
            sessions=[
                session("idle", last_activity_at=400),
                session("ended", expires_at=1000, last_activity_at=999),
                session("out", revoked=True),
                session("old", created_at=0, last_activity_at=999, expires_at=5000),
            ], absolute_lifetime=1000))
        self.assertEqual([(d["id"], d["action"], d.get("reason")) for d in result["decisions"]],
                         [("rec-idle", "signed_out", "idle"),
                          ("rec-ended", "signed_out", "expired"),
                          ("rec-out", "signed_out", "revoked"),
                          ("rec-old", "signed_out", "absolute")])

    def test_a_request_soon_after_the_last_write_needs_no_write(self):
        _, result = self.plan(request(
            "rec-web", sessions=[session("web", last_activity_at=950)]))
        self.assertEqual(result["decisions"], [{"id": "rec-web", "action": "active"}])

    def test_unknown_and_repeated_requests_are_answered_once_each(self):
        one, result = self.plan(request(
            "rec-web", "rec-gone", "rec-web", sessions=[session("web")]))
        self.assertEqual([d["id"] for d in result["decisions"]], ["rec-web", "rec-gone"])
        self.assertEqual(result["decisions"][1],
                         {"id": "rec-gone", "action": "signed_out", "reason": "missing"})
        two = run(json.dumps(request("rec-web", "rec-gone", "rec-web",
                                     sessions=[session("web")])))
        self.assertEqual(one, two.stdout)

    def test_only_the_record_id_comes_out(self):
        out, _ = self.plan(request("rec-web", sessions=[session(
            "web", session_hash="planted-hash", token="planted-token",
            cookie="planted-cookie")]))
        self.assertNotIn("planted", out)

    def test_malformed_input_writes_nothing_and_quotes_nothing(self):
        bad = ["", "planted", "[]", "{}", "[" * 100_000, "NaN",
               json.dumps(request(now="planted")),
               json.dumps(request(now=True)),
               json.dumps(request(idle_timeout=-1)),
               json.dumps(request(requests="rec-a")),
               json.dumps(request(5)),
               json.dumps(request("rec-a", sessions=[{"id": "planted"}])),
               json.dumps(request("rec-a", sessions=[session("a", revoked="yes")])),
               json.dumps(request("rec-a", sessions=[session("a", last_activity_at="x")])),
               json.dumps(request("rec-a", sessions=[session("a"), session("a")])),
               '{"now": 1, "now": 2}']
        for text in bad:
            done = run(text)
            self.assertEqual((done.returncode, done.stdout), (2, ""), text[:60])
            self.assertIn("web_session_renewal_plan:", done.stderr)
            self.assertNotIn("planted", done.stderr)


if __name__ == "__main__":
    unittest.main()
