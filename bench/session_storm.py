"""The storm of `storm.py` for a loop that offers jobs and starts sessions in the cloud for them.

A session draws on somebody's plan, so none may start twice for one job, also when Spool is killed
while it starts. What sessions hand in is good, wrong, changes files of others or never comes, and
some repair it after a while.
Nothing is asked and nothing starts: GitHub, the agents and the maker of the sessions are stand-ins.

    cargo build
    python3 -B bench/session_storm.py --seconds 600

It takes the same options and ends in the same way as `storm.py`. When all of Spool is killed, some
minutes or hours go by for it at once, since it looks after a session only every five minutes."""

import calendar
from collections import Counter
import fcntl
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import time

import storm

OFFERS = storm.GITHUB.with_name("github_offers.py")

# One stand-in knows the requests of the loop, and the other one issues and what answers them.
ROUTE = r'''import json
argv, said = sys.argv[1:], " ".join(sys.argv[1:])
number = argv[2] if argv[0] == "pr" else next((one[7:] for one in argv if one.startswith("number=")), "")
if "open: pullRequests(" in said:
    sys.exit(print(json.dumps(dict(data=dict(repository=dict(nameWithOwner="acme/app", open=dict(nodes=[]), merged=dict(nodes=[])))))))
theirs = argv[0] == "issue" or "DELETE" in argv or number in json.loads((root / "offers/pulls").read_text())
theirs |= argv[:2] == ["pr", "list"] and "--head" not in argv or "label=" in said or ":pullRequest(number:" in said
stand_in = root / ("offers/bin/gh" if theirs else "bin/github.py")
'''

# What a maker answers: whether a session starts, how it goes and that it stops.
MAKER = r'''
import fcntl, json, os, random, sys, time
from pathlib import Path
box, name, action = Path(sys.argv[1]), sys.argv[2], sys.argv[-1]
if action == "--probe":
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready", billing_class="subscription",
                          target=dict(kind="hosted_session", provider="claude"))))
    sys.exit()
job, luck = json.load(sys.stdin), random.random()
lock = open(box / "sessions.lock", "w")
fcntl.flock(lock, fcntl.LOCK_EX)

def answer(state, **more):
    print(json.dumps(dict(version=1, state=state, **more)))
    sys.exit()

if action == "start":
    if luck < .08:
        answer("refused", why="The plan is used up.")
    session = f"session_{os.urandom(4).hex()}"
    kind = random.choices(("good", "bad", "wrong", "stray", "nothing"), (70, 7, 8, 5, 10))[0]
    about = dict(id=session, job=job["job"], task=job["task"], commit=job["commit"], kind=kind,
                 due=time.time() + random.uniform(2, 25), state="working")
    (box / "sessions" / session).write_text(json.dumps(about))
    with open(box / "started", "a") as log:
        print(json.dumps(dict(job=job["job"], id=session)), file=log)
    if luck < .16:
        # It did start, and nobody hears of it.
        sys.exit("The connection was lost.")
    time.sleep(random.random())
    answer("started", id=session, url=f"https://claude.ai/code/{session}")
path = box / "sessions" / job["id"]
session = json.loads(path.read_text())
if action == "stop":
    path.write_text(json.dumps(dict(session, state="stopped")))
    answer("stopped")
link = f"https://github.com/acme/app/pull/{session['pull']}" if "pull" in session else None
answer("working" if session["state"] == "working" else "ended", **(dict(pull_request=link) if link else {}))
'''


def faults(started, pulls, main):
    """What must not be, from each start of a session, the `pulls` that sessions opened, each with
    the function that it adds and what that is, and how often each function is on `main`."""
    starts = Counter(one["job"] for one in started)
    found = [f"{job} started {times} sessions" for job, times in starts.items() if times > 1]
    for number, pull in pulls.items():
        if pull["state"] == "MERGED" and pull["name"] not in main:
            found.append(f"g_{pull['name']} of #{number} was merged and is lost")
        if pull["state"] == "MERGED" and pull["kind"] != "good":
            found.append(f"#{number} was merged, and is {pull['kind']}")
    return found


class SessionStorm(storm.Storm):
    areas = 30

    def github(self):
        super().github()
        offers = self.box / "offers"
        (offers / "bin").mkdir(parents=True)
        shutil.copy(OFFERS, offers / "bin/gh")
        for name in ("hub.git", "issues", "ci"):
            (offers / name).symlink_to(self.box / name)
        (offers / "pulls").write_text("{}")
        (offers / "number").write_text("1000")
        if self.squash:
            (offers / "squash").touch()
        if self.way == "queue":
            (offers / "queue").write_text("[]")
        gh = self.box / "bin/gh"
        gh.write_text(gh.read_text().replace('stand_in = root / "bin/github.py"\n', ROUTE))
        (self.box / "sessions").mkdir()
        self.room = self.box / "room"
        self.git("clone", "-q", str(self.hub), str(self.room))

    def factory(self):
        super().factory()
        (self.home / "maker.py").write_text(MAKER)
        pool, program = [json.loads((self.home / name).read_text()) for name in ("pool.json", "improve.json")]
        for name in ("sky", "sea"):
            command = [sys.executable, "-I", str(self.home / "maker.py"), str(self.box), name]
            pool["groups"][name] = {"billing": "subscription", "slots": 4, "limit": 1000000}
            pool["resources"][name] = {"group": name, "units": 1, "context_bytes": 65536, "probe": True, "command": command,
                                       "target": {"kind": "hosted_session", "provider": "claude"}}
        program.update(offer=12, cloud=["sky", "sea"], backlog=2)
        (self.home / "pool.json").write_text(json.dumps(pool))
        (self.home / "improve.json").write_text(json.dumps(program))

    def blow(self):
        # The first session of a short storm shall not be a matter of luck.
        until = time.time() + 60
        while not (self.box / "started").exists() and time.time() < until:
            self.keep_up()
            time.sleep(.2)
        super().blow()

    def kill(self):
        if self.luck.random() < .5:
            return super().kill()
        # What one of them starts at the last moment goes too.
        for _ in range(3):
            self.end_all()
            time.sleep(.1)
        self.count["killed"] += 1
        self.pass_by(self.luck.choice((60, 300, 600, 900, 7 * 3600)))

    def pass_by(self, seconds):
        """So much time goes by while nothing of Spool runs: all that is on record is as much older."""
        def older(value):
            if isinstance(value, dict):
                return {name: older(one) for name, one in value.items()}
            if isinstance(value, list):
                return [older(one) for one in value]
            # Nothing else that is kept is as large as a time.
            return value - seconds if type(value) is int and 1_500_000_000 < value < 3_000_000_000 else value

        def earlier(stamp):
            at = calendar.timegm(time.strptime(stamp[0], "%Y-%m-%dT%H:%M:%SZ"))
            return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(at - seconds))

        for path in [*self.home.glob(".spool/improve/*/progress.json"), self.home / ".spool/capacity.json"]:
            if path.exists():
                path.write_text(json.dumps(older(json.loads(path.read_text()))))
        with self.alone():
            issues = self.box / "issues"
            issues.write_text(re.sub(r"20\d\d-\d\d-\d\dT\d\d:\d\d:\d\dZ", earlier, issues.read_text()))

    def line(self):
        super().line()
        self.answers()
        for path in sorted((self.box / "sessions").iterdir()):
            with open(self.box / "sessions.lock", "w") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                session = json.loads(path.read_text())
                if session["state"] == "working" and time.time() > session["due"]:
                    self.work(session)
                    path.write_text(json.dumps(session))

    def work(self, session):
        """A session does what it does, and half of those that are wrong come back to it."""
        if "pull" in session:
            self.repair(session)
        elif session["kind"] != "nothing":
            session["pull"] = self.hand_in(session)
        if session["kind"] in ("good", "nothing") or self.luck.random() < .5:
            session["state"] = "ended"
        session["due"] = time.time() + 20

    def answers(self):
        """GitHub's merge queue for what sessions handed in."""
        queue = self.box / "offers/queue"
        for number in json.loads(queue.read_text()) if queue.exists() else []:
            with self.alone():
                queue.write_text(json.dumps([one for one in json.loads(queue.read_text()) if one != number]))
                pull = json.loads((self.box / "offers/pulls").read_text())[str(number)]
                merge = [sys.executable, "-B", self.box / "offers/bin/gh", "pr", "merge", str(number),
                         "--match-head-commit", pull["headRefOid"], "--from-queue"]
                if self.luck.random() < .3 or subprocess.run(merge, capture_output=True).returncode:
                    self.count["given_back"] += 1

    def hand_in(self, session):
        """A session opens a pull request for its job, which names the files and the issue."""
        task, kind, name = session["task"], session["kind"], session["id"].split("_")[1]
        issue = int(re.search(r"/spool-(\d+)`", task)[1])
        code, module = re.search(r"`(part\d+/(m\d+)\.py)`", task).groups()
        self.git("fetch", "-q", "origin", cwd=self.room)
        # Some take in what came since.
        self.git("checkout", "-q", "-B", name, self.luck.choice((session["commit"], "origin/main")), cwd=self.room)
        code, test = self.room / code, self.room / f"tests/test_{module}.py"
        bad = f"\n\nBAD_{name} = 1\n" * (kind == "bad")
        code.write_text(f"{code.read_text()}\n\ndef g_{name}(x):\n    return x + {2 if kind == 'wrong' else 1}\n{bad}")
        test.write_text(f"{test.read_text()}\n\nclass T_{name}(unittest.TestCase):\n    def test_it(self):\n"
                        f"        self.assertEqual({module}.g_{name}(1), 2)\n")
        if kind == "stray":
            (self.room / "README.md").write_text(name)
        link = "https://github.com/acme/app"
        about = dict(title=f"Add g_{name} to {module}", author=dict(login="op"), headRefName=f"claude/spool-{issue}",
                     isCrossRepository=False, isDraft=False, state="OPEN", mergeCommit=None, name=name,
                     closingIssuesReferences=[dict(number=issue, url=f"{link}/issues/{issue}")])
        with self.alone():
            counted = self.box / "offers/number"
            number = json.loads(counted.read_text()) + 1
            counted.write_text(str(number))
            self.send(number, kind, url=f"{link}/pull/{number}", number=number, **about)
        return number

    def repair(self, session):
        """The same pull request with one commit more, as it should have been."""
        name = session["id"].split("_")[1]
        self.git("checkout", "-q", name, cwd=self.room)
        code = self.room / re.search(r"`(part\d+/m\d+\.py)`", session["task"])[1]
        code.write_text(code.read_text().replace(f"\n\nBAD_{name} = 1\n", "").replace("return x + 2", "return x + 1"))
        (self.room / "README.md").unlink(missing_ok=True)
        session["kind"] = "good"
        with self.alone():
            self.send(session["pull"], "good")

    def send(self, of, kind, **about):
        pulls = json.loads((self.box / "offers/pulls").read_text())
        pull = pulls.setdefault(str(of), about)
        if pull["state"] != "OPEN":
            return
        self.git("add", "-A", cwd=self.room)
        self.git("commit", "-qm", f"{pull['title']}, {kind}", cwd=self.room)
        self.git("push", "-q", "origin", f"HEAD:refs/pull/{of}/head", cwd=self.room)
        pull.update(kind=kind, headRefOid=self.git("rev-parse", "HEAD", cwd=self.room).stdout.strip())
        (self.box / "offers/pulls").write_text(json.dumps(pulls))
        with open(self.box / "wrote", "a") as log:
            print(json.dumps(dict(name=pull["name"], kind=kind)), file=log)

    def report(self, rest):
        report, pulls = super().report(rest), json.loads((self.box / "offers/pulls").read_text())
        started, main = storm.lines(self.box / "started"), self.main()
        report.update(sessions=len(started), handed_in=len(pulls), answers_merged=sum(pull["state"] == "MERGED" for pull in pulls.values()))
        report["faults"] += faults(started, pulls, main)
        return report


if __name__ == "__main__":
    sys.exit(storm.main(kind=SessionStorm, about=__doc__))
