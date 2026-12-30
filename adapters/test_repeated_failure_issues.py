"""Exercise the draft command with made-up failures and saved issues."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("repeated_failure_issues.py")
NOW = 100000


def failure(at, check="build", fingerprint="test_1.x-2", **extra):
    return {"check": check, "fingerprint": fingerprint, "at": at, "repaired": False, **extra}


def payload(failures, existing=(), now=NOW):
    return json.dumps(dict(now=now, failures=failures, existing=existing)).encode()


def run(raw):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(SCRIPT)], cwd=folder,
            input=raw, capture_output=True, timeout=10,
        )


class RepeatedFailureIssuesTests(unittest.TestCase):
    def output(self, failures, existing=()):
        result = run(payload(failures, existing))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertNotIn(b"private", result.stdout)
        return result.stdout

    def drafts(self, failures, existing=()):
        return json.loads(self.output(failures, existing))["drafts"]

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

    def test_second_failure_sets_order_and_deadline_even_after_a_third(self):
        rows = [
            failure(NOW, "z"), failure(NOW - 3600, "z"), failure(NOW - 5000, "z"),
            failure(NOW - 6000, "a"), failure(NOW - 3599, "a"),
            failure(NOW - 3600, "m"), failure(NOW - 4000, "m"),
        ]
        output = self.output(rows)
        self.assertEqual(output, self.output(rows[::-1]))
        drafts = json.loads(output)["drafts"]
        self.assertEqual([draft["title"] for draft in drafts], [
            "Repair m (test_1.x-2)", "Repair z (test_1.x-2)", "Repair a (test_1.x-2)",
        ])
        self.assertEqual([draft["overdue"] for draft in drafts], [True, True, False])

    def test_only_a_complete_marker_in_an_open_body_prevents_a_new_draft(self):
        rows = [failure(NOW - 2, "a-b", "c"), failure(NOW - 1, "a-b", "c")]
        original, = self.drafts(rows)
        marker = original["marker"]
        rows.append(failure(NOW, "a-b", "c", message="private"))
        again, = self.drafts(rows, [
            {"state": "closed", "body": original["body"]},
            {"state": "open", "body": marker[:-1], "title": marker},
        ])
        self.assertEqual(again["marker"], marker)
        opened = [{"state": "OPEN", "body": f"private\n{marker}\nmore"}]
        self.assertEqual(self.drafts(rows, opened), [])
        other, = self.drafts(rows + [failure(NOW, "a", "b-c")] * 2, opened)
        self.assertNotEqual(other["marker"], marker)
        self.assertEqual(other["title"], "Repair a (b-c)")
        self.assertFalse(other["overdue"])

    def test_identifier_length_limits_are_inclusive(self):
        name = "A.0_" * 20
        draft, = self.drafts([failure(NOW, "-", name)] * 2)
        self.assertEqual(draft["title"], f"Repair - ({name})")
