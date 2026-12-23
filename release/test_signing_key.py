"""The command that makes the signing key. GitHub is made up, and no key leaves the test."""

import contextlib
import hashlib
import io
import json
from pathlib import Path
import re
import ssl
import subprocess
import sys
import unittest
from unittest.mock import patch

import signing_key

OPENSSL = Path("/usr/bin/openssl")
ROUTE = f"repos/{signing_key.REPO}/environments/{signing_key.ENVIRONMENT}"
MAIN = [{"name": "main", "type": "branch"}]
CHOSEN = {"protected_branches": False, "custom_branch_policies": True}
KEY = "-----BEGIN PRIVATE KEY-----\nmade up\n-----END PRIVATE KEY-----\n" + ssl.DER_cert_to_PEM_cert(b"made up")


class GitHub:
    """What the command may ask of GitHub, and what it changed there."""

    def __init__(self, policy=None, open_to=(), rules=(), kept=(), exists=True):
        self.policy, self.open_to, self.rules, self.kept, self.exists = policy, list(open_to), rules, kept, exists
        self.changes = []

    def __call__(self, *argv, text=None):
        if argv[:2] == ("/usr/bin/openssl", "req"):
            return KEY
        if argv[:2] == ("gh", "secret"):
            assert argv[3:] == {"list": ("--env", "signing", "--repo", signing_key.REPO, "--json", "name"),
                                "set": (signing_key.SECRET, "--env", "signing", "--repo", signing_key.REPO)}[argv[2]]
            if argv[2] == "list":
                return json.dumps([{"name": name} for name in self.kept])
            self.changes.append(("secret", text))
            return ""
        method, route = argv[3:5]
        assert argv[:3] == ("gh", "api", "--method")
        if method != "GET":
            self.changes.append((method, route, json.loads(text)))
            if method == "POST":
                self.open_to.append(json.loads(text))
            return "{}"
        if route.endswith("/deployment-branch-policies"):
            return json.dumps({"branch_policies": self.open_to})
        found = {"name": "signing", "deployment_branch_policy": self.policy, "protection_rules": self.rules}
        return json.dumps({"environments": [{"name": "other"}] + [found] * self.exists})


class SigningKeyTests(unittest.TestCase):
    def start(self, github, *args, terminal=True):
        with patch.object(signing_key, "run", github), patch.object(sys, "argv", ["signing_key.py", *args]), \
                patch.object(sys, "stdin") as stdin, contextlib.redirect_stdout(io.StringIO()) as said:
            stdin.isatty.return_value = terminal
            signing_key.main()
        return said.getvalue()

    def test_only_main_can_use_the_key_before_there_is_one(self):
        close = [("PUT", ROUTE, {"deployment_branch_policy": CHOSEN}),
                 ("POST", ROUTE + "/deployment-branch-policies", MAIN[0])]
        for state, changes in (
            (dict(exists=False), close), ({}, close),
            # An earlier run ended between the two steps.
            (dict(policy=CHOSEN), close[1:]),
            (dict(policy=CHOSEN, open_to=MAIN, rules=[{"type": "branch_policy"}]), []),
        ):
            with self.subTest(state=state):
                github = GitHub(**state)
                said = self.start(github)
                self.assertEqual(github.changes, [*changes, ("secret", KEY)])
                self.assertIn(hashlib.sha1(b"made up").hexdigest(), said)
                self.assertNotIn("PRIVATE", said)

    def test_rules_that_somebody_else_made_stay_and_stop_it(self):
        for state in (
            dict(rules=[{"type": "wait_timer", "wait_timer": 30}]),
            dict(policy={"protected_branches": True, "custom_branch_policies": False}),
            dict(policy=CHOSEN, open_to=[*MAIN, {"name": "*", "type": "branch"}]),
            dict(policy=CHOSEN, open_to=[{"name": "main", "type": "tag"}]),
        ):
            with self.subTest(state=state):
                github = GitHub(**state)
                with self.assertRaisesRegex(signing_key.Stopped, "let only the branch main use it"):
                    self.start(github)
                self.assertEqual(github.changes, [])

    def test_a_key_is_replaced_only_when_asked(self):
        state = dict(policy=CHOSEN, open_to=MAIN, kept=["APPLE_API_KEY", signing_key.SECRET])
        github = GitHub(**state)
        with self.assertRaisesRegex(signing_key.Stopped, "--replace"):
            self.start(github)
        self.assertEqual(github.changes, [])
        self.start(github, "--replace")
        self.assertEqual(github.changes, [("secret", KEY)])

    def test_no_agent_makes_it(self):
        github = GitHub()
        with self.assertRaisesRegex(signing_key.Stopped, "Run this yourself"):
            self.start(github, "--replace", terminal=False)
        self.assertEqual(github.changes, [])

    def test_a_command_that_fails_says_why(self):
        with self.assertRaisesRegex(signing_key.Stopped, "no such place"):
            signing_key.run(sys.executable, "-c", "import sys; sys.exit('no such place')")
        with self.assertRaisesRegex(signing_key.Stopped, "could not start"):
            signing_key.run("spool-has-no-such-program", "x")

    @unittest.skipUnless(OPENSSL.exists(), "Only Macs need a key, and this computer has no OpenSSL to make one.")
    def test_the_certificate_signs_code_and_nothing_else_for_a_long_time(self):
        pem = signing_key.make()
        self.assertEqual(re.findall("BEGIN (.+?)-", pem), ["PRIVATE KEY", "CERTIFICATE"])
        said = subprocess.run([OPENSSL, "x509", "-noout", "-text", "-fingerprint", "-sha1"], input=pem, check=True,
                              stdout=subprocess.PIPE, encoding="utf-8").stdout
        self.assertEqual(said.split("ingerprint=")[1].strip().replace(":", "").lower(), signing_key.fingerprint(pem))
        for part in ("CA:FALSE", "Code Signing", "Digital Signature"):
            self.assertIn(part, said)
        self.assertEqual(said.count("critical"), 3)
        begins, ends = (ssl.cert_time_to_seconds(re.search(rf"Not {when}\s*: (.+)", said)[1])
                        for when in ("Before", "After"))
        self.assertEqual((ends - begins) // 86400, signing_key.DAYS)


if __name__ == "__main__":
    unittest.main()
