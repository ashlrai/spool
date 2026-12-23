"""Give changes that landed once more, to several ways of working, and count who gets them right.

    python3 bench/ways.py SPOOL FACTORY PROJECT tasks.json OUT \\
        --ways opus,agy,opus:agy,opus+tools --until claude-week=60

tasks.json is a list of {"commit", "goal", "files", "tests", "run"}: a change in PROJECT, what it
was to do, the files it wrote or needed, the test files that came with it, and the command that
runs those. A way gets the files from before, the goal and the new tests, which it cannot
change. It has one try, and `spool prove` decides.

A way is a worker in FACTORY/pool.json. READER:WRITER lets one plan and another write. With
+tools an agent works in a copy of the project, whose history ends before the change.

This asks real agents and uses up your plans. It stops once a limit named by --until is used up
to that many percent. The same command goes on where it stopped, and tells the result so far.
FACTORY stays as it is, except that an old reading of its limits is renewed.
"""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import math
from pathlib import Path
import statistics
import subprocess
from threading import Lock
import time

GOAL = """Write the change to this project that is described here. The test files already have its tests, and
they stay as they are.

"""
TRIES = 3


def load(path):
    return json.loads(path.read_text(encoding="utf-8"))


def save(path, value):
    path.write_text(json.dumps(value, indent=2), encoding="utf-8")


def git(folder, *words):
    return subprocess.run(["git", "-C", folder, *words], stdout=subprocess.PIPE, check=True).stdout


def place(project, commit, names, folder):
    for name in names:
        # A test file can be new.
        if git(project, "ls-tree", "--name-only", commit, "--", name):
            path = folder / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(git(project, "show", f"{commit}:{name}"))


def prepare(args, task, way, home):
    """A factory for one job, with nothing in it but this way."""
    before = git(args.project, "rev-parse", task["commit"] + "^").decode().strip()
    # Only what led to the change. Who can read the history would find the answer in the rest.
    history = home.parents[1] / "history"
    if not history.exists():
        git(args.project, "init", "-q", "--bare", "-b", "main", history)
        git(args.project, "push", "-q", "--no-verify", history, before + ":refs/heads/main")
    whole = load(args.factory / "pool.json")
    names = way.replace("+", "-").split(":")
    pool = dict(version=1, default="way", actions=dict(way=dict(readers=names[:-1], writer=names[-1])), groups={}, resources={})
    if "check_inside" in whole:
        pool["check_inside"] = whole["check_inside"]
    for name in way.split(":"):
        worker, tools, _ = name.partition("+tools")
        resource = pool["resources"][name.replace("+", "-")] = dict(whole["resources"][worker])
        if tools:
            resource["command"] = [*resource["command"], "--project", str(history), "--at", before]
        group = whole["groups"][resource["group"]]
        pool["groups"][resource["group"]] = dict(slots=1, limit=100, billing=group["billing"])
    home.mkdir(parents=True, exist_ok=True)
    save(home / "pool.json", pool)
    place(args.project, before, task["files"] + task["tests"], home / "old")
    place(args.project, before, task["files"], home / "source")
    place(args.project, task["commit"], task["tests"], home / "source")
    tests = [word for name in task["tests"] for word in ("--test-file", name)]
    save(home / "mission.json", dict(
        version=1, family="way", goal=GOAL + task["goal"],
        root="source", files=task["files"] + task["tests"], writable=task["files"], attempts=1,
        budget=sum(pool["resources"][name]["units"] for name in names), timeout_ms=3_600_000,
        verify=[str(args.spool), "prove", "--original", str(home / "old"), "--project", str(history), "--at", before,
                "--memory", str(args.out / "memory"), *tests, "--", *task["run"]]))


def record(home):
    return home / ".spool/runs/way/record.json"


def outcome(home):
    """Whether the change passed, the seconds of all calls and their tokens. None without an answer."""
    if not record(home).exists():
        return None
    events = [(event["event"], event["detail"]) for event in load(record(home))["events"]]
    told = [name for name, _ in events]
    if not {"check", "proposal_rejected", "edit_rejected"} & set(told):
        return None
    tokens = [detail.get("tokens") for name, detail in events if name == "reply"]
    return dict(passed=any(name == "check" and detail["passed"] for name, detail in events),
                seconds=sum(detail["elapsed_ms"] for name, detail in events if name == "joined") / 1000,
                tokens=None if None in tokens else sum(tokens))


def homes(args, task, way):
    return [args.out / task["commit"][:12] / way.replace(":", "-then-") / str(n) for n in range(1, TRIES + 1)]


def known(args, task, way):
    return next(filter(None, map(outcome, homes(args, task, way))), None)


def reached(args):
    """Why nothing more may be asked, if so."""
    for more in ([], ["--refresh"]):
        done = subprocess.run([args.spool, "usage", "--json", *more], cwd=args.factory, stdout=subprocess.PIPE)
        windows = json.loads(done.stdout)["windows"]
        rows = {name: windows[name] for name in args.until}
        if all((row["valid_until"] or 0) > time.time() for row in rows.values()):
            over = [name for name, row in rows.items() if 100 * row["used"] >= args.until[name] * row["limit"]]
            return f"{over[0]} is used up to {args.until[over[0]]:g}%." if over else None
    return "Spool cannot read how much of " + " and ".join(rows) + " is used."


def ask(args, task, way):
    """One job, unless it is done or a limit is reached."""
    if known(args, task, way):
        return
    # Who stopped without an answer is asked again by the next command.
    home = next((home for home in homes(args, task, way) if not record(home).exists()), None)
    args.stop = args.stop or reached(args)
    if args.stop or not home:
        return
    with args.turn:
        prepare(args, task, way, home)
    done = subprocess.run([args.spool, "run", "mission.json", "--id", "way", "--allow", "subscription", "--json"],
                          cwd=home, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    if not record(home).exists():
        args.stop = way + " cannot begin. " + done.stdout.decode()


def share(passed, all):
    """With where the true share lies with 95% certainty (Wilson)."""
    p, z = passed / all, 1.96
    middle, spread = p + z * z / (2 * all), z * math.sqrt(p * (1 - p) / all + z * z / (4 * all * all))
    low, high = ((middle + side * spread) / (1 + z * z / all) for side in (-1, 1))
    return f"{passed} of {all} = {p:.0%} [{low:.0%} to {high:.0%}]"


def chance(a, b):
    """How often a coin would tell two ways at least this far apart."""
    n = a + b
    return min(1, 2 * sum(math.comb(n, k) for k in range(min(a, b) + 1)) / 2 ** n)


def report(args, tasks):
    """Only the changes that every way has answered, so all had the same ones."""
    rows = [[known(args, task, way) for way in args.ways] for task in tasks]
    rows = [row for row in rows if all(row)]
    lines = [f"{len(rows)} of {len(tasks)} changes were answered by all {len(args.ways)} ways."]
    for n, way in enumerate(args.ways if rows else ()):
        mine, first = [row[n] for row in rows], [row[0] for row in rows]
        tokens = [each["tokens"] for each in mine if each["tokens"] is not None]
        lines.append(f"{way}: {share(sum(each['passed'] for each in mine), len(mine))},"
                     f" {statistics.median(each['seconds'] for each in mine):.0f} s"
                     + (f", {statistics.median(tokens):.0f} tokens" if tokens else ""))
        mute = sum(record(home).exists() and not outcome(home) for task in tasks for home in homes(args, task, way))
        if mute:
            lines.append(f"  {mute} jobs ended without an answer")
        if n:
            more, less = (sum(a["passed"] > b["passed"] for a, b in zip(*pair)) for pair in ((mine, first), (first, mine)))
            lines.append(f"  {more} that {args.ways[0]} missed, and {less} the other way round (p = {chance(more, less):.2f})")
    return "\n".join(lines)


def limits(text):
    return {name: float(share) for name, share in (each.split("=") for each in text.split(","))}


def main():
    options = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ("spool", "factory", "project", "tasks", "out"):
        options.add_argument(name, type=lambda text: Path(text).resolve())
    options.add_argument("--ways", type=lambda text: text.split(","), required=True)
    options.add_argument("--until", type=limits, required=True, metavar="LIMIT=PERCENT,...")
    options.add_argument("--at-once", type=int, default=2)
    args = options.parse_args()
    args.stop, args.turn, tasks = None, Lock(), load(args.tasks)
    with ThreadPoolExecutor(args.at_once) as threads:
        # Change by change, so that a stop leaves few that only some have answered.
        for done in [threads.submit(ask, args, task, way) for task in tasks for way in args.ways]:
            done.result()
    print(report(args, tasks))
    if args.stop:
        print(f"Stopped: {args.stop} The same command goes on.")


if __name__ == "__main__":
    main()
