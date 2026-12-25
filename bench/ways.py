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

Use --report-only instead of --until to inspect saved attempts as JSON without running
anything. Recorded outcomes and joined call durations are not a wall-time or learning receipt.
"""

import argparse
from contextlib import ExitStack
import errno
import os
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
import json
import math
from pathlib import Path
import re
import statistics
import stat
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
    return proof_from_events(events_of([record(home)]))


def proof_from_events(events):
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


# Report only the evidence already present. A missing file is not proof no call ran.
SAVED_LIMIT = 16 * 1024 * 1024


# Unsupported platforms fail closed; no pathname fallback or alias-following open.
SAVED_DESCRIPTOR_IO = (os.name == "posix" and all(hasattr(os, flag) for flag in
    ("O_DIRECTORY", "O_NOFOLLOW", "O_NONBLOCK", "O_CLOEXEC", "geteuid"))
    and os.open in os.supports_dir_fd and os.stat in os.supports_dir_fd
    and os.stat in os.supports_follow_symlinks)


def saved_json(root, path):
    """Read a bounded, stable, singly linked file beneath owned directory descriptors."""
    if not SAVED_DESCRIPTOR_IO:
        return "unsupported", None

    def unique(pairs):
        value = {}
        for key, item in pairs:
            if key in value:
                raise ValueError("duplicate JSON key")
            value[key] = item
        return value

    def directory_identity(info):
        return (info.st_dev, info.st_ino, info.st_mode, info.st_uid)

    def file_identity(info):
        return (info.st_dev, info.st_ino, info.st_mode, info.st_uid, info.st_gid, info.st_nlink,
                info.st_size, info.st_mtime_ns, info.st_ctime_ns)

    seen_file = False
    try:
        if not root.is_absolute():
            return "invalid", None
        relative = path.relative_to(root)
        if not relative.parts or any(x in (".", "..") for x in (*root.parts[1:], *relative.parts)):
            return "invalid", None
        uid = os.geteuid()
        dir_flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK
        file_flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK
        with ExitStack() as close:
            # Walk from the absolute anchor, not a pathname containing unverified ancestors.
            directory = os.open(root.anchor, dir_flags)
            close.callback(os.close, directory)
            chain = []
            device = None
            root_depth = len(root.parts) - 1
            for depth, name in enumerate((*root.parts[1:], *relative.parts[:-1]), 1):
                child = os.open(name, dir_flags, dir_fd=directory)
                close.callback(os.close, child)
                info = os.fstat(child)
                identity = directory_identity(info)
                if identity != directory_identity(os.stat(name, dir_fd=directory, follow_symlinks=False)):
                    return "invalid", None
                if depth == root_depth:
                    device = info.st_dev
                if depth >= root_depth and (info.st_uid != uid or info.st_mode & 0o022
                                             or info.st_dev != device):
                    return "invalid", None
                chain.append((directory, name, child, identity))
                directory = child
            # Never treat the filesystem anchor itself as an output directory.
            if device is None:
                return "invalid", None

            def stable_directories():
                return all(directory_identity(os.fstat(fd)) == identity ==
                           directory_identity(os.stat(name, dir_fd=parent, follow_symlinks=False))
                           for parent, name, fd, identity in chain)

            name = relative.parts[-1]
            info = os.stat(name, dir_fd=directory, follow_symlinks=False)
            seen_file = True
            identity = file_identity(info)
            if (not stat.S_ISREG(info.st_mode) or info.st_uid != uid or info.st_nlink != 1
                    or info.st_dev != device or info.st_size > SAVED_LIMIT or info.st_mode & 0o022):
                return "invalid", None
            file = os.open(name, file_flags, dir_fd=directory)
            close.callback(os.close, file)
            # Reject a path swapped to a link, FIFO, different file or directory before reading.
            if (file_identity(os.fstat(file)) != identity or not stable_directories()
                    or file_identity(os.stat(name, dir_fd=directory, follow_symlinks=False)) != identity):
                return "invalid", None
            data = bytearray()
            while len(data) <= SAVED_LIMIT:
                block = os.read(file, min(65536, SAVED_LIMIT + 1 - len(data)))
                if not block:
                    break
                data.extend(block)
            if (len(data) != info.st_size or len(data) > SAVED_LIMIT
                    or file_identity(os.fstat(file)) != identity or not stable_directories()
                    or file_identity(os.stat(name, dir_fd=directory, follow_symlinks=False)) != identity):
                return "invalid", None
        return "read", json.loads(data, object_pairs_hook=unique)
    except FileNotFoundError:
        return ("invalid" if seen_file else "missing"), None
    except OSError as error:
        return ("invalid" if error.errno in (errno.ELOOP, errno.ENOTDIR) else "unreadable"), None
    except (ValueError, UnicodeError, RecursionError):
        return "invalid", None


def saved_events(root, path):
    state, data = saved_json(root, path)
    if state != "read":
        return state, None
    try:
        entries = data["events"]
        if type(entries) is not list:
            raise ValueError("events must be a list")
        events = []
        for entry in entries:
            name, detail = entry["event"], entry["detail"]
            if type(name) is not str or type(detail) is not dict:
                raise ValueError("event shape")
            if name == "joined" and (type(detail["elapsed_ms"]) is not int or not 0 <= detail["elapsed_ms"] < 2**64):
                raise ValueError("elapsed time")
            if name == "reply" and detail.get("tokens") is not None and (
                    type(detail["tokens"]) is not int or not 0 <= detail["tokens"] < 2**64):
                raise ValueError("tokens")
            if name == "check" and type(detail["passed"]) is not bool:
                raise ValueError("proof")
            events.append((name, detail))
        return "read", events
    except (TypeError, KeyError, ValueError):
        return "invalid", None


def saved_attempt(args, home, way):
    paths = [record(home)]
    outcome_state = "missing"
    passed = None
    diagnostics = {}
    if "&" in way:
        state, batch = saved_json(args.out, home / "batch.json")
        diagnostics["batch"] = state
        if state == "read":
            try:
                jobs = batch["jobs"]
                ids = [job["id"] for job in jobs]
                expected = [f"writer-{n}" for n in range(1, len(way.split("&")) + 1)]
                if type(jobs) is not list or ids != expected:
                    raise ValueError("job IDs")
                paths += [record(home, f"{BATCH}-{job_id}") for job_id in ids]
            except (TypeError, KeyError, ValueError):
                diagnostics["batch"] = "invalid"
        state, result = saved_json(args.out, home / "result.json")
        diagnostics["result"] = state
        if state == "read":
            if type(result) is dict and type(result.get("passed")) is bool:
                passed, outcome_state = result["passed"], "conclusive"
            else:
                diagnostics["result"] = "invalid"
    events = []
    assembly = None
    component_answers = []
    for n, path in enumerate(paths):
        state, found = saved_events(args.out, path)
        diagnostics[f"record-{n}"] = state
        if state == "read":
            events.extend(found)
            if n == 0:
                assembly = found
            else:
                answer = proof_from_events(found)
                if answer is not None:
                    component_answers.append(answer["passed"])
    if "&" not in way and assembly is not None:
        answer = proof_from_events(assembly)
        if answer is not None:
            passed, outcome_state = answer["passed"], "conclusive"
        else:
            outcome_state = "inconclusive"
    elif "&" in way:
        if passed is not None and diagnostics["batch"] != "read":
            passed, outcome_state = None, "invalid"
        elif passed is not None:
            assembly_answer = proof_from_events(assembly) if assembly is not None else None
            if passed is True and (not assembly_answer or assembly_answer["passed"] is not True
                    or len(component_answers) != len(way.split("&")) or not all(component_answers)):
                passed, outcome_state = None, "invalid"
            elif passed is False and ((assembly_answer and assembly_answer["passed"] is True)
                    or not ((assembly_answer and assembly_answer["passed"] is False) or False in component_answers)):
                passed, outcome_state = None, "invalid"
        elif passed is None and any(state == "read" for state in diagnostics.values()):
            outcome_state = "inconclusive"
    if any(state in ("invalid", "unreadable", "unsupported") for state in diagnostics.values()):
        passed, outcome_state = None, next(state for state in ("unsupported", "invalid", "unreadable")
                                           if state in diagnostics.values())
    joins = [detail["elapsed_ms"] for name, detail in events if name == "joined"]
    replies = [detail.get("tokens") for name, detail in events if name == "reply"]
    known = [value for value in replies if value is not None]
    return dict(state=outcome_state, passed=passed, files=diagnostics,
                observed_joined_ms=sum(joins) if joins else None, observed_tokens=sum(known) if known else None,
                replies_with_unknown_tokens=replies.count(None),
                # Even a fully readable artifact does not establish all calls were recorded.
                usage_complete=False)


def saved_report(args, tasks):
    """No writes or agent calls: enumerate saved attempts, not a trial receipt."""
    if not SAVED_DESCRIPTOR_IO:
        raise ValueError("report-only requires descriptor-relative, non-following file reads on this platform")
    if type(tasks) is not list or not tasks:
        raise ValueError("tasks must be a nonempty list")
    commits = [task.get("commit") if type(task) is dict else None for task in tasks]
    if any(type(commit) is not str or not re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", commit)
           for commit in commits) or len({commit[:12] for commit in commits}) != len(commits):
        raise ValueError("tasks need unique full commit IDs and 12-character output prefixes")
    worker = r"[A-Za-z0-9_-]{1,96}(?:\+tools)?"
    if (not args.ways or any(not (re.fullmatch(rf"{worker}(?::{worker})*", way)
                    or re.fullmatch(rf"{worker}(?:&{worker}){{1,15}}", way)) for way in args.ways)
            or len({way.replace(":", "-then-").casefold() for way in args.ways}) != len(args.ways)):
        raise ValueError("ways need safe unique output names")
    assigned = {}
    for commit, task in zip(commits, tasks):
        assigned[commit] = {way: [saved_attempt(args, home, way) for home in homes(args, task, way)]
                            for way in args.ways}
    shared = []
    for arms in assigned.values():
        row = [next((attempt["passed"] for attempt in arms[way] if attempt["state"] == "conclusive"), None)
               for way in args.ways]
        if all(answer is not None for answer in row):
            shared.append(row)
    # Readable, first conclusive answer only; counts are diagnostics, not acceptance.
    paired = {way: dict(passed=sum(row[n] for row in shared), answered=len(shared))
              for n, way in enumerate(args.ways)}
    summary = {}
    for way in args.ways:
        attempts = [attempt for arms in assigned.values() for attempt in arms[way]]
        first = [next((a["passed"] for a in arms[way] if a["state"] == "conclusive"), None)
                 for arms in assigned.values()]
        summary[way] = dict(assigned=len(tasks), first_readable_passed=sum(v is True for v in first),
            first_readable_failed=sum(v is False for v in first), without_readable_answer=first.count(None),
            attempt_states={state: sum(a["state"] == state for a in attempts) for state in
                            ("missing", "invalid", "unreadable", "unsupported", "inconclusive", "conclusive")},
            observed_joined_ms=sum(a["observed_joined_ms"] for a in attempts if a["observed_joined_ms"] is not None)
                                if any(a["observed_joined_ms"] is not None for a in attempts) else None,
            observed_tokens=sum(a["observed_tokens"] for a in attempts if a["observed_tokens"] is not None)
                                if any(a["observed_tokens"] is not None for a in attempts) else None,
            usage_complete=False)
    return dict(kind="saved artifact inventory; not an execution or learning receipt",
                assigned=assigned, summary=summary, shared_readable_answers=paired, usage_complete=False,
                elapsed_wall_seconds=None, actual_cost=None, snapshot_consistent=False)


def limits(text):
    return {name: float(share) for name, share in (each.split("=") for each in text.split(","))}


def main():
    options = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ("spool", "factory", "project", "tasks", "out"):
        options.add_argument(name, type=lambda text: Path(text).resolve())
    options.add_argument("--ways", type=lambda text: text.split(","), required=True)
    options.add_argument("--until", type=limits, metavar="LIMIT=PERCENT,...")
    options.add_argument("--report-only", action="store_true", help="read saved attempts without running anything")
    options.add_argument("--at-once", type=int, default=2)
    args = options.parse_args()
    if args.until is None and not args.report_only:
        options.error("--until is required unless --report-only is used")
    tasks = load(args.tasks)
    if args.report_only:
        try:
            print(json.dumps(saved_report(args, tasks), indent=2))
        except ValueError as error:
            options.error(str(error))
        return
    args.stop, args.turn = None, Lock()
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
