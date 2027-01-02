"""Let the improvement loop work through a storm, and say what went wrong.

Its agents fail now and then, people push to the same files and change their issues, GitHub does
not always answer, and Spool is killed at random. Everybody but Spool is a stand-in on this
computer, so it needs no account and no network.

    cargo build
    python3 -B bench/storm.py --seconds 600

It ends with 1 if a change was lost or got in twice, if a wrong one got in, if a good one was
blamed for a check or left out, if an issue was closed without its change, or if the loop did not
come to rest.
Then its folder stays for a look. `--seed` picks the weather of an earlier storm again, but not the
exact moments."""

import argparse
from collections import Counter
from contextlib import contextmanager
import fcntl
import json
import os
from pathlib import Path
import random
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

# Seconds between two of these, on average.
KILL, PUSH, PERSON, LINE, SAY = 15, 20, 4, 8, 20
# How long the loop may take to send everything once all is calm. It looks at GitHub every 20
# seconds, and may have to look for several causes there, one after the other.
REST = 1200
GITHUB = Path(__file__).parent.parent / "tests/support/github.py"

# Every change adds one function with a name of its own. So it is easy to say where it went.
WORKER = r'''
import json, os, random, re, sys, time
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit()
job, luck = json.load(sys.stdin), random.random()
files, goal = job["files"], job.get("goal", "")
time.sleep(random.random() * .4)

def reply(brief, **edits):
    print(json.dumps(dict(brief=brief, edits=edits)))
    sys.exit()

if luck < .03:
    sys.exit("segmentation fault")
if luck < .06:
    sys.exit(print("Sure! Here is the change:\n```python\nprint(1)\n```"))
code = [name for name in files if re.fullmatch(r"part\d+/m\d+\.py", name)]
tests = [name for name in files if re.fullmatch(r"tests/test_m\d+\.py", name)]
diffs = [name for name in files if name.endswith(".diff")]
if "areas.json" in files:
    # Somebody has to say where an issue belongs, or split it. Each part builds on the one before.
    wanted = re.findall(r"(g_\w+) to (m\d+)", files["issue.txt"].splitlines()[0]) or [("", "none")]
    parts = [dict(area=area, what=f"Add {name} to {area}.", after=[n][:n]) for n, (name, area) in enumerate(wanted)]
    reply("It fits there.", **{"area.json": json.dumps(dict(parts=parts) if len(parts) > 1 else dict(area=wanted[0][1]))})
if diffs and not code:
    # A judge reads what landed, and now and then finds a fault that is none.
    read = {name: max(files[name].splitlines(), key=len) for name in diffs}
    faults = [dict(change=random.choice(diffs), input="x is None", wrong="It raises a TypeError, and did not before.")]
    reply("Read.", **{"faults.json": json.dumps(dict(read=read, faults=faults if random.random() < .05 else []))})
if len(code) != 1 or len(tests) != 1 or luck < .11:
    reply("Nothing to do.")
asked = re.search(r"Yours is part \d+: \"Add g_([0-9a-f]{8}) to", goal) or \
    re.search(r"Somebody asked for what is quoted here[^\"]*\"Add g_([0-9a-f]{8}) to", goal)
name = asked[1] if asked else os.urandom(4).hex()
# Its own test finds what is `wrong`. Only the check of everything finds what is `bad`.
kind = "wrong" if luck < .18 else "bad" if luck < .18 + float(sys.argv[2]) else "good"
with open(sys.argv[1], "a") as log:
    print(json.dumps(dict(name=name, kind=kind, asked=bool(asked), at=time.time())), file=log)
module = code[0][:-3].split("/")[1]
made = f"\n\ndef g_{name}(x):\n    return x + {2 if kind == 'wrong' else 1}\n"
made += f"\n\nBAD_{name} = 1\n" * (kind == "bad")
test = f"\n\nclass T_{name}(unittest.TestCase):\n    def test_it(self):\n        self.assertEqual({module}.g_{name}(1), 2)\n"
reply(f"Add g_{name} to {module}. It was missing.", **{code[0]: files[code[0]] + made, tests[0]: files[tests[0]] + test})
'''

# What the whole project must not hold.
WHOLE = '''import pathlib, sys
bad = [str(path) for path in pathlib.Path(".").glob("part*/m*.py") if "BAD_" in path.read_text()]
sys.exit(f"These hold what no computer there takes: {bad}" if bad else 0)
'''

# GitHub fails or is slow now and then, and does one thing after the other.
ROUGH = r'''#!/usr/bin/env python3
import fcntl, os, random, sys, time
from pathlib import Path
root, luck = Path(sys.argv[0]).parent.parent, random.random()
if (root / "rough").exists() and luck < .03:
    sys.exit("HTTP 502: Bad Gateway (https://api.github.com/graphql)")
if (root / "rough").exists() and luck < .05:
    time.sleep(3)
lock = open(root / "lock", "w")
fcntl.flock(lock, fcntl.LOCK_EX)
os.set_inheritable(lock.fileno(), True)
stand_in = root / "bin/github.py"
os.execv(sys.executable, [sys.executable, "-B", str(stand_in), *sys.argv[1:]])
'''


def lines(path):
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


def faults(wrote, log, main, people, still, rest):
    """What must not be. `wrote` has what each agent made, `log` what the loop says became of it,
    `main` how often each function is there, `people` what they did with issues, `still` the
    numbers of those that are open, and `rest` why the loop is not at rest."""
    found = [rest] if rest else []
    kinds = {}
    for made in wrote:
        kinds.setdefault(made["name"], set()).add(made["kind"])
    found += [f"g_{name} is there {times} times" for name, times in main.items() if times > 1]
    found += [f"g_{name} is there, and is wrong" for name in main if "good" not in kinds.get(name, ())]
    for change in log:
        name = re.search(r"g_([0-9a-f]{8})", change.get("title") or "")
        name, state, why = name and name[1], change["state"], change.get("why") or ""
        # What still waits to go out is not lost.
        if state == "landed" and name and name not in main and not rest:
            found.append(f"g_{name} landed in {change['job']} and is lost")
        if state == "broke" and "failed" in why and kinds.get(name) == {"good"}:
            found.append(f"g_{name} is good and was blamed: {why}")
        # Everybody adds to the end of a file, and all of that can stay. With an issue that
        # somebody closed it says so.
        if state == "overtaken" and not why:
            found.append(f"g_{name} was left out because of what others added")
    issues = {}
    for did in people:
        issues.setdefault(did["number"], []).append(did)
    for number, did in issues.items():
        if number not in still and did[-1]["what"] != "close":
            found += [f"issue {number} is closed without g_{name}" for name in did[0]["names"] if name not in main]
    return found


class Storm:
    areas = 12

    def __init__(self, box, spool, seed, seconds, bad=None):
        self.box, self.luck, self.seconds = box, random.Random(seed), seconds
        self.home, self.app, self.hub, self.other = [box / name for name in ("home", "app", "hub.git", "other")]
        for path in (self.home, box / "bin"):
            path.mkdir(parents=True)
        # Under a name of its own, so a storm never ends another factory on this computer.
        self.spool = box / "spool"
        shutil.copy2(spool, self.spool)
        self.env = {name: value for name, value in os.environ.items() if not name.startswith("SPOOL_")}
        self.env.update(XDG_CONFIG_HOME=str(box / "config"), XDG_CACHE_HOME=str(box / "cache"),
                        PATH=f"{box / 'bin'}{os.pathsep}{os.environ['PATH']}")
        self.count, self.made, self.running = Counter(), 0, {}
        # With an odd seed only GitHub knows what is bad, and the search takes far longer.
        self.here = seed % 2 == 0
        self.bad = (.03 if self.here else .005) if bad is None else bad
        # How `main` takes requests: as they are, only with its newest commit, or one after the other.
        self.way = self.luck.choice(("plain", "strict", "queue"))
        self.squash = self.luck.random() < .4
        self.project()
        self.github()
        self.factory()

    def git(self, *args, cwd=None, check=True):
        who = ["-c", "user.name=Ann", "-c", "user.email=ann@localhost", "-c", "commit.gpgsign=false"]
        return subprocess.run(["git", *who, *args], cwd=cwd or self.app, check=check, capture_output=True, text=True)

    @contextmanager
    def alone(self):
        """GitHub does one thing after the other."""
        with open(self.box / "lock", "w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            yield

    def project(self):
        """Some small modules, each with a test, and a check of everything."""
        (self.app / "tests").mkdir(parents=True)
        (self.app / "tests/__init__.py").touch()
        for n in range(self.areas):
            (self.app / f"part{n}").mkdir()
            (self.app / f"part{n}/__init__.py").touch()
            (self.app / f"part{n}/m{n}.py").write_text("def f(x):\n    return x\n")
            (self.app / f"tests/test_m{n}.py").write_text(
                f"import unittest\nfrom part{n} import m{n}\n\n\nclass T(unittest.TestCase):\n"
                f"    def test_f(self):\n        self.assertEqual(m{n}.f(1), 1)\n")
        (self.app / "whole.py").write_text(WHOLE)
        groups = [{"id": "unit", "run": ["python3", "-B", "-m", "unittest", "discover", "-s", "tests", "-t", "."],
                   "needs": ["**/*.py"]}]
        if self.here:
            groups.append({"id": "whole", "run": ["python3", "-B", "whole.py"], "needs": ["**/*.py"]})
        (self.app / "checks.json").write_text(json.dumps({"version": 1, "tools": [["python3", "--version"]], "groups": groups}))
        self.git("init", "-q", "-b", "main")
        self.git("add", "-A")
        self.git("commit", "-qm", "Start")
        self.git("clone", "-q", "--bare", str(self.app), str(self.hub))
        self.git("clone", "-q", str(self.hub), str(self.other))
        self.git("remote", "add", "origin", str(self.hub))

    def github(self):
        shutil.copy(GITHUB, self.box / "bin/github.py")
        (self.box / "bin/gh").write_text(ROUGH)
        (self.box / "bin/gh").chmod(0o755)
        (self.box / "issues").write_text("[]")
        link = {"detailsUrl": "https://github.com/acme/app/actions/runs/1/job/22"} if self.here else {}
        (self.box / "ci").write_text(json.dumps([{"name": "whole", "with": ["part*/m*.py", "BAD_"], **link}]))
        (self.box / "said22").write_text("\u2717 whole 0.1 s\nIt holds what no computer there takes.")
        (self.box / "rough").touch()
        if self.way != "plain":
            (self.box / self.way).write_text("The head branch is not up to date with the base branch.")
        if self.squash:
            (self.box / "squash").write_text("GraphQL: Merge commits are not allowed on this repository. (mergePullRequest)")

    def factory(self):
        (self.home / "worker.py").write_text(WORKER)
        command = [sys.executable, "-I", str(self.home / "worker.py"), str(self.box / "wrote"), str(self.bad)]
        agents = ("ann", "bob")
        pool = {"version": 1, "default": "ann", "actions": {name: {"writer": name} for name in agents},
                "groups": {name: {"billing": "local", "slots": 3, "limit": 1000000} for name in agents},
                "resources": {name: {"group": name, "units": 1, "context_bytes": 262144, "probe": True, "command": command}
                              for name in agents}}
        areas = [{"id": f"m{n}", "files": [f"part{n}/m{n}.py"], "tests": [f"tests/test_m{n}.py"],
                  "test": ["python3", "-B", "-m", "unittest", f"tests.test_m{n}"]} for n in range(self.areas)]
        program = {"version": 1, "repo": "../app", "aim": "", "budget": 1000000, "backlog": 6, "issues": "agent ready",
                   "ship": {"every_minutes": 0}, "areas": areas}
        (self.home / "pool.json").write_text(json.dumps(pool))
        (self.home / "improve.json").write_text(json.dumps(program))

    def ask(self, *args):
        try:
            done = subprocess.run([self.spool, *args], cwd=self.home, env=self.env, capture_output=True, text=True, timeout=60)
            return json.loads(done.stdout)
        except (subprocess.TimeoutExpired, ValueError):
            return {}

    def start(self, name):
        args = {"shift": ["queue", "work", "--live"], "loop": ["improve", "run", "improve.json", "--interval-seconds", "2"]}[name]
        out = open(self.box / f"{name}.txt", "a")
        self.running[name] = subprocess.Popen([self.spool, *args, "--for-seconds", "36000"], cwd=self.home, env=self.env,
                                              stdout=out, stderr=out, start_new_session=True)

    def there(self, name=None):
        """Also those that the loop or a shift started by itself."""
        args = {"shift": "queue work", "loop": "improve run", None: ""}[name]
        found = subprocess.run(["pgrep", "-f", f"^{re.escape(str(self.spool))} {args}"], capture_output=True, text=True)
        return [int(pid) for pid in found.stdout.split()]

    def keep_up(self):
        for name in ("shift", "loop"):
            if name in self.running:
                self.running[name].poll()
            if not self.there(name):
                self.count["started"] += 1
                self.start(name)

    def kill(self):
        found = self.there(self.luck.choice(("shift", "loop")))
        if not found:
            return
        pid = self.luck.choice(found)
        # Sometimes all that it started goes with it.
        whole = self.luck.random() < .5 and os.getpgid(pid) == pid
        (os.killpg if whole else os.kill)(pid, signal.SIGKILL)
        self.count["killed"] += 1
        time.sleep(self.luck.random() * 2)

    def push(self):
        """Somebody else adds a function too, or edits the file where the loop writes."""
        self.git("fetch", "-q", "origin", cwd=self.other)
        self.git("checkout", "-q", "-B", "main", "origin/main", cwd=self.other)
        n, name = self.luck.randrange(self.areas), os.urandom(4).hex()
        path = self.other / f"part{n}/m{n}.py"
        text = path.read_text()
        if self.luck.random() < .5:
            path.write_text(f"{text}\n\ndef h_{name}(x):\n    return x\n")
        else:
            path.write_text(text.replace("def f(x):\n", f"def f(x):\n    # {name}\n", 1))
        self.git("commit", "-qam", f"By a person: {name}", cwd=self.other)
        if self.git("push", "-q", "origin", "main", cwd=self.other, check=False).returncode == 0:
            self.count["pushed"] += 1

    def person(self):
        """Somebody opens an issue, or changes one that is open."""
        stamp = lambda ahead=0: time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + ahead))
        label = lambda at: dict(createdAt=at, label=dict(name="agent ready"), actor=dict(login="op"))
        with self.alone():
            issues = json.loads((self.box / "issues").read_text())
            issue = self.luck.choice(issues) if issues else None
            what = self.luck.choices(("open", "close", "unlabel", "assign", "edit", "label"), (60, 10, 10, 5, 10, 5))[0]
            labels = issue["labels"]["nodes"] if issue else []
            if what == "open" or not issue:
                what, areas = "open", self.luck.sample(range(self.areas), self.luck.choices((1, 2, 3), (8, 1, 1))[0])
                self.made += 1
                # With the name of an area as a label, nobody has to say where it belongs.
                labels = ["agent ready"] + [f"m{areas[0]}"] * (len(areas) == 1 and self.luck.random() < .6)
                title = "Add " + " and ".join(f"g_{os.urandom(4).hex()} to m{n}" for n in areas)
                issue = dict(number=100 + self.made, title=title, bodyText="It is missing.", lastEditedAt=None,
                             authorAssociation="OWNER", author=dict(login="op"), assignees=dict(nodes=[]),
                             labels=dict(nodes=[dict(name=name) for name in labels]), comments=dict(nodes=[]),
                             named=dict(nodes=[]), timelineItems=dict(nodes=[label(stamp())]))
                issues.append(issue)
            elif what == "close":
                issues.remove(issue)
            elif what == "unlabel":
                labels[:] = [one for one in labels if one["name"] != "agent ready"]
            elif what == "assign":
                issue["assignees"]["nodes"] = [dict(login="eve")]
            elif what == "edit":
                issue.update(bodyText=issue["bodyText"] + " And soon.", lastEditedAt=stamp())
            else:
                if dict(name="agent ready") not in labels:
                    labels.append(dict(name="agent ready"))
                issue["timelineItems"]["nodes"].append(label(stamp(1)))
            (self.box / "issues.new").write_text(json.dumps(issues))
            (self.box / "issues.new").replace(self.box / "issues")
            with open(self.box / "people", "a") as log:
                names = re.findall(r"g_(\w+)", issue["title"])
                print(json.dumps(dict(number=issue["number"], what=what, names=names)), file=log)

    def line(self):
        """What GitHub's merge queue does: it merges a request, or gives it back."""
        with self.alone():
            for path in self.box.glob("request*"):
                request = json.loads(path.read_text())
                head = request.get("queued")
                if request["state"] != "OPEN" or not head:
                    continue
                now = self.git("rev-parse", request["headRefName"], cwd=self.hub).stdout.strip()
                merge = [sys.executable, "-B", self.box / "bin/github.py", "pr", "merge", str(request["number"]),
                         "--match-head-commit", head, "--from-queue"]
                if now != head or self.luck.random() < .3 or subprocess.run(merge, capture_output=True).returncode:
                    self.count["given_back"] += 1
                    path.write_text(json.dumps({**request, "queued": False}))

    def say(self, status):
        delivery = status.get("delivery") or {}
        now = {name: status.get(name) for name in ("landed", "nothing", "broke", "overtaken", "trouble") if status.get(name)}
        now.update(merged=delivery.get("merged"), stage=delivery.get("stage"), why=delivery.get("why"),
                   waits=delivery.get("waits"))
        print(f"{time.time() - self.begin:5.0f} s  {json.dumps(now)}  {dict(self.count)}", file=sys.stderr, flush=True)

    def blow(self):
        self.begin = time.time()
        what = {self.kill: KILL, self.push: PUSH, self.person: PERSON, self.line: LINE,
                lambda: self.say(self.ask("improve", "status")): SAY}
        when = lambda every: time.time() + self.luck.uniform(.3, 1.7) * every
        due = {act: when(every) for act, every in what.items()}
        while time.time() - self.begin < self.seconds:
            self.keep_up()
            for act, every in what.items():
                if time.time() > due[act]:
                    act()
                    due[act] = when(every)
            time.sleep(.3)

    def calm(self):
        """All is well again and nothing new begins. Why the loop is not at rest after a while, if so."""
        (self.box / "rough").unlink()
        self.ask("improve", "pause")
        end, said = time.time() + REST, 0
        while time.time() < end:
            self.keep_up()
            self.line()
            status = self.ask("improve", "status")
            delivery = status.get("delivery") or {}
            if status and not status.get("open") and delivery.get("stage") == "idle" and not delivery.get("waits"):
                self.say(status)
                return None
            if time.time() > said + SAY:
                self.say(status)
                said = time.time()
            time.sleep(2)
        return f"The loop is not at rest after {REST} seconds: {delivery.get('why') or delivery.get('stage')}"

    def end_all(self):
        for pid in self.there():
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass

    def end(self):
        for _ in range(2):
            self.end_all()
        for program in self.running.values():
            program.wait()

    def main(self):
        """How often each function is on `main`."""
        show = lambda *args: self.git(*args, cwd=self.hub).stdout
        names = [name for name in show("ls-tree", "-r", "--name-only", "main").splitlines() if re.match(r"part\d+/m", name)]
        return Counter(re.findall(r"^def g_(\w+)", "\n".join(show("show", f"main:{name}") for name in names), re.M))

    def report(self, rest):
        main = self.main()
        log = json.loads(next(self.home.glob(".spool/improve/*/progress.json")).read_text())["log"]
        wrote, people = lines(self.box / "wrote"), lines(self.box / "people")
        still = {issue["number"] for issue in json.loads((self.box / "issues").read_text())}
        closed = {did["number"] for did in people} - still - {did["number"] for did in people if did["what"] == "close"}
        state = Counter(change["state"] for change in log)
        return {"way": self.way, "squash": self.squash, "seconds": self.seconds, "landed": state["landed"], "in_main": len(main), "blamed": state["broke"],
                "overtaken": state["overtaken"], "issues_closed": len(closed), **self.count, "faults": faults(wrote, log, main, people, still, rest)}


def main(argv=None, kind=Storm, about=__doc__):
    parser = argparse.ArgumentParser(description=about, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--spool", type=Path, default=GITHUB.parents[2] / "target/debug/spool", help="the program to try")
    parser.add_argument("--seconds", type=float, default=600, help="how long the storm lasts")
    parser.add_argument("--seed", type=int, default=random.randrange(10**6), help="picks the weather")
    parser.add_argument("--bad", type=float, help="the share of changes that only the check of everything finds")
    args = parser.parse_args(argv)
    box = Path(tempfile.mkdtemp(prefix="spool-storm-")).resolve()
    storm = kind(box, args.spool, args.seed, args.seconds, args.bad)
    try:
        storm.blow()
        rest = storm.calm()
    finally:
        storm.end()
    report = {"seed": args.seed, **storm.report(rest)}
    print(json.dumps(report, indent=2))
    if report["faults"]:
        print(f"All that it left is in {box}", file=sys.stderr)
        return 1
    shutil.rmtree(box)
    return 0


if __name__ == "__main__":
    sys.exit(main())
