"""Made-up saved pages only: no network, no account, nothing outside a temporary folder."""

import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import urllib.error
import urllib.parse
from unittest import mock

import tracker_tasks as adapter


ENGINE = os.environ.get("SPOOL_BIN")
ADAPTER = Path(adapter.__file__).resolve()
TOKEN = "planted-token-value-41c7"
LABEL = "spool"


def linear_node(identifier, title, description="", state=("In Progress", "started"), labels=()):
    return {"id": f"uuid-{identifier}", "identifier": identifier, "title": title,
            "description": description, "url": f"https://linear.example/app/{identifier}",
            "state": {"name": state[0], "type": state[1]},
            "labels": {"nodes": [{"name": name} for name in labels]}}


def linear_page(nodes, has_next=False, end=""):
    return {"data": {"team": {"issues": {"nodes": nodes,
                                         "pageInfo": {"hasNextPage": has_next, "endCursor": end}}}}}


def jira_issue(key, summary, description="", status=("To Do", "new"), labels=()):
    return {"key": key, "self": f"https://jira.example.net/rest/api/3/issue/{key}",
            "fields": {"summary": summary, "description": description,
                       "status": {"name": status[0], "statusCategory": {"key": status[1]}},
                       "labels": list(labels)}}


def jira_page(issues, start=0, total=None):
    return {"startAt": start, "maxResults": 50,
            "total": start + len(issues) if total is None else total, "issues": issues}


def pages(*items):
    return json.dumps(list(items)).encode()


class Tasks(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.project = self.root / "project"
        self.project.mkdir()
        (self.project / "note.py").write_text("note = 1\n", encoding="utf-8")
        self.template = self.project / "mission.json"
        self.template.write_text(json.dumps({
            "version": 1, "family": "triage", "root": ".", "goal": "Fix what the task says.",
            "files": ["note.py"], "writable": ["note.py"],
            "verify": [sys.executable, "-c", "pass"],
            "timeout_ms": 600000, "budget": 4, "attempts": 2}), encoding="utf-8")
        self.out = self.root / "drafts"

    def args(self, *extra):
        return ["--label", LABEL, "--template", str(self.template), "--out", str(self.out), *extra]

    def cli(self, args, stdin=b"", env=None, fail=False):
        clean = {"SystemRoot": os.environ["SystemRoot"]} if os.name == "nt" else {}
        clean.update(env or {})
        ret = subprocess.run([sys.executable, "-I", "-S", "-B", str(ADAPTER), *args],
                             input=stdin, capture_output=True, timeout=10, env=clean)
        self.assertNotIn(TOKEN.encode(), ret.stdout)
        self.assertNotIn(TOKEN.encode(), ret.stderr)
        self.assertEqual(ret.returncode, 2 if fail else 0, ret.stdout + ret.stderr)
        if fail:
            return json.loads(ret.stdout)
        self.assertFalse(ret.stderr)
        return json.loads(ret.stdout)

    def read(self, name):
        return json.loads((self.out / name).read_text(encoding="utf-8"))

    def test_saved_pages_give_one_ordered_list(self):
        stdin = pages(
            linear_page([linear_node("ENG-10", "ten"), linear_node("ENG-2", "two")]),
            jira_page([jira_issue("PROJ-9", "nine"), jira_issue("PROJ-3", "three")]))
        out = self.cli([], stdin)
        self.assertEqual([(t["tracker"], t["id"]) for t in out["tasks"]],
                         [("linear", "ENG-2"), ("linear", "ENG-10"),
                          ("jira", "PROJ-3"), ("jira", "PROJ-9")])
        for task in out["tasks"]:
            self.assertTrue(task["title"])
            self.assertTrue(task["state"])
            self.assertTrue(task["link"].startswith("https://"))
            self.assertIsNone(task["draft"])
        self.assertFalse(self.out.exists())

    def test_other_input_forms(self):
        page = linear_page([linear_node("ENG-1", "one")])
        single = self.cli([], json.dumps(page).encode())
        self.assertEqual([(t["tracker"], t["id"]) for t in single["tasks"]], [("linear", "ENG-1")])
        lines = (json.dumps(page) + "\n" + json.dumps(jira_page([jira_issue("P-1", "j")]))).encode()
        out = self.cli([], lines)
        self.assertEqual([(t["tracker"], t["id"]) for t in out["tasks"]],
                         [("linear", "ENG-1"), ("jira", "P-1")])
        flat = self.cli([], json.dumps([linear_node("L-1", "l"), jira_issue("P-2", "j")]).encode())
        self.assertEqual([(t["tracker"], t["id"]) for t in flat["tasks"]],
                         [("linear", "L-1"), ("jira", "P-2")])

    def test_only_labeled_open_tasks_become_drafts(self):
        stdin = pages(
            linear_page([
                linear_node("ENG-1", "chosen one", "do the thing", ("In Progress", "started"), [LABEL]),
                linear_node("ENG-2", "already done", "skip", ("Done", "completed"), [LABEL]),
                linear_node("ENG-3", "wrong label", "skip", ("To Do", "unstarted"), ["other"]),
                linear_node("ENG-4", "canceled", "skip", ("Canceled", "canceled"), [LABEL])]),
            jira_page([
                jira_issue("PROJ-1", "chosen two", "jira body", ("In Progress", "indeterminate"), [LABEL]),
                jira_issue("PROJ-2", "finished", "skip", ("Done", "done"), [LABEL]),
                jira_issue("PROJ-3", "no label", "skip", ("To Do", "new"))]))
        out = self.cli(self.args(), stdin)
        by_id = {t["id"]: t for t in out["tasks"]}
        self.assertEqual(by_id["ENG-1"]["draft"], "linear-eng-1")
        self.assertEqual(by_id["PROJ-1"]["draft"], "jira-proj-1")
        self.assertEqual(by_id["ENG-1"]["status"], "written")
        for key in ("ENG-2", "ENG-3", "ENG-4", "PROJ-2", "PROJ-3"):
            self.assertIsNone(by_id[key]["draft"], key)
        self.assertEqual(out["written"], 2)
        self.assertEqual(sorted(p.name for p in self.out.glob("*.json")),
                         ["jira-proj-1.json", "linear-eng-1.json"])
        # Whoever decides about a draft sees what it is about, without the mission.
        source = json.loads((self.out / "from/jira-proj-1.json").read_text(encoding="utf-8"))
        written = hashlib.sha256((self.out / "jira-proj-1.json").read_bytes()).hexdigest()
        self.assertEqual(source, {"version": 1, "kind": "tracker_request", "place": "Jira PROJ-1",
                                  "link": by_id["PROJ-1"]["link"], "request": "chosen two",
                                  "look": None, "label": LABEL, "draft_sha256": written,
                                  "more": 2})

        draft = self.read("linear-eng-1.json")
        template = json.loads(self.template.read_text(encoding="utf-8"))
        for field in ("version", "family", "files", "writable", "verify",
                      "timeout_ms", "budget", "attempts"):
            self.assertEqual(draft[field], template[field], field)
        self.assertNotEqual(draft["goal"], template["goal"])
        # The relative root still names the same project folder.
        self.assertEqual(draft["root"], "../project")
        self.assertEqual((self.out / draft["root"]).resolve(), self.project)
        # Title and text land in the goal, quoted.
        self.assertIn("> Title: chosen one", draft["goal"])
        self.assertIn("> do the thing", draft["goal"])
        self.assertNotIn("\ndo the thing", draft["goal"])
        self.assertTrue(draft["goal"].startswith("Fix what the task says."))

        jira = self.read("jira-proj-1.json")
        self.assertIn("> Title: chosen two", jira["goal"])
        self.assertIn("> jira body", jira["goal"])

    def test_task_without_label_gives_no_draft(self):
        stdin = pages(linear_page([linear_node("ENG-1", "plain", "body", ("To Do", "unstarted"))]))
        out = self.cli(self.args(), stdin)
        self.assertIsNone(out["tasks"][0]["draft"])
        self.assertEqual(list(self.out.iterdir()), [])

    def test_repeat_run_keeps_ids_and_never_overwrites(self):
        stdin = pages(linear_page([linear_node("ENG-1", "first", "body", ("To Do", "unstarted"), [LABEL])]))
        first = self.cli(self.args(), stdin)
        self.assertEqual(first["tasks"][0]["draft"], "linear-eng-1")
        again = self.cli(self.args(), stdin)
        self.assertEqual(again["tasks"][0]["draft"], "linear-eng-1")
        self.assertEqual(again["tasks"][0]["status"], "unchanged")
        self.assertEqual(again["written"], 0)

        # A different draft under the same job ID is left alone.
        planted = '{"version":1,"different":true}\n'.encode()
        (self.out / "linear-eng-1.json").write_bytes(planted)
        third = self.cli(self.args(), stdin)
        self.assertEqual(third["tasks"][0]["status"], "conflict")
        self.assertEqual(third["conflicts"], 1)
        self.assertEqual((self.out / "linear-eng-1.json").read_bytes(), planted)

        # A draft of another run or owner stays untouched.
        other = self.out / "hand-made.json"
        other.write_bytes(b"kept")
        self.cli(self.args(), stdin)
        self.assertEqual(other.read_bytes(), b"kept")

    def test_oversized_text_is_cut_and_says_so(self):
        big = "0123456789\n" * (adapter.TEXT_LIMIT // 10 + 100)
        title = "t" * (adapter.TITLE_LIMIT + 50)
        stdin = pages(linear_page([linear_node("ENG-1", title, big, ("To Do", "unstarted"), [LABEL])]))
        self.cli(self.args(), stdin)
        goal = self.read("linear-eng-1.json")["goal"]
        self.assertIn("task text was cut", goal)
        self.assertIn("[cut]", goal)  # The title says so too.
        self.assertLess(len(goal.encode()), adapter.TEXT_LIMIT + adapter.TITLE_LIMIT + 1024)
        self.assertNotIn(big, goal)

    def test_planted_token_appears_nowhere(self):
        stdin = pages(linear_page([linear_node("ENG-1", "t", "d", ("To Do", "unstarted"), [LABEL])]))
        out = self.cli(self.args("--token-env", "PLANTED"), stdin, env={"PLANTED": TOKEN})
        self.assertNotIn(TOKEN, json.dumps(out))
        for file in self.out.rglob("*.json"):
            self.assertNotIn(TOKEN.encode(), file.read_bytes())

        # With --fetch the token reaches the tracker only in an auth header.
        seen = []

        def fake(url, headers, payload):
            seen.append((url, headers))
            return {"data": {"issues": {"nodes": [linear_node("ENG-1", "t", "d",
                                                              labels=[LABEL])],
                                        "pageInfo": {"hasNextPage": False}}}}

        with mock.patch.object(adapter, "request_json", fake):
            args = adapter.parse(["--fetch", "linear", "--team", "ENG", "--token-env", "LINEAR_TOKEN",
                                  *self.args()])
            out = adapter.run(args, b"", {"LINEAR_TOKEN": TOKEN})
        self.assertEqual(seen[0][1]["Authorization"], TOKEN)
        self.assertNotIn(TOKEN, json.dumps(out))
        self.assertNotIn(TOKEN, self.read("linear-eng-1.json")["goal"])

    def test_pagination_ends(self):
        calls = []

        def fake(url, headers, payload):
            after = (payload or {}).get("variables", {}).get("after")
            calls.append(after)
            last = len(calls) == 2
            return {"data": {"issues": {"nodes": [linear_node(f"ENG-{len(calls)}", "t")],
                                        "pageInfo": {"hasNextPage": not last,
                                                     "endCursor": f"c{len(calls)}"}}}}

        args = adapter.parse(["--fetch", "linear", "--team", "ENG", "--token-env", "T"])
        with mock.patch.object(adapter, "request_json", fake):
            out = adapter.run(args, b"", {"T": TOKEN})
        self.assertEqual(calls, [None, "c1"])
        self.assertEqual([t["id"] for t in out["tasks"]], ["ENG-1", "ENG-2"])

        # A tracker that never ends is refused, not followed forever.
        def endless(url, headers, payload):
            return {"data": {"issues": {"nodes": [], "pageInfo": {"hasNextPage": True,
                                                                  "endCursor": str(len(calls))}}}}
        calls.clear()
        with mock.patch.object(adapter, "request_json", endless):
            with self.assertRaises(adapter.Refused):
                adapter.run(args, b"", {"T": TOKEN})

        # A cursor that does not advance is refused at once.
        def stuck(url, headers, payload):
            return {"data": {"issues": {"nodes": [], "pageInfo": {"hasNextPage": True,
                                                                  "endCursor": "same"}}}}
        with mock.patch.object(adapter, "request_json", stuck):
            with self.assertRaisesRegex(adapter.Refused, "advance"):
                adapter.run(args, b"", {"T": TOKEN})

    def jira(self, answer, *extra, site="jira.example.net"):
        args = adapter.parse(["--fetch", "jira", "--site", site, "--project", "PROJ",
                              "--email", "a@b.c", "--token-env", "JIRA_TOKEN", *extra])
        with mock.patch.object(adapter, "request_json", answer):
            return adapter.run(args, b"", {"JIRA_TOKEN": TOKEN})

    def test_jira_fetch_pages(self):
        """As Jira's cloud does today: a token leads to the next page, and no page has a total."""
        seen = []

        def fake(url, headers, payload):
            address = urllib.parse.urlsplit(url)
            query = urllib.parse.parse_qs(address.query)
            seen.append((address.path, query.get("nextPageToken"), "startAt" in query))
            first = "nextPageToken" not in query
            ids = range(3) if first else range(3, 5)
            return {"issues": [jira_issue(f"PROJ-{i}", f"i{i}", labels=[LABEL]) for i in ids],
                    "isLast": not first, **({"nextPageToken": "more"} if first else {})}

        out = self.jira(fake, *self.args())
        path = "/rest/api/3/search/jql"
        self.assertEqual(seen, [(path, None, False), (path, ["more"], False)])
        self.assertEqual([t["id"] for t in out["tasks"]],
                         [f"PROJ-{i}" for i in range(5)])
        self.assertEqual(out["written"], 5)
        self.assertNotIn(TOKEN, json.dumps(out))

    def test_jira_pages_that_lead_nowhere(self):
        with self.assertRaisesRegex(adapter.Refused, "advance"):
            self.jira(lambda *_: {"issues": [], "isLast": False, "nextPageToken": "same"})
        # One that breaks off is not the whole list, and what is missing on it is not closed.
        with self.assertRaisesRegex(adapter.Refused, "advance"):
            self.jira(lambda *_: {"issues": [], "isLast": False})
        count = iter(range(10 ** 6))
        with self.assertRaisesRegex(adapter.Refused, "did not end"):
            self.jira(lambda *_: {"issues": [], "nextPageToken": str(next(count))})
        # The last page may still carry a token.
        out = self.jira(lambda *_: {"issues": [jira_issue("PROJ-1", "t")], "isLast": True, "nextPageToken": "x"})
        self.assertEqual([t["id"] for t in out["tasks"]], ["PROJ-1"])

    def test_a_refused_fetch_says_its_number_and_nothing_else(self):
        """A wrong token and an address that is gone need different answers."""
        gone = urllib.error.HTTPError("https://jira.example.net", 410, f"echo {TOKEN}", None, None)
        for raised, says in ((gone, "fetch failed with HTTP 410"), (OSError(TOKEN), "fetch failed")):
            with mock.patch.object(adapter.urllib.request, "urlopen", side_effect=raised):
                with self.assertRaises(adapter.Refused) as refused:
                    adapter.request_json("https://jira.example.net", {}, None)
            self.assertEqual(str(refused.exception), says)

    def test_jira_fetch_basic_auth_and_bounds(self):
        seen = []

        def fake(url, headers, payload):
            seen.append((url, headers))
            return jira_page([jira_issue("PROJ-1", "t")])

        with mock.patch.object(adapter, "request_json", fake):
            args = adapter.parse(["--fetch", "jira", "--site", "jira.example.net",
                                  "--project", "PROJ", "--email", "me@example.com",
                                  "--token-env", "JIRA_TOKEN"])
            adapter.run(args, b"", {"JIRA_TOKEN": TOKEN})
        url, headers = seen[0]
        self.assertTrue(url.startswith("https://jira.example.net/"))
        expect = base64.b64encode(f"me@example.com:{TOKEN}".encode()).decode()
        self.assertEqual(headers["Authorization"], f"Basic {expect}")

    def test_errors_are_static_and_exit_2(self):
        self.assertIn("error", self.cli([], b"this is not json", fail=True))
        self.assertIn("error", self.cli(["--fetch", "linear", "--token-env", "T"], fail=True))
        self.assertIn("error", self.cli(["--fetch", "linear", "--team", "ENG"], fail=True))
        self.assertIn("error", self.cli(["--label", "x"], fail=True))
        self.assertIn("error", self.cli(self.args(), b"[{}]", fail=True))

    def test_nothing_is_added_or_changed(self):
        stdin = pages(linear_page([linear_node("ENG-1", "t", "d", ("To Do", "unstarted"), [LABEL])]))
        self.cli(self.args(), stdin)
        made = [p for p in self.root.rglob("*") if p.is_file()]
        self.assertEqual(sorted(p.relative_to(self.root) for p in made),
                         sorted([self.out.relative_to(self.root) / "linear-eng-1.json",
                                 self.out.relative_to(self.root) / "from/linear-eng-1.json",
                                 self.template.relative_to(self.root),
                                 (self.project / "note.py").relative_to(self.root)]))

    def linear(self, *nodes, label=LABEL, team="team-1", open_=True, more=(), extra=()):
        """One look at Linear, which answers with these issues and then with `more`."""
        answers = [{"nodes": list(nodes), "pageInfo": {"hasNextPage": bool(more), "endCursor": "c"}}, *more]
        self.asked = []

        def answer(url, headers, payload):
            self.asked.append(payload)
            page = answers[len(self.asked) - 1]
            if isinstance(page, Exception):
                raise page
            some = {"nodes": [{"id": "x"}] if open_ else []}
            teams = {"nodes": [{"id": team, "issues": some}] if team else []}
            return {"data": {"issues": page, "teams": teams}}

        args = adapter.parse(["--fetch", "linear", "--team", "ENG", "--token-env", "T", "--label", label,
                              "--template", str(self.template), "--out", str(self.out), *extra])
        with mock.patch.object(adapter, "request_json", answer):
            return adapter.run(args, b"", {"T": TOKEN})

    def drafts(self):
        return sorted(p.name for p in self.out.glob("*.json"))

    def counts(self, out):
        kinds = ("written", "changed", "unchanged", "removed", "conflicts")
        return {kind: out[kind] for kind in kinds if out.get(kind)}

    def test_a_draft_follows_its_task(self):
        """Nobody gives an agent the words of yesterday, or a task that is closed."""
        old, new = (linear_node("ENG-7", f"Export {what} the last row", f"{what} it", labels=[LABEL])
                    for what in ("forgets", "doubles"))
        self.assertEqual(self.counts(self.linear(old)), {"written": 1})
        source = self.out / "from/linear-eng-7.json"
        os.utime(source, (1000, 1000))
        self.assertEqual(self.counts(self.linear(old)), {"unchanged": 1})
        # The same words with another mission are the same question.
        text = self.template.read_text(encoding="utf-8")
        self.template.write_text(text.replace('"pass"', '"assert 2"'), encoding="utf-8")
        self.assertEqual(self.counts(self.linear(old)), {"changed": 1})
        self.template.write_text(text, encoding="utf-8")
        self.assertEqual(self.counts(self.linear(old)), {"changed": 1})
        self.assertNotIn("edited", self.read("from/linear-eng-7.json"))

        self.assertEqual(self.counts(self.linear(new)), {"changed": 1})
        for _ in range(2):
            self.assertIs(self.read("from/linear-eng-7.json")["edited"], True)
            self.assertEqual(self.counts(self.linear(new)), {"unchanged": 1})
        goal = self.read("linear-eng-7.json")["goal"]
        self.assertIn("> doubles it", goal)
        self.assertNotIn("forgets", goal)
        self.assertEqual(self.read("from/linear-eng-7.json")["request"], "Export doubles the last row")
        # The request is as old as it was.
        self.assertEqual(source.stat().st_mtime, 1000)

        # A mission that the owner repaired goes to the same drafts.
        self.template.write_text(self.template.read_text(encoding="utf-8").replace('"pass"', '"assert 1"'),
                                 encoding="utf-8")
        self.assertEqual(self.counts(self.linear(new)), {"changed": 1})
        self.assertEqual(self.read("linear-eng-7.json")["verify"][-1], "assert 1")

        # Closed, or without the label, it is on the list no more.
        self.assertEqual(self.counts(self.linear()), {"removed": 1})
        self.assertEqual(self.drafts(), [])
        self.assertEqual(self.counts(self.linear()), {})
        self.assertEqual(self.counts(self.linear(new)), {"written": 1})
        self.assertGreater(source.stat().st_mtime, 1000)
        self.assertFalse([p for p in self.out.rglob("*") if p.name.endswith(".tmp")])

    def test_a_draft_that_somebody_changed_stays_and_is_named(self):
        old, new = (linear_node("ENG-7", title, labels=[LABEL]) for title in ("old", "new"))
        self.linear(old)
        file = self.out / "linear-eng-7.json"
        mine = file.read_bytes().replace(b'"budget": 4', b'"budget": 9')
        file.write_bytes(mine)
        # As long as its task says the same, there is nothing to hear about it.
        self.assertEqual(self.counts(self.linear(old)), {"unchanged": 1})
        for nodes in ([new], []):
            out = self.linear(*nodes)
            self.assertEqual(self.counts(out), {"conflicts": 1})
            self.assertEqual(out["kept"], [str(file)])
            self.assertEqual(file.read_bytes(), mine)

    def test_a_list_that_did_not_end_removes_nothing(self):
        one, two = (linear_node(f"ENG-{n}", f"task {n}", labels=[LABEL]) for n in (1, 2))
        self.linear(one, two)
        both = ["linear-eng-1.json", "linear-eng-2.json"]
        for broken in (adapter.Refused("fetch failed"),
                       {"nodes": [], "pageInfo": {"hasNextPage": True, "endCursor": "c"}}):
            with self.assertRaises(adapter.Refused):
                self.linear(one, more=[broken])
            self.assertEqual(self.drafts(), both)
        with mock.patch.object(adapter, "PAGE_LIMIT", 1), self.assertRaises(adapter.Refused):
            self.linear(one, more=[{"nodes": []}])
        # Whether pages that somebody saved are all of them, nobody knows.
        self.cli(self.args(), pages(linear_page([one])))
        # A key for another team or another workspace says nothing about these either.
        with self.assertRaisesRegex(adapter.Refused, "no team called ENG"):
            self.linear(team=None)
        self.assertEqual(self.counts(self.linear(team="team-2")), {})
        self.assertEqual(self.drafts(), both)
        self.assertEqual(self.counts(self.linear(one)), {"unchanged": 1, "removed": 1})

    def test_the_draft_of_a_job_is_left_alone(self):
        old, new = (linear_node("ENG-7", title, labels=[LABEL]) for title in ("old", "new"))
        self.linear(old)
        before = (self.out / "linear-eng-7.json").read_bytes()
        (self.root / "jobs/linear-eng-7").mkdir(parents=True)
        for nodes in ([new], []):
            out = self.linear(*nodes, extra=["--jobs", str(self.root / "jobs")])
            self.assertEqual(self.counts(out), {})
            self.assertEqual((self.out / "linear-eng-7.json").read_bytes(), before)

    def test_drafts_of_an_earlier_spool(self):
        """It kept no hash. Where the words agree, the draft is its own, and it follows from then on."""
        old, new = (linear_node("ENG-7", title, labels=[LABEL]) for title in ("old", "new"))
        self.linear(old)
        source = self.out / "from/linear-eng-7.json"
        origin = self.read("from/linear-eng-7.json")
        earlier = {key: origin[key] for key in ("version", "kind", "place", "link", "request")}
        source.write_text(json.dumps(earlier), encoding="utf-8")
        os.utime(source, (1000, 1000))
        # It cannot be told from one that a person changed.
        self.assertEqual(self.counts(self.linear(new)), {"conflicts": 1})
        self.assertEqual(self.counts(self.linear()), {})
        self.assertEqual(self.drafts(), ["linear-eng-7.json"])
        self.assertEqual(self.counts(self.linear(old)), {"unchanged": 1})
        self.assertEqual(source.stat().st_mtime, 1000)
        self.assertEqual(self.counts(self.linear(new)), {"changed": 1})

    def test_two_labels_of_one_team_do_not_undo_each_other(self):
        bug, docs, both = (linear_node(f"ENG-{n}", f"task {n}", labels=labels)
                           for n, labels in enumerate((["bug"], ["docs"], ["bug", "docs"]), 1))
        self.assertEqual(self.counts(self.linear(bug, both, label="bug")), {"written": 2})
        missions = {"bug": self.template, "docs": self.project / "docs.json"}
        missions["docs"].write_text(self.template.read_text(encoding="utf-8").replace("triage", "docs"),
                                    encoding="utf-8")

        def look(label, *nodes):
            self.template = missions[label]
            return self.counts(self.linear(*nodes, label=label))

        self.assertEqual(look("docs", docs, both), {"written": 1, "unchanged": 1})
        self.assertEqual(self.read("linear-eng-3.json")["family"], "triage")
        # Its new words are for whoever sees them first.
        both = dict(both, title="task 3 again")
        self.assertEqual(look("docs", docs, both), {"changed": 1, "unchanged": 1})
        self.assertEqual(look("bug", bug, both), {"unchanged": 2})
        self.assertEqual(self.read("linear-eng-3.json")["family"], "docs")
        # Without the label of the one, it is the other's.
        both = dict(both, labels={"nodes": [{"name": "Bug"}]})
        self.assertEqual(look("bug", bug, both), {"changed": 1, "unchanged": 1})
        self.assertEqual(self.read("linear-eng-3.json")["family"], "triage")
        self.assertEqual(look("docs", docs), {"unchanged": 1})
        self.assertEqual(self.drafts(), [f"linear-eng-{n}.json" for n in (1, 2, 3)])
        self.assertEqual(look("bug", bug), {"unchanged": 1, "removed": 1})

    def test_the_same_key_on_a_second_site_is_another_task(self):
        def look(site):
            issue = jira_issue("APP-1", f"from {site}", labels=[LABEL])
            issue["self"] = f"https://{site}/rest/api/3/issue/1"
            return self.jira(lambda *_: {"issues": [issue], "isLast": True}, *self.args(), site=site)

        first = look("one.example.net")
        self.assertEqual(first["tasks"][0]["draft"], "jira-app-1")
        # A draft that an earlier Spool wrote has only its link to say where it is from.
        source = self.out / "from/jira-app-1.json"
        origin = self.read("from/jira-app-1.json")
        source.write_text(json.dumps({key: origin[key] for key in ("version", "kind", "place", "link", "request")}),
                          encoding="utf-8")
        second = look("two.example.net")
        self.assertEqual(self.counts(second), {"written": 1})
        name = second["tasks"][0]["draft"]
        self.assertRegex(name, r"\Ajira-app-1-[0-9a-f]{6}\Z")
        self.assertIn("from two", self.read(f"{name}.json")["goal"])
        self.assertIn("from one", self.read("jira-app-1.json")["goal"])
        for site, draft in (("one.example.net", "jira-app-1"), ("two.example.net", name)):
            again = look(site)
            self.assertEqual((self.counts(again), again["tasks"][0]["draft"]), ({"unchanged": 1}, draft))
        # The name stays with the first site, also when its task is closed.
        none = {"issues": [], "isLast": True}
        self.assertEqual(self.jira(lambda *_: none, *self.args(), site="one.example.net")["removed"], 1)
        self.assertEqual(look("two.example.net")["tasks"][0]["draft"], name)
        # Two workspaces of Linear can both have a team ENG.
        node = linear_node("ENG-1", "t", labels=[LABEL])
        names = [self.linear(node, team=team)["tasks"][0]["draft"] for team in ("t1", "t2", "t1", "t2")]
        self.assertEqual(names[:2], names[2:])
        self.assertEqual((names[0], len(set(names))), ("linear-eng-1", 2))

    @unittest.skipIf(os.name == "nt", "no limit for the size of a file there")
    def test_a_full_disk_spoils_no_draft(self):
        """A file cannot get larger than 4 KiB here, which breaks a write off in its middle."""
        import resource
        text = "The long story of what went wrong.\n" * 200
        small, large = (linear_node(f"ENG-{n}", f"part {n}", words, labels=[LABEL])
                        for n, words in ((1, "short"), (2, text)))
        command = [sys.executable, "-I", "-S", "-B", str(ADAPTER), *self.args()]
        most = resource.getrlimit(resource.RLIMIT_FSIZE)[1]
        limit = lambda: resource.setrlimit(resource.RLIMIT_FSIZE, (4096, most))
        full = subprocess.run(command, input=pages(linear_page([small, large])), capture_output=True,
                              timeout=10, preexec_fn=limit)
        self.assertEqual(full.returncode, 2, full.stderr)
        self.assertRegex(json.loads(full.stdout)["error"], "^cannot keep the drafts: .+")
        self.assertEqual(self.drafts(), ["linear-eng-1.json"])
        self.assertFalse([p for p in self.out.rglob("*") if p.name.endswith(".tmp")])
        out = self.cli(self.args(), pages(linear_page([small, large])))
        self.assertEqual(self.counts(out), {"written": 1, "unchanged": 1})
        # An edit that does not fit leaves the draft that was there.
        before = (self.out / "linear-eng-1.json").read_bytes()
        edited = dict(small, description=text)
        subprocess.run(command, input=pages(linear_page([edited])), capture_output=True, timeout=10, preexec_fn=limit)
        self.assertEqual((self.out / "linear-eng-1.json").read_bytes(), before)
        self.assertEqual(self.counts(self.cli(self.args(), pages(linear_page([edited])))), {"changed": 1})

    def test_an_odd_answer_gets_words_of_its_own(self):
        half = linear_node("ENG-1", "Broken \ud83d title", "a \ud83d b", labels=[LABEL])
        self.assertEqual(self.cli(self.args(), pages(linear_page([half])))["written"], 1)
        self.assertIn("> a ? b", self.read("linear-eng-1.json")["goal"])
        odd = jira_issue("P-1", TOKEN)
        odd["fields"]["status"]["statusCategory"]["key"] = 7
        why = self.cli([], pages(jira_page([odd])), fail=True)["error"]
        self.assertEqual(why, "the tracker gave an answer that Spool does not know (AttributeError)")

    def test_the_tracker_is_asked_for_the_label(self):
        """A team of thousands has only a few with the label."""
        self.linear(linear_node("ENG-1", "t", labels=["Spool"]), label=" Spool ")
        sent = self.asked[0]
        self.assertEqual(sent["variables"]["labels"], {"some": {"name": {"eqIgnoreCase": "Spool"}}})
        self.assertIn("labels: $labels", sent["query"])
        self.assertEqual(self.drafts(), ["linear-eng-1.json"])

        seen = []

        def answer(url, headers, payload):
            seen.append(urllib.parse.parse_qs(urllib.parse.urlsplit(url).query)["jql"][0])
            return {"issues": [], "isLast": True}

        args = self.args()
        args[1] = 'so "called" \\'
        self.jira(answer, *args)
        self.jira(answer)
        self.assertEqual(seen, [
            'project = PROJ AND statusCategory != Done AND labels = "so \\"called\\" \\\\" ORDER BY key ASC',
            "project = PROJ AND statusCategory != Done ORDER BY key ASC"])

    def test_a_look_that_finds_nothing_says_what_is_there(self):
        self.assertEqual(self.linear()["note"], "No open issue of ENG in Linear has the label “spool”.")
        self.assertEqual(self.linear(open_=False)["note"], "ENG has no open issue in Linear that this key can see.")
        with self.assertRaisesRegex(adapter.Refused, "this key sees no team called ENG in Linear"):
            self.linear(team=None)
        self.assertEqual(len(self.asked), 1)
        self.assertIsNone(self.linear(linear_node("ENG-1", "t", labels=[LABEL]))["note"])
        out = self.jira(lambda *_: {"issues": [], "isLast": True}, *self.args())
        self.assertIn("No open issue of PROJ in Jira has the label “spool”", out["note"])

    def test_a_duplicate_is_closed(self):
        node = linear_node("ENG-1", "t", state=("Duplicate", "duplicate"), labels=[LABEL])
        self.assertEqual(self.counts(self.cli(self.args(), pages(linear_page([node])))), {})

    def test_a_jira_description_loses_nothing(self):
        def text(words, href=None, **more):
            marks = [{"type": "strong"}] + ([{"type": "link", "attrs": {"href": href}}] if href else [])
            return {"type": "text", "text": words, "marks": marks, **more}

        def part(kind, **attrs):
            return {"type": kind, "attrs": attrs}

        def line(*parts):
            return {"type": "paragraph", "content": list(parts)}

        site = "https://example.com"
        self.assertEqual(adapter.adf({"type": "doc", "version": 1, "content": [
            line(text("Keep column A"), {"type": "hardBreak"}, text("Drop column B")),
            line(text("Match "), part("inlineCard", url=f"{site}/list"), text(".")),
            line(text("Follow "), text("the ", f"{site}/rules"), text("rules", f"{site}/rules"), text(", not "),
                 text("those", f"{site}/old"), text("these", f"{site}/new")),
            line(text(f"{site}/a", f"{site}/a"), text(" "), text("example.com", f"{site}/"), text(" "),
                 text("ada@example.com", "mailto:ada@example.com")),
            line(text("Ask "), part("mention", id="1", text="@Ada"), text(" before "),
                 part("date", timestamp="1798675200000"), text(" "), part("status", text="BLOCKED"), text(" "),
                 part("emoji", shortName=":warning:", text="⚠️"), part("emoji", shortName=":ship:")),
            {"type": "paragraph"},
            part("blockCard", data={"url": f"{site}/card"}),
            part("embedCard", url=f"{site}/board", layout="center"),
            {"type": "expand", "attrs": {"title": "More"}, "content": [line(text("inside"))]},
            {"type": "mediaSingle", "content": [part("media", type="file", id="9", alt="table.png")]},
            {"type": "mediaSingle", "content": [part("media", type="file", id="9")]},
            line(text("last"), part("newKind"), part("date", timestamp="soon"))]}).split("\n"), [
                "Keep column A", "Drop column B",
                f"Match {site}/list.",
                f"Follow the rules ({site}/rules), not those ({site}/old)these ({site}/new)",
                f"{site}/a example.com ada@example.com",
                "Ask @Ada before 2026-12-31 BLOCKED ⚠️:ship:",
                "",
                f"{site}/card",
                f"{site}/board",
                "More", "inside", "",
                "[media: table.png]", "", "[media]", "",
                "last[newKind][date]"])
        for nothing in (None, "", {"type": "doc", "version": 1}, {"type": "doc", "version": 1, "content": []}):
            self.assertEqual(adapter.adf(nothing), "")

    @unittest.skipUnless(ENGINE, "set SPOOL_BIN for native queue inspect")
    def test_each_draft_passes_queue_inspect(self):
        pool = self.root / "pool.json"
        pool.write_text(json.dumps({
            "version": 1, "default": "solo",
            "groups": {"offline": {"billing": "local", "slots": 1, "limit": 10}},
            "resources": {"worker": {"group": "offline", "command": ["never-run"],
                                     "units": 1, "context_bytes": 8192}},
            "actions": {"solo": {"writer": "worker"}}}), encoding="utf-8")
        stdin = pages(
            linear_page([linear_node("ENG-1", "one", "do it", ("To Do", "unstarted"), [LABEL])]),
            jira_page([jira_issue("PROJ-1", "two", "do that", ("To Do", "new"), [LABEL])]))
        self.cli(self.args(), stdin)
        spool = str(Path(ENGINE).resolve())
        env = dict(os.environ, HOME=str(self.root))
        for file in sorted(self.out.glob("*.json")):
            with self.subTest(file=file.name):
                ret = subprocess.run([spool, "--pool", str(pool), "queue", "inspect", str(file)],
                                     capture_output=True, timeout=15, env=env)
                self.assertEqual(ret.returncode, 0, ret.stderr)
                reply = json.loads(ret.stdout)
                self.assertTrue(reply["definition_sha256"])
                self.assertTrue(reply["input_sha256"])


if __name__ == "__main__":
    unittest.main()
