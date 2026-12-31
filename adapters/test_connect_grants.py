"""Connect, replace, list and revoke grants without keeping a token."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("connect_grants.py")
TOKEN = "tok_secret_value_never_echo"
OTHER = "tok_secret_value_rotated_once"
USER = "usr_1"


def digest(secret):
    return hashlib.sha256(secret.encode("utf-8")).hexdigest()


class ConnectGrantsTests(unittest.TestCase):
    def invoke(self, payload):
        raw = payload if isinstance(payload, bytes) else json.dumps(payload).encode()
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(
                [sys.executable, "-I", "-S", "-B", str(SCRIPT)],
                cwd=folder, input=raw, capture_output=True, timeout=10,
            )
            self.assertEqual(list(Path(folder).iterdir()), [])
            return result

    def ok(self, payload):
        result = self.invoke(payload)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertNotIn(TOKEN.encode(), result.stdout)
        self.assertNotIn(OTHER.encode(), result.stdout)
        self.assertNotIn(TOKEN.encode(), result.stderr)
        return json.loads(result.stdout)

    def refused(self, payload):
        result = self.invoke(payload)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertTrue(result.stderr)
        self.assertNotIn(TOKEN.encode(), result.stderr)
        self.assertNotIn(TOKEN.encode(), result.stdout)
        self.assertNotIn(b"Traceback", result.stderr)
        return result

    def connect(self, grants=None, **extra):
        body = dict(user=USER, action="connect", grants=grants or [],
                    provider="claude", kind="claude", account="work",
                    scopes=["usage"], token=TOKEN)
        body.update(extra)
        return body

    def test_connected_token_never_appears_in_output(self):
        answer = self.ok(self.connect())
        grant = answer["grant"]
        self.assertEqual(grant["fingerprint"], digest(TOKEN))
        self.assertEqual(grant["provider"], "claude")
        self.assertEqual(grant["kind"], "claude")
        self.assertEqual(grant["scopes"], ["usage"])
        self.assertNotIn("token", grant)
        self.assertFalse(answer["replaced"])
        listed = self.ok(dict(user=USER, action="list", grants=answer["grants"],
                              caller="dashboard"))
        text = json.dumps(listed)
        self.assertNotIn(TOKEN, text)
        self.assertNotIn("fingerprint", text)
        self.assertNotIn("token", text)

    def test_oauth_result_is_fingerprinted_and_not_kept(self):
        answer = self.ok(self.connect(token=None, oauth={"access_token": TOKEN, "token_type": "bearer"}))
        self.assertEqual(answer["grant"]["fingerprint"], digest(TOKEN))
        self.assertNotIn("oauth", json.dumps(answer))

    def test_reconnect_replaces_the_grant(self):
        first = self.ok(self.connect())
        second = self.ok(self.connect(grants=first["grants"], token=OTHER, scopes=["usage", "models"]))
        self.assertTrue(second["replaced"])
        self.assertEqual(len(second["grants"]), 1)
        self.assertEqual(second["grant"]["id"], first["grant"]["id"])
        self.assertEqual(second["grant"]["fingerprint"], digest(OTHER))
        self.assertEqual(second["grant"]["scopes"], ["usage", "models"])
        self.assertNotEqual(second["grant"]["fingerprint"], first["grant"]["fingerprint"])

    def test_revoke_removes_the_grant(self):
        connected = self.ok(self.connect())
        gone = self.ok(dict(user=USER, action="revoke", grants=connected["grants"],
                            id=connected["grant"]["id"]))
        self.assertEqual(gone["grants"], [])
        listed = self.ok(dict(user=USER, action="list", grants=gone["grants"]))
        self.assertEqual(listed["grants"], [])

    def test_unknown_grant_is_refused(self):
        connected = self.ok(self.connect())
        self.refused(dict(user=USER, action="revoke", grants=connected["grants"], id="gnt_missing"))
        self.refused(dict(user="usr_other", action="revoke", grants=connected["grants"],
                          id=connected["grant"]["id"]))

    def test_unknown_kind_is_refused(self):
        self.refused(self.connect(kind="openai"))
        self.refused(self.connect(kind=""))

    def test_malformed_input_exits_2_with_no_stdout(self):
        for raw in (b"{", b"not json", b"[]", TOKEN.encode(),
                    json.dumps(dict(user=USER, action="list")).encode()):
            with self.subTest(raw=raw):
                self.refused(raw)

    def test_list_keeps_fingerprints_unless_the_caller_is_the_dashboard(self):
        connected = self.ok(self.connect())
        full = self.ok(dict(user=USER, action="list", grants=connected["grants"]))
        self.assertEqual(full["grants"][0]["fingerprint"], digest(TOKEN))
        dash = self.ok(dict(user=USER, action="list", grants=connected["grants"],
                            caller="dashboard"))
        self.assertNotIn("fingerprint", dash["grants"][0])


if __name__ == "__main__":
    unittest.main()
