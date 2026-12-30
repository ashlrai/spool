"""Draft follow-ups of made-up finished issues."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

COMMAND = Path(__file__).resolve().with_name("issue_supply_drafts.py")


def part(title, *files):
    return {"title": title, "files": list(files) or [f"{title}.py"], "done_when": f"{title} works"}


def parent(number, *parts, open=()):
    return {"number": number, "title": f"Goal {number}", "follow_ups": list(open), "parts": list(parts)}


class IssueSupplyDrafts(unittest.TestCase):
    def invoke(self, raw):
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)],
                                    input=raw, capture_output=True, cwd=folder, timeout=10)
            self.assertEqual(list(Path(folder).iterdir()), [])
            return result

    def drafts(self, free, idle, *parents):
        result = self.invoke(json.dumps({"free": free, "idle": idle, "parents": parents}).encode())
        self.assertEqual((result.returncode, result.stderr), (0, b""))
        return json.loads(result.stdout)["drafts"]

    def titles(self, *args):
        return [draft["title"] for draft in self.drafts(*args)]

    def test_nothing_is_drafted_while_there_is_enough_work(self):
        for free in (2, 3):
            self.assertEqual(self.drafts(free, 2, parent(1, part("a"))), [])

    def test_drafts_fill_up_to_the_number_of_idle_agents(self):
        parents = parent(1, part("a"), part("b")), parent(2, part("c"), part("d"))
        self.assertEqual(self.titles(1, 4, *parents), ["a", "b", "c"])
        self.assertEqual(self.titles(3, 4, *parents), ["a"])
        # There are only so many parts.
        self.assertEqual(self.titles(0, 9, *parents), ["a", "b", "c", "d"])

    def test_a_draft_says_all_that_an_issue_needs(self):
        self.assertEqual(self.drafts(0, 1, parent(7, part("Count it", "src/a.rs", "tests/a.rs"))), [{
            "parent": {"number": 7, "title": "Goal 7"},
            "title": "Count it",
            "files": ["src/a.rs", "tests/a.rs"],
            "done_when": "Count it works",
            "labels": ["agent ready", "for the factory"],
        }])

    def test_a_part_that_shares_files_with_open_work_is_skipped(self):
        # It does not matter under which parent the open one is, or how the path is written.
        busy = parent(2, open=[part("busy", "src/a.rs", "docs/")])
        for path in ("src/a.rs", "./src/a.rs", "src//a.rs", "docs/new.md", "src"):
            with self.subTest(path=path):
                self.assertEqual(self.titles(0, 5, parent(1, part("x", "own.py", path), part("y")), busy), ["y"])
        self.assertEqual(self.titles(0, 5, parent(1, part("x", "src/a.rs.md", "docs2/a.md")), busy), ["x"])

    def test_two_drafts_never_share_a_file(self):
        self.assertEqual(self.titles(0, 5, parent(1, part("x", "a.py"), part("y", "a.py"), part("z"))), ["x", "z"])

    def test_a_part_with_the_title_of_open_work_is_skipped(self):
        busy = parent(2, open=[part("Count  the Places", "other.py")])
        parts = part("count the places "), part("Count the plans"), part("COUNT the plans", "more.py")
        self.assertEqual(self.titles(0, 5, parent(1, *parts), busy), ["Count the plans"])

    def test_what_cannot_be_read_ends_with_2_and_prints_nothing(self):
        def one(**more):
            return {"free": 5, "idle": 1, "parents": [{**parent(1, part("a")), **more}]}

        wrong = [
            [], {}, {"free": 0, "idle": 1}, {"free": -1, "idle": 1, "parents": []},
            {"free": 0, "idle": 1.5, "parents": []}, {"free": True, "idle": 1, "parents": []},
            {"free": 0, "idle": 1, "parents": {}}, {"free": 0, "idle": 1, "parents": [1]},
            {"free": 0, "idle": 1, "parents": [parent(1), parent(1)]},
            one(number=0), one(number="1"), one(title=" "), one(follow_ups=None), one(parts=["a"]),
            one(parts=[{**part("a"), "title": 1}]), one(parts=[{**part("a"), "files": []}]),
            one(parts=[{**part("a"), "files": "a.py"}]), one(parts=[{**part("a"), "files": [""]}]),
            one(parts=[{**part("a"), "done_when": ""}]), one(follow_ups=[{"title": "a"}]),
            one(parts=[part("a", "/etc/hosts")]), one(parts=[part("a", "../a.py")]), one(parts=[part("a", ".")]),
        ]
        for raw in [json.dumps(data).encode() for data in wrong] + [b"", b"{", b"\xff", b"[" * 100_000]:
            with self.subTest(raw=raw[:120]):
                result = self.invoke(raw)
                self.assertEqual((result.returncode, result.stdout), (2, b""), result.stderr)
                self.assertRegex(result.stderr.decode(), r"\AInvalid input: .+\n\Z")


if __name__ == "__main__":
    unittest.main()
