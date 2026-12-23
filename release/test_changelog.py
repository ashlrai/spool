"""An entry of the changelog rests on named changes and leads nobody away. An
agent writes it in time, or the release goes out without one."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import changelog  # noqa: E402
import publish  # noqa: E402

CHANGES = [
    {"commit": "11111111", "title": "Leave room on the computer", "text": "A program starts in 2.9 ms in place of 14."},
    {"commit": "22222222", "title": "List the factories", "text": "`spool factories` lists them, also on Windows."},
]
BEFORE = "\n## v0.1.0 (2026-01-01)\n\nSpool works on a Mac.\n"
PAGES = {"queue": "Give agents work for hours"}
ENTRY = """Your computer stays usable while agents work.

### New

- **Spool leaves room.** On a Mac a program starts in 2.9 ms in place of 14. [More](docs/queue.md) [11111111]
- **See your factories.** `spool factories` lists them, also on Windows. [22222222 11111111]

### Repaired

- A list was empty. [22222222]
"""
ENGINE = os.environ.get("SPOOL_BIN")
WORKER = """import json, sys
from pathlib import Path
request = json.load(sys.stdin)
files = request["files"]
assert request["writable"] == ["entry.md"] and files["entry.md"] == "" and "## v" in files["before.md"], files
calls = Path(__file__).with_name("calls")
n = int(calls.read_text()) if calls.exists() else 0
calls.write_text(str(n + 1))
feedback = json.loads(request["feedback"]) if request["feedback"] else {}
if n in (1, 2, 4):
    assert feedback["proposal_rejections"] == ["The worker did not return a usable proposal."]
if n < 4:
    print(json.dumps({"version": 1, "status": "proposal_rejected"}))
    sys.exit(66)
commit = json.loads(files["changes.json"])[0]["commit"]
known = "is one of changes.json" in str(feedback)
# An answer names a change that is not there until the check tells it otherwise.
entry = "It starts sooner.\\n\\n### New\\n\\n- It starts sooner. [" + (commit if known else "0" * 8) + "]\\n"
print(json.dumps({"brief": "Done.", "edits": {"entry.md": entry}}))
"""


class EntryTests(unittest.TestCase):
    def broken(self, entry):
        return changelog.broken(entry, CHANGES, BEFORE, PAGES)

    def test_a_good_entry_breaks_no_rule(self):
        self.assertEqual(self.broken(ENTRY), [])
        self.assertEqual(self.broken("It is better.\n\n### Repaired\n\n- A list was empty. [22222222]"), [])

    def test_each_rule_finds_its_own_fault(self):
        for rule, old, new in (
            ("form", "Your computer stays usable while agents work.\n\n", ""),
            ("form", "### Repaired", "### Changed"),
            ("form", "### Repaired\n\n", "### Repaired\n\n\n"),
            ("form", " [22222222]\n", "\n"),
            ("form", " [22222222]\n", " [HEAD]\n"),
            ("form", "- A list", "A list"),
            ("length", "A list was", "A list was" + " so" * 120),
            ("length", "Your computer", "Your computer" + " so" * 100),
            ("length", "- A list was empty. [22222222]\n", "- A list was empty. [22222222]\n" * 7),
            ("commits", "- A list was empty. [22222222]", "- A list was empty. [33333333]"),
            ("numbers", "2.9 ms", "2.8 ms"),
            # It is in another change than the one that the point names.
            ("numbers", "A list was", "14 lists were"),
            ("numbers", "Your computer", "Your 3 computers"),
            ("names", "On a Mac", "On an Amiga"),
            ("names", "`spool factories`", "`spool fleet`"),
            ("links", "docs/queue.md", "docs/cue.md"),
            ("links", "docs/queue.md", "https://example.com"),
            ("links", "A list was", "Our page www.example.com was"),
            ("plain", "A list", "A list \u2014 it"),
            ("plain", "A list", "A list - it"),
            ("plain", "A list", "@someone's list"),
            ("plain", "place of 14", "place of #14"),
            ("plain", "A list", "A <b>list</b>"),
            ("plain", "- A list was", "- ![A list](docs/queue.md) was"),
        ):
            with self.subTest(rule=rule, new=new[:40]):
                self.assertIn(old, ENTRY)
                self.assertEqual(self.broken(ENTRY.replace(old, new)), [rule])

    def test_as_a_program_it_says_which_rules_are_broken(self):
        with tempfile.TemporaryDirectory() as room:
            def check(entry):
                texts = (entry, json.dumps(CHANGES), BEFORE, json.dumps(PAGES))
                for name, text in zip(changelog.FILES, texts, strict=True):
                    Path(room, name).write_text(text, encoding="utf-8")
                return subprocess.run([sys.executable, "-I", "-S", changelog.__file__], cwd=room,
                                      stdout=subprocess.PIPE, encoding="utf-8")
            self.assertEqual(check(ENTRY).returncode, 0)
            # The file that an agent gets is empty, so the job has something to do.
            for entry, failed in (("", ["form"]), (ENTRY.replace("14.", "15 like @x."), ["numbers", "plain"])):
                done = check(entry)
                self.assertEqual((done.returncode, json.loads(done.stdout)), (1, {"version": 1, "failed": failed}))

    def test_an_agent_can_know_every_rule_and_a_mission_can_hold_it(self):
        goal = changelog.goal("v0.1.0")
        for name in ("v0.1.0", *changelog.FILES, *changelog.RULES.values()):
            self.assertIn(name, goal)
        self.assertLessEqual(max(map(len, changelog.RULES.values())), 448)

    def test_people_read_it_without_commits_and_with_links_of_its_version(self):
        text = changelog.finished(ENTRY, "v0.2.0")
        self.assertNotRegex(text, r"\[[0-9a-f ]+\]")
        self.assertIn("[More](https://github.com/ashlrai/spool/blob/v0.2.0/docs/queue.md)\n- **See", text)

    def test_the_newest_version_stands_first_and_the_others_stay_as_they_are(self):
        old = ("# Changelog\n\nAbout it.\n\n## v0.1.10 (2026-01-02)\n\nNew.\n\n### New\n\n- One.\n\n"
               "## v0.1.8 (2026-01-01)\n\nOld.\n\n### Repaired\n\n- Two.\n")
        new = changelog.add(old, "v99.0.0", "2030-01-01", "It is better.")
        self.assertEqual(changelog.find(new, "v99.0.0"), "It is better.")
        self.assertLess(new.index("## v99.0.0 (2030-01-01)\n"), new.index("## v0.1.10"))
        self.assertEqual(new.replace("## v99.0.0 (2030-01-01)\n\nIt is better.\n\n", ""), old)
        for tag in ("v0.1.10", "v0.1.8"):
            self.assertEqual(changelog.find(new, tag), changelog.find(old, tag))
            self.assertIn("\n\n### ", changelog.find(old, tag))
        self.assertIsNone(changelog.find(old, "v0.1.1"))

    def test_a_title_is_only_text(self):
        titles = ["Thank `@someone` ![x](https://example.com/x.png)", "a" * 500]
        text = changelog.titles([{"title": title} for title in titles] * 20, "v0.1.0", "v0.2.0")
        rows = [row for row in text.splitlines() if row.startswith("- ")]
        self.assertEqual(rows[:2], ["- `Thank '@someone' ![x](https://example.com/x.png)`", f"- `{'a' * 200}`"])
        self.assertEqual(len(rows), 30)
        self.assertTrue(text.endswith("[Every change](https://github.com/ashlrai/spool/compare/v0.1.0...v0.2.0)"))


@unittest.skipUnless(ENGINE, "set SPOOL_BIN to run with a native Spool CLI")
class EngineTests(unittest.TestCase):
    def test_a_factory_at_work_writes_the_entry(self):
        """The queue, its hints and its answers fit what the release script expects."""
        with tempfile.TemporaryDirectory() as room:
            room = Path(room).resolve()
            home = {"HOME": str(room), "XDG_CONFIG_HOME": str(room / "config"), "APPDATA": str(room / "config")}
            (room / "worker.py").write_text(WORKER, encoding="utf-8")
            pool = room / "pool.json"
            pool.write_text(json.dumps({
                "version": 1, "groups": {"here": {"billing": "local", "slots": 1, "limit": 20}},
                "resources": {"writer": {"group": "here", "command": [sys.executable, str(room / "worker.py")],
                                         "units": 1, "context_bytes": 131072}},
                "actions": {"solo": {"writer": "writer"}}, "default": "solo"}), encoding="utf-8")
            engine = str(Path(ENGINE).resolve())
            with patch.dict(os.environ, {**home, "SPOOL_BIN": engine}), patch.object(publish, "say"), \
                    patch.object(publish.time, "sleep", lambda _: threading.Event().wait(0.2)):
                self.assertIsNone(publish.written("v0.1.0", CHANGES), "nobody is at work")
                with subprocess.Popen([engine, "--pool", str(pool), "queue", "work", "--for-seconds", "60"],
                                      stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL) as shift:
                    try:
                        for _ in range(100):
                            entry = publish.written("v0.1.0", CHANGES)
                            if entry or shift.poll() is not None:
                                break
                            threading.Event().wait(0.2)
                        self.assertEqual(entry, "It starts sooner.\n\n### New\n\n- It starts sooner. [11111111]\n")
                        cli = [engine, "--pool", str(pool)]
                        home = json.loads(subprocess.check_output(cli + ["status", "--jobs"]))
                        jobs = {row["id"]: row["status"] for row in home["queue"]["jobs"] if row["id"].startswith("changelog-")}
                        self.assertEqual(len(jobs), 2, jobs)
                        first = next(job for job in jobs if not job.endswith("-retry"))
                        self.assertEqual(jobs, {first: "unanswered", first + "-retry": "verified"})
                        self.assertFalse(any(row["kind"] == "failed" for row in home["inbox"]["entries"]))
                        trace = subprocess.check_output(cli + ["trace", f"q-{first}", "--json"]).splitlines()
                        reasons = [e["detail"]["why"] for e in map(json.loads, trace) if e["event"] == "proposal_rejected"]
                        self.assertEqual(reasons, ["The worker did not return a usable proposal."] * 3)
                    finally:
                        subprocess.run([engine, "--pool", str(pool), "queue", "stop"], stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    unittest.main()
