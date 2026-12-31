"""The grant opens on its factory's runtime; everywhere else it is noise."""
import base64
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import cloud_grant as grant

# Made-up keys. The real key never enters a test, a repo or a log.
KEY = b"\x07" * 32
OTHER = b"\x09" * 32
ENV = {"SPOOL_CLOUD_KMS_KEY": base64.b64encode(KEY).decode()}
USER, GRANT_ID, SCOPE = "usr_rowan", "gr_0123456789abcdef01234567", "token"
SECRET = "sk-made-up-not-real"
HOSTS = ["API.Example.com", "model.example.org:8443"]
# Sealed by site/api/cloud/grants.mjs over the same envelope, to pin the format.
NODE_MADE = "AYYxgG2wWUwFAzcxIs+dwTo386Pils8si6cnBGnPdN21FMgOBYih2cVdt6sxN9cdO59NzFSuaEnOY+859lKZk1R8t/UiAa0dMN70tFuaznG98MLmwnuZRZXUhbcN/b3Qtv89PiZL15qX0ZbNrt46ZtXtjT7kBpW1PUWcJiqjnB4/6rdRKYtig8z7wd7K"
NODE_USER, NODE_ID, NODE_SCOPE = "usr_test", "gr_abc", "token"


class GrantTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)

    def roundtrip(self, secret=SECRET, hosts=HOSTS):
        ciphertext = grant.seal(KEY, USER, GRANT_ID, SCOPE, {"secret": secret, "hosts": hosts})
        return ciphertext, grant.unwrap(KEY, USER, GRANT_ID, SCOPE, ciphertext)

    def test_roundtrip(self):
        ciphertext, opened = self.roundtrip()
        self.assertEqual(opened, {"hosts": ["api.example.com", "model.example.org:8443"], "secret": SECRET})
        raw = base64.b64decode(ciphertext)
        self.assertEqual(raw[0], 1)
        # version + nonce + wrapped key + nonce + payload + tag
        self.assertEqual(len(raw), 1 + 12 + 48 + 12 + len(json.dumps(opened, sort_keys=True, separators=(",", ":"))) + 16)

    def test_ciphertext_is_useless_without_the_key(self):
        ciphertext, _ = self.roundtrip()
        raw = base64.b64decode(ciphertext)
        # No form of the secret is in the row.
        for form in (SECRET.encode(), SECRET.encode().hex().encode(), base64.b64encode(SECRET.encode())):
            self.assertNotIn(form, raw)
            self.assertNotIn(form.decode("latin-1"), ciphertext)
        # Wrong key, wrong user, wrong grant, wrong scope, any flipped byte.
        for bad in (
            lambda: grant.unwrap(OTHER, USER, GRANT_ID, SCOPE, ciphertext),
            lambda: grant.unwrap(KEY, "usr_other", GRANT_ID, SCOPE, ciphertext),
            lambda: grant.unwrap(KEY, USER, "gr_other", SCOPE, ciphertext),
            lambda: grant.unwrap(KEY, USER, GRANT_ID, "oauth", ciphertext),
            lambda: grant.unwrap(KEY, USER, GRANT_ID, SCOPE, ciphertext[:-4] + "AAAA"),
            lambda: grant.unwrap(KEY, USER, GRANT_ID, SCOPE, "!!!"),
        ):
            with self.assertRaises(grant.Invalid):
                bad()
        for at in (0, 30, 61, 80, len(raw) - 1):
            flipped = raw[:at] + bytes([raw[at] ^ 1]) + raw[at + 1 :]
            with self.assertRaises(grant.Invalid, msg=f"byte {at}"):
                grant.unwrap(KEY, USER, GRANT_ID, SCOPE, base64.b64encode(flipped).decode())
        # A new seal of the same grant shares nothing but the version byte.
        again = base64.b64decode(grant.seal(KEY, USER, GRANT_ID, SCOPE, {"secret": SECRET, "hosts": HOSTS}))
        self.assertNotEqual(again, raw)
        self.assertEqual(again[0], raw[0])

    def test_node_and_python_read_each_other(self):
        opened = grant.unwrap(KEY, NODE_USER, NODE_ID, NODE_SCOPE, NODE_MADE)
        self.assertEqual(opened, {"hosts": ["api.example.com"], "secret": "sk-node-999"})

    def test_kms_key_parsing(self):
        self.assertEqual(grant.kms_key(ENV), KEY)
        for bad in ({}, {"SPOOL_CLOUD_KMS_KEY": ""}, {"SPOOL_CLOUD_KMS_KEY": "short"},
                    {"SPOOL_CLOUD_KMS_KEY": base64.b64encode(b"x" * 31).decode()},
                    {"SPOOL_CLOUD_KMS_KEY": "!!!"}, {"SPOOL_CLOUD_KMS_KEY": 32}):
            with self.assertRaises(grant.Invalid):
                grant.kms_key(bad)

    def test_shapes_refuse_junk(self):
        good = {"secret": SECRET, "hosts": HOSTS}
        for bad in ({"secret": ""}, {"secret": 1}, {"secret": "x" * 8193},
                    {"hosts": []}, {"hosts": ["bad host"]}, {"hosts": ["a" * 261]},
                    {"hosts": ["ok.example.com"] * 33}, {**good, "extra": 1},
                    {"secret": SECRET}, {"hosts": HOSTS}):
            with self.assertRaises(grant.Invalid, msg=repr(bad)[:60]):
                grant.grant_shape(bad)
        for call in (
            lambda: grant.seal(KEY, "no user", GRANT_ID, SCOPE, good),
            lambda: grant.seal(KEY, USER, GRANT_ID, "bad|scope", good),
            lambda: grant.seal(b"short", USER, GRANT_ID, SCOPE, good),
            lambda: grant.unwrap(KEY, USER, GRANT_ID, SCOPE, None),
        ):
            with self.assertRaises(grant.Invalid):
                call()

    def run_tool(self, line, env=ENV):
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(Path(__file__).with_name("cloud_grant.py"))],
            input=line, capture_output=True, text=True, cwd=self.dir,
            env={"PATH": os.environ.get("PATH", ""), **env},
        )

    def test_tool_unwraps_only_in_memory(self):
        ciphertext, _ = self.roundtrip()
        call = {"op": "unwrap", "user_id": USER, "grant_id": GRANT_ID, "scope": SCOPE, "ciphertext": ciphertext}
        out = self.run_tool(json.dumps(call) + "\n")
        self.assertEqual(out.returncode, 0)
        self.assertEqual(json.loads(out.stdout)["grant"], {"hosts": ["api.example.com", "model.example.org:8443"], "secret": SECRET})
        # Nothing was written down: the temp folder the tool ran in stays empty.
        self.assertEqual(list(self.dir.iterdir()), [])
        self.assertNotIn(SECRET, out.stderr)

    def test_tool_seals_for_the_api(self):
        call = {"op": "seal", "user_id": USER, "grant_id": GRANT_ID, "scope": SCOPE,
                "grant": {"secret": SECRET, "hosts": HOSTS}}
        out = self.run_tool(json.dumps(call) + "\n")
        self.assertEqual(out.returncode, 0)
        ciphertext = json.loads(out.stdout)["ciphertext"]
        self.assertNotIn(SECRET, ciphertext)
        self.assertEqual(grant.unwrap(KEY, USER, GRANT_ID, SCOPE, ciphertext)["secret"], SECRET)

    def test_tool_refuses_without_leaking(self):
        ciphertext, _ = self.roundtrip()
        for line, env in (
            ("not json\n", ENV),
            ('{"op": "unwrap"}\n', ENV),
            (json.dumps({"op": "unwrap", "user_id": USER, "grant_id": GRANT_ID,
                         "scope": SCOPE, "ciphertext": ciphertext}) + "\n", {}),
            (json.dumps({"op": "unwrap", "user_id": USER, "grant_id": GRANT_ID,
                         "scope": SCOPE, "ciphertext": ciphertext}) + "\n",
             {"SPOOL_CLOUD_KMS_KEY": base64.b64encode(OTHER).decode()}),
        ):
            out = self.run_tool(line, env)
            self.assertEqual(out.returncode, 1)
            for stream in (out.stdout, out.stderr):
                self.assertNotIn(SECRET, stream)
                self.assertNotIn(ENV["SPOOL_CLOUD_KMS_KEY"], stream)
                self.assertNotIn(KEY.hex(), stream)


if __name__ == "__main__":
    unittest.main()
