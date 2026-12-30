import json
import subprocess
import sys
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("web_session_overview.py")


def run(text):
    return subprocess.run(
        [sys.executable, "-I", "-S", str(SCRIPT)],
        input=text, capture_output=True, text=True, timeout=30)


def session(name, user="ana", last=900, **more):
    return {"id": f"planted-id-{name}", "user_id": user, "kind": "web", "label": name,
            "created_at": 100, "last_used_at": last, "expires_at": 2000, "revoked_at": None, **more}


def request(*sessions, **more):
    return {"now": 1000, "user_id": "ana", "current_session_id": "planted-id-laptop",
            "sessions": list(sessions), **more}


class WebSessionOverview(unittest.TestCase):
    def overview(self, *sessions):
        done = run(json.dumps(request(*sessions)))
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return done.stdout, json.loads(done.stdout)

    def test_own_sessions_are_listed_latest_first_and_the_current_one_marked(self):
        _, result = self.overview(
            session("laptop", last=500), session("phone", last=900, kind="device"),
            session("theirs", user="ben", last=999))
        self.assertEqual([(s["label"], s["kind"], s["current"]) for s in result["sessions"]],
                         [("phone", "device", False), ("laptop", "web", True)])
        self.assertEqual((result["expired"], result["revoked"]), (0, 0))

    def test_another_users_sessions_never_appear_nor_count(self):
        out, result = self.overview(
            session("theirs", user="ben"), session("old", user="ben", expires_at=1),
            session("gone", user="ben", revoked_at=5))
        self.assertEqual(result, {"sessions": [], "expired": 0, "revoked": 0})
        self.assertNotIn("theirs", out)

    def test_expired_and_revoked_sessions_are_only_counted(self):
        out, result = self.overview(
            session("ended", expires_at=1000), session("out", revoked_at=950),
            session("both", expires_at=1, revoked_at=1))
        self.assertEqual(result, {"sessions": [], "expired": 1, "revoked": 2})
        self.assertNotIn("ended", out)

    def test_no_id_hash_token_or_unknown_field_comes_out(self):
        out, result = self.overview(session(
            "laptop", session_hash="planted-hash", token="planted-token", extra="planted-extra"))
        self.assertNotIn("planted", out)
        row = result["sessions"][0]
        self.assertEqual(set(row), {"ref", "kind", "label", "created_at", "last_used_at",
                                    "expires_at", "current"})
        self.assertRegex(row["ref"], r"^[0-9a-f]{64}$")
        # The same session keeps its reference, so it can be chosen to sign out.
        self.assertEqual(self.overview(session("laptop", last=901))[1]["sessions"][0]["ref"], row["ref"])

    def test_malformed_input_writes_nothing_and_quotes_nothing(self):
        bad = ["", "planted", "[]", "{}", "[" * 100_000,
               json.dumps(request(now="planted")), json.dumps(request(now=True)),
               json.dumps(request(current_session_id=None)),
               json.dumps(request(session("a", kind="planted"))),
               json.dumps(request(session("a", revoked_at="planted"))),
               json.dumps(request(session("a"), session("a"))),
               json.dumps(request({"id": "planted"}))]
        for text in bad:
            done = run(text)
            self.assertEqual((done.returncode, done.stdout), (2, ""), text[:60])
            self.assertIn("web_session_overview:", done.stderr)
            self.assertNotIn("planted", done.stderr)


if __name__ == "__main__":
    unittest.main()
