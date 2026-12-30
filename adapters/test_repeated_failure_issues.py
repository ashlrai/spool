"""Exercise the draft command with made-up failures and saved issues."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("repeated_failure_issues.py")
NOW = 100000


def failure(at, check="build", fingerprint="test_1.x-2", repaired=False, **extra):
    return dict(check=check, fingerprint=fingerprint, at=at, repaired=repaired, **extra)


def run(raw):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-B", str(SCRIPT)], cwd=folder,
            input=raw, capture_output=True, timeout=10,
        )


class RepeatedFailureIssuesTests(unittest.TestCase):
    def drafts(self, failures, existing=()):
        data = dict(now=NOW, failures=failures, existing=existing)
        result = run(json.dumps(data).encode())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)["drafts"]

    def test_only_public_facts_from_recent_unrepaired_failures(self):
        drafts = self.drafts([
            failure(NOW, message="private details"),
            failure(NOW - 86401),
            failure(NOW - 1, repaired=True),
            failure(NOW - 86400),
            failure(NOW + 1),
            failure(NOW - 3600),
            failure(NOW, check="lint"),
            failure(NOW, fingerprint="other"),
        ])
        marker = "<!-- spool-repeated-failure:build:test_1.x-2 -->"
        self.assertEqual(drafts, [{
            "title": "Repair build (test_1.x-2)",
            "body": "Check `build`\n\nFingerprint `test_1.x-2`\n\nFailures 3\n\n"
                    f"First 13600\n\nLast 100000\n\n{marker}",
            "labels": ["agent ready"],
            "marker": marker,
            "overdue": True,
        }])
