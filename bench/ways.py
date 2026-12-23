"""Give changes that landed once more, to several ways of working, and count who gets them right.

    python3 bench/ways.py SPOOL FACTORY PROJECT tasks.json OUT \\
        --ways opus,agy,opus:agy,opus+tools --until claude-week=60

tasks.json is a list of {"commit", "goal", "files", "tests", "run"}: a change in PROJECT, what it
was to do, the files it wrote or needed, the test files that came with it, and the command that
runs those. A way gets the files from before, the goal and the new tests, which it cannot
change. It has one try, and `spool prove` decides.

A way is a worker in FACTORY/pool.json. READER:WRITER lets one plan and another write. With
+tools an agent works in a copy of the project, whose history ends before the change.
Quote --ways 'opus+tools,one+tools&two+tools' to compare a solo writer with two writers.
For a way with several writers, give each task a "parts" list of {"goal", "files"} objects
in writers' order. These are the plan: each part gets its own goal and owns a separate
set of writable files. All parts together must cover the task's files. Spool runs them
side by side as capacity allows, then proves their combined change with the same tests
as the solo ways. Seconds are the sum of call durations, not time on the clock.

This asks real agents and uses up your plans. It stops once a limit named by --until is used up
to that many percent. The same command goes on where it stopped, and tells the result so far.
FACTORY stays as it is, except that an old reading of its limits is renewed.
"""

import argparse
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
import json
import math
from pathlib import Path
import re
import statistics
import subprocess
import sys
from threading import Lock
import time

GOAL = """Write the change to this project that is described here. The test files already have its tests, and
they stay as they are.

"""
TRIES = 3
BATCH = "parts"
CHANGED = """import hashlib, json, pathlib, sys
before = json.loads(sys.argv[1])
sys.exit(not any(hashlib.sha256(pathlib.Path(name).read_bytes()).hexdigest() != digest
                 for name, digest in before.items()))
"""
ASSEMBLED = """import json, pathlib, sys
sys.stdin.read()
print(json.dumps(dict(brief="Combined the planned writes.", edits=json.loads(pathlib.Path(sys.argv[1]).read_text()))))
"""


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


def parts(task, way):
    writers = way.split("&")
    plan = task.get("parts")
    if not 2 <= len(writers) <= 16 or any(not re.fullmatch(r"[A-Za-z0-9_-]{1,96}(?:\+tools)?", w) for w in writers):
        raise ValueError(f"{way}: name 2 to 16 project or text workers, without readers")
    if not isinstance(plan, list) or len(plan) != len(writers):
        raise ValueError(f"{way}: give each writer one task part")
    seen = set()
    for part in plan:
        if (not isinstance(part, dict) or not isinstance(part.get("goal"), str) or not part["goal"].strip()
                or not isinstance(part.get("files"), list) or not part["files"]
                or any(not isinstance(name, str) for name in part["files"])):
            raise ValueError(f"{way}: each part needs a goal and writable files")
        files = set(part["files"])
        if files & seen or len(files) != len(part["files"]):
            raise ValueError(f"{way}: each writable file belongs to one part")
        seen.update(files)
    if seen != set(task["files"]) or seen.intersection(task["tests"]):
        raise ValueError(f"{way}: parts must cover the writable files, never the tests")
    return zip(writers, plan)


def add_worker(pool, whole, name, key, history, before, *, shared=False):
    worker, tools, _ = name.partition("+tools")
    resource = pool["resources"][key] = dict(whole["resources"][worker])
    if tools:
        resource["command"] = [*resource["command"], "--project", str(history), "--at", before]
    group = whole["groups"][resource["group"]]
    pool["groups"][resource["group"]] = dict(slots=group["slots"] if shared else 1, limit=100, billing=group["billing"])
    return resource["units"]


def prepare(args, task, way, home):
    """A factory for one job, with nothing in it but this way."""
    before = git(args.project, "rev-parse", task["commit"] + "^").decode().strip()
    # Only what led to the change. Who can read the history would find the answer in the rest.
    history = home.parents[1] / "history"
    if not history.exists():
        git(args.project, "init", "-q", "--bare", "-b", "main", history)
        git(args.project, "push", "-q", "--no-verify", history, before + ":refs/heads/main")
    whole = load(args.factory / "pool.json")
    pool = dict(version=1, default="way", actions={}, groups={}, resources={})
    if "check_inside" in whole:
        pool["check_inside"] = whole["check_inside"]
    home.mkdir(parents=True, exist_ok=True)
    place(args.project, before, task["files"] + task["tests"], home / "old")
    place(args.project, before, task["files"], home / "source")
    place(args.project, task["commit"], task["tests"], home / "source")
    tests = [word for name in task["tests"] for word in ("--test-file", name)]
    mission = dict(
        version=1, family="way", goal=GOAL + task["goal"],
        root="source", files=task["files"] + task["tests"], writable=task["files"], attempts=1,
        timeout_ms=3_600_000,
        verify=[str(args.spool), "prove", "--original", str(home / "old"), "--project", str(history), "--at", before,
                "--memory", str(args.out / "memory"), *tests, "--", *task["run"]])
    if "&" in way:
        prepare_parts(task, way, home, pool, whole, history, before, mission)
        mission["budget"] = 1
    else:
        names = way.replace("+", "-").split(":")
        pool["actions"]["way"] = dict(readers=names[:-1], writer=names[-1])
        mission["budget"] = sum(add_worker(pool, whole, name, key, history, before)
                                for name, key in zip(way.split(":"), names))
    save(home / "pool.json", pool)
    save(home / "mission.json", mission)


def prepare_parts(task, way, home, pool, whole, history, before, mission):
    jobs = []
    for n, (worker, part) in enumerate(parts(task, way), 1):
        key = f"writer-{n}"
        budget = add_worker(pool, whole, worker, key, history, before, shared=True)
        pool["actions"][key] = dict(writer=key)
        name = f"{key}.json"
        files = part["files"]
        original = {file: sha256((home / "source" / file).read_bytes()).hexdigest() for file in files}
        goal = mission["goal"] + "\nYour part of the plan:\n" + part["goal"]
        verify = [sys.executable, "-I", "-S", "-c", CHANGED, json.dumps(original)]
        save(home / name, dict(mission, goal=goal, writable=files, budget=budget, verify=verify))
        jobs.append(dict(id=key, mission=name, action=key))

    pool["actions"]["way"] = dict(writer="assembly")
    group = next(name for n in range(len(pool["groups"]) + 1)
                 if (name := f"assembly-{n}") not in pool["groups"])
    pool["groups"][group] = dict(slots=1, limit=1, billing="local")
    pool["resources"]["assembly"] = dict(group=group, units=1, context_bytes=1_048_576,
        command=[sys.executable, "-I", "-S", "-c", ASSEMBLED, str(home / "edits.json")])
    save(home / "batch.json", dict(version=1, jobs=jobs))


def record(home, run="way"):
    return home / ".spool/runs" / run / "record.json"


def attempted(home):
    return record(home).exists() or (home / "batch.json").exists()


def events_of(paths):
    return [(e["event"], e["detail"]) for path in paths for e in load(path)["events"]]


def call_totals(events):
    tokens = [detail.get("tokens") for name, detail in events if name == "reply"]
    return dict(seconds=sum(detail["elapsed_ms"] for name, detail in events if name == "joined") / 1000,
                tokens=None if None in tokens else sum(tokens))


def outcome(home):
    """Whether the change passed, the seconds of all calls and their tokens. None without an answer."""
    if (home / "batch.json").exists():
        result = home / "result.json"
        return load(result) if result.exists() else None
    return proof_outcome(home)


def proof_outcome(home):
    if not record(home).exists():
        return None
    events = events_of([record(home)])
    told = [name for name, _ in events]
    if not {"check", "proposal_rejected", "edit_rejected"} & set(told):
        return None
    return dict(passed=any(name == "check" and detail["passed"] for name, detail in events),
                **call_totals(events))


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


def run(args, home, *words):
    return subprocess.run([args.spool, *words, "--allow", "subscription", "--json"],
                          cwd=home, capture_output=True, text=True)


def multiwriter(args, home):
    jobs = load(home / "batch.json")["jobs"]
    done = run(args, home, "batch", "batch.json", "--id", BATCH, "--jobs", str(len(jobs)))
    if not done.stdout.strip():
        return done
    states = {job["id"]: job["status"] for job in json.loads(done.stdout)["jobs"]}
    paths = [record(home, f"{BATCH}-{job['id']}") for job in jobs]
    if any(state == "failed" for state in states.values()):
        save(home / "result.json", dict(passed=False, **call_totals(events_of(p for p in paths if p.exists()))))
    elif len(states) == len(jobs) and all(states.get(job["id"]) == "verified" for job in jobs):
        edits = {}
        for job, path in zip(jobs, paths):
            for file in load(home / job["mission"])["writable"]:
                data = (path.parent / "candidate" / file).read_bytes()
                if data != (home / "source" / file).read_bytes():
                    edits[file] = data.decode("utf-8")
        save(home / "edits.json", edits)
        done = run(args, home, "run", "mission.json", "--id", "way", "--action", "way")
        if result := proof_outcome(home):
            save(home / "result.json", dict(passed=result["passed"], **call_totals(events_of(paths))))
    return done


def ask(args, task, way):
    """One job, unless it is done or a limit is reached."""
    if known(args, task, way):
        return
    # Who stopped without an answer is asked again by the next command.
    home = next((home for home in homes(args, task, way) if not attempted(home)), None)
    args.stop = args.stop or reached(args)
    if args.stop or not home:
        return
    with args.turn:
        prepare(args, task, way, home)
    done = multiwriter(args, home) if "&" in way else run(args, home, "run", "mission.json", "--id", "way")
    if not outcome(home) and not record(home).exists():
        args.stop = way + " cannot begin. " + done.stdout + done.stderr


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
        mute = sum(attempted(home) and not outcome(home) for task in tasks for home in homes(args, task, way))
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
    for way in args.ways:
        if "&" in way:
            for task in tasks:
                try:
                    parts(task, way)
                except ValueError as err:
                    options.error(str(err))
    with ThreadPoolExecutor(args.at_once) as threads:
        # Change by change, so that a stop leaves few that only some have answered.
        for done in [threads.submit(ask, args, task, way) for task in tasks for way in args.ways]:
            done.result()
    print(report(args, tasks))
    if args.stop:
        print(f"Stopped: {args.stop} The same command goes on.")


if __name__ == "__main__":
    main()
