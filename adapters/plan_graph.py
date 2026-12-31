#!/usr/bin/env python3
"""Run a big task as jobs that wait for each other, several at once.

A planner, often an agent, writes the plan. It can only name what you allowed:

    {"version": 1, "jobs": [
      {"id": "parser", "family": "code", "goal": "Accept an empty line.",
       "files": ["parse.py"], "writable": ["parse.py"], "check": "parser", "budget": 2},
      {"id": "printer", "family": "code", "goal": "Print an empty line.",
       "files": ["show.py"], "writable": ["show.py"], "check": "printer", "budget": 2},
      {"id": "together", "family": "code", "goal": "Make both work together.",
       "writable": ["parse.py", "show.py"], "check": "all", "budget": 4,
       "after": ["parser", "printer"]}]}

You write the limits. Paths start at the limits file, and those of `files` at `root`:

    {"version": 1, "root": "project", "budget": 12, "full_check": "all",
     "files": ["parse.py", "show.py", "test_all.py"], "writable": ["parse.py", "show.py"],
     "checks": {"parser": ["python3", "-c", "import parse; assert parse.lines('') == []"],
                "printer": ["python3", "-c", "import show; assert show.lines([]) == ''"],
                "all": ["python3", "-m", "unittest", "test_all"]}}

`verify_files`, `timeout_ms`, `allow_resources`, `requires` and `public` may stand there too
and go into every mission. A job without `files` gets all of them. The last job is the one
that puts the work together: it waits for all others and runs `full_check`.

If a job fails, send it back: `spool queue revise big-parser --id big-parser-2 "..."`. Once that
passes, it counts in place of the first one. In the plan, what has not begun can change, come or
go, and what failed can go too.

    python3 adapters/plan_graph.py plan.json --limits limits.json
    python3 adapters/plan_graph.py plan.json --limits limits.json --id big --out runs --step
    python3 adapters/plan_graph.py plan.json --limits limits.json --id big --out runs --step --submit

The first only reads the plan. The second says what the next step would add, and the third
adds it. Repeat the third while `spool queue work` runs. Only the queue says that a job is
verified. Your files are read once, when the run begins, and never changed. When the last job
has passed, `result` names a folder with the files it was checked on, and `land` is the command
that makes a commit of each job on a branch. Give it in your project, in the folder that is
`root` in the limits. Without Git, or to have all of it as one change, give this there:

    git -C runs/big diff --no-index base result | git apply -p2
"""

import argparse
import hashlib
import json
from pathlib import Path
import re
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile
from types import SimpleNamespace

if not globals().get("READY"):
    import runpy

    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((k, _runtime[k]) for k in ("canonical", "decode_object", "read_upto"))

MAX = 2 * 1024 * 1024
# A patch holds whole files, and JSON may write one byte as six.
MAX_REPLY = 16 * MAX
RUN = re.compile(r"[a-z0-9](?:[a-z0-9-]{0,46}[a-z0-9])?")
# Without a hyphen, so the last one in the name of a queue job ends the name of its run.
JOB = re.compile(r"[a-z0-9_]{1,32}")
NAME = re.compile(r"[A-Za-z0-9_-]{1,96}")
DONE = {"verified", "already_passing"}
FAILED = {"failed", "unanswered", "abandoned", "cancelled"}
HASHES = ("input_sha256", "pool_sha256", "definition_sha256")
EXTRA = ("timeout_ms", "allow_resources", "requires", "public")


class Refused(ValueError):
    pass


class Misfit(ValueError):
    pass


def need(ok, why):
    if not ok:
        raise Refused(why)


def strings(value):
    return type(value) is list and all(type(x) is str and x and "\0" not in x for x in value)


def whole(value, low, high):
    return type(value) is int and low <= value <= high


def fields(data, what, required, optional=()):
    need(type(data) is dict, f"{what} has to be a JSON object")
    for name in required:
        need(name in data, f"{what} has no `{name}`")
    for name in data:
        need(name in required or name in optional, f"{what} has a field nobody knows: `{name}`")


def load(path, what):
    def fail(*_):
        raise Refused(f"cannot read {what}: it has to be one JSON object of at most 2 MiB")

    try:
        with open(path, "rb") as stream:
            raw = read_upto(stream, MAX)
    except OSError as error:
        raise Refused(f"cannot read {what}: {error.strerror}") from None
    data = decode_object(raw, MAX, fail, catch=True)
    need(type(data.get("version")) is int and data["version"] == 1, f"{what} is not version 1")
    return data


def source_path(name):
    """The same rule as the engine has for the files of a mission."""
    return "\\" not in name and name.isprintable() and all(
        part not in ("", ".", "..") and part.lower() != ".git" for part in name.split("/")
    )


def file_list(value, what):
    need(strings(value) and value, f"{what} has to be a list of file names")
    need(len(set(value)) == len(value), f"{what} names a file twice")
    for name in value:
        need(source_path(name), f"{what} may not name {name!r}")
    return value


def read_limits(path):
    data = load(path, "the limits")
    fields(
        data,
        "the limits",
        ("version", "root", "files", "writable", "checks", "full_check", "budget"),
        ("verify_files", *EXTRA),
    )
    files = file_list(data["files"], "`files` of the limits")
    need(len(files) <= 512, "the limits allow more than 512 files")
    writable = file_list(data["writable"], "`writable` of the limits")
    need(set(writable) <= set(files), "`writable` of the limits names a file that `files` has not")
    checks = data["checks"]
    need(type(checks) is dict and checks, "`checks` of the limits has to name a check")
    for name, command in checks.items():
        need(NAME.fullmatch(name), f"the check {name!r} needs a name of letters and digits")
        need(strings(command) and command, f"the check {name} has to be a list of words")
    need(
        type(data["full_check"]) is str and data["full_check"] in checks,
        "`full_check` has to be the name of one of the `checks`",
    )
    need(whole(data["budget"], 1, 2**32 - 1), "`budget` of the limits has to be a number of units")
    need(type(data["root"]) is str and data["root"], "`root` of the limits has to be a folder")
    extra = {name: data[name] for name in EXTRA if name in data}
    if "verify_files" in data:
        need(strings(data["verify_files"]), "`verify_files` has to be a list of file names")
        extra["verify_files"] = [str(path.parent / name) for name in data["verify_files"]]
    return SimpleNamespace(
        root=path.parent / data["root"],
        files=files,
        writable=writable,
        checks=checks,
        full=data["full_check"],
        budget=data["budget"],
        extra=extra,
        said=data,
    )


def read_job(data, limits):
    fields(
        data,
        "a job of the plan",
        ("id", "family", "goal", "writable", "check", "budget"),
        ("files", "after", "attempts"),
    )
    name = data["id"]
    need(
        type(name) is str and JOB.fullmatch(name),
        f"the job {name!r} needs a name of up to 32 small letters, digits and underscores",
    )
    need(type(data["family"]) is str and NAME.fullmatch(data["family"]), f"{name} needs a family")
    need(type(data["goal"]) is str and data["goal"].strip(), f"{name} needs a goal")
    files = file_list(data.get("files", limits.files), f"`files` of {name}")
    writable = file_list(data["writable"], f"`writable` of {name}")
    for file in files:
        need(file in limits.files, f"{name} reads {file}, which the limits do not allow")
    for file in writable:
        need(file in limits.writable, f"{name} writes {file}, which the limits do not allow")
        need(file in files, f"{name} writes {file}, which its `files` do not have")
    check = data["check"]
    need(type(check) is str and check in limits.checks, f"{name} asks for a check you do not have")
    need(whole(data["budget"], 1, 2**32 - 1), f"{name} needs a budget of at least one unit")
    need(whole(data.get("attempts", 1), 1, 8), f"{name} may have 1 to 8 attempts")
    after = data.get("after", [])
    need(strings(after) and len(set(after)) == len(after), f"`after` of {name} has to name jobs")
    return SimpleNamespace(
        id=name,
        files=files,
        writable=writable,
        check=check,
        budget=data["budget"],
        after=after,
        mission={
            "version": 1,
            "family": data["family"],
            "root": "files",
            "goal": data["goal"],
            "files": files,
            "writable": writable,
            "verify": limits.checks[check],
            "budget": data["budget"],
            "attempts": data.get("attempts", 1),
            **limits.extra,
        },
    )


def ordered(jobs):
    """The jobs with the ones they wait for in front, and all that each has behind it."""
    order, behind, left = [], {}, dict(jobs)
    while left:
        free = [job for job in left.values() if all(name in behind for name in job.after)]
        if not free:
            # Everybody left waits for somebody left, so any walk along `after` comes back.
            walk = [next(iter(left))]
            while len(set(walk)) == len(walk):
                walk.append(next(name for name in left[walk[-1]].after if name in left))
            circle = walk[walk.index(walk[-1]) :]
            raise Refused("these jobs wait for each other: " + ", then ".join(circle))
        for job in free:
            behind[job.id] = set(job.after).union(*(behind[name] for name in job.after))
            order.append(job)
            del left[job.id]
    return order, behind


def read_plan(path, limits):
    data = load(path, "the plan")
    fields(data, "the plan", ("version", "jobs"))
    listed = data["jobs"]
    need(type(listed) is list and 1 <= len(listed) <= 32, "a plan has 1 to 32 jobs")
    jobs = {}
    for item in listed:
        job = read_job(item, limits)
        need(job.id not in jobs, f"the plan has two jobs called {job.id}")
        jobs[job.id] = job
    for job in jobs.values():
        for name in job.after:
            need(name in jobs, f"{job.id} waits for {name}, which the plan does not have")
    order, behind = ordered(jobs)
    for at, one in enumerate(order):
        for two in order[at + 1 :]:
            both = sorted(set(one.writable) & set(two.writable))
            need(
                not both or one.id in behind[two.id],
                f"{one.id} and {two.id} both write {', '.join(both)}, "
                "and neither waits for the other",
            )
    last = listed[-1]["id"]
    alone = [job.id for job in order if job.id != last and job.id not in behind[last]]
    need(
        not alone,
        f"the last job has to put everything together, and {last} does not wait for "
        + ", ".join(alone),
    )
    need(
        jobs[last].check == limits.full,
        f"the last job has to run your full check, {limits.full}, "
        f"and {last} runs {jobs[last].check}",
    )
    unseen = [name for name in limits.files if name not in jobs[last].files]
    need(
        not unseen,
        f"the full check judges every file, and {last} does not get {', '.join(unseen)}",
    )
    planned = sum(job.budget for job in order)
    need(
        planned <= limits.budget,
        f"the jobs may spend {planned} units together, and the limits allow {limits.budget}",
    )
    return SimpleNamespace(
        jobs=jobs, order=order, behind=behind, last=last, planned=planned, said=data
    )


def read_files(root, names, whose):
    """The text of each file. A link could lead out of the folder, so none is followed."""
    files, seen, size = {}, {}, 0
    for name in names:
        path = root
        try:
            for part in name.split("/"):
                path = path / part
                info = path.lstat()
                need(not stat.S_ISLNK(info.st_mode), f"{name} of {whose} is a link or lies in one")
            need(stat.S_ISREG(info.st_mode), f"{name} of {whose} is not a file")
            with open(path, "rb") as stream:
                raw = read_upto(stream, MAX - size)
        except OSError as error:
            raise Refused(f"cannot read {name} of {whose}: {error.strerror}") from None
        size += len(raw)
        need(size <= MAX, f"the files of {whose} have more than 2 MiB")
        # On a disk that does not tell A from a, two names can be one file.
        same = seen.setdefault((info.st_dev, info.st_ino), name)
        need(same == name, f"{same} and {name} are the same file")
        try:
            files[name] = raw.decode()
        except UnicodeDecodeError:
            raise Refused(f"{name} of {whose} is not text") from None
    return files


def place(folder, files, **records):
    """Write a new folder in one move. A step that was cut off leaves nothing half done."""
    folder.parent.mkdir(parents=True, exist_ok=True)
    made = Path(tempfile.mkdtemp(prefix=".new-", dir=folder.parent))
    try:
        for name, text in files.items():
            path = made / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(text.encode())
        for name, data in records.items():
            (made / f"{name}.json").write_bytes(canonical(data))
        try:
            made.rename(folder)
        except OSError:
            # Another step was faster. The caller reads what is there.
            need(folder.is_dir(), f"cannot write {folder}")
    finally:
        shutil.rmtree(made, ignore_errors=True)


def under(folder, files):
    return {f"{folder}/{name}": text for name, text in files.items()}


def digest(files):
    return hashlib.sha256(canonical(files)).hexdigest()


def begin(app, plan, limits, rows, submit):
    """The files as they were when the run began. Only a step that submits begins one."""
    said = dict(version=1, plan=plan.said, limits=limits.said)
    if not app.run.is_dir():
        base = read_files(limits.root, limits.files, "your project")
        if not submit:
            return base
        place(app.run, under("base", base), run=dict(said, base_sha256=digest(base)))
    began = load(app.run / "run.json", "the record of this run")
    before = began.get("limits") or {}
    need(
        all(before.get(name) == limits.said[name] for name in ("root", "files")),
        "the files of the limits changed since this run began. Begin a run with another --id",
    )
    for name, row in rows.items():
        job = plan.jobs.get(name)
        # What failed is no part of the result, so the plan can do without it.
        need(job or row["status"] in FAILED, f"{name} has begun, so it has to stay in the plan")
        path = app.run / "jobs" / name / "mission.json"
        need(
            not job or not path.is_file() or path.read_bytes() == canonical(job.mission),
            f"{name} has begun, so it stays as it was. Give what you want now another name",
        )
    base = read_files(app.run / "base", limits.files, "this run")
    need(
        digest(base) == began.get("base_sha256"),
        f"somebody changed {app.run / 'base'}. Begin a run with another --id",
    )
    return base


def ask(app, *args):
    """One answer of the queue, or what it said instead."""
    try:
        reply = subprocess.run(
            [app.spool, "queue", *args, "--pool", str(app.pool), "--json"],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=60,
        )
    except subprocess.TimeoutExpired:
        return None, "spool gave no answer in a minute"
    except OSError as error:
        raise Refused(f"cannot start {app.spool}: {error.strerror}") from None

    def fail(*_):
        raise Refused(f"`spool queue {args[0]}` gave an answer this program does not understand")

    if reply.returncode:
        try:
            said = decode_object(reply.stderr, MAX, fail, catch=True).get("error")
        except Refused:
            said = None
        return None, said if type(said) is str else f"spool ended with {reply.returncode}"
    return decode_object(reply.stdout, MAX_REPLY, fail, catch=True), None


def known_jobs(app, plan):
    """What the queue has of the jobs of this run, also of those that left the plan."""
    data, error = ask(app, "status", "--all")
    need(not error, f"cannot read the queue: {error}")
    rows = data.get("jobs")
    need(
        type(rows) is list
        and all(type(row) is dict and type(row.get("id")) is str for row in rows)
        and not data.get("unreadable"),
        "cannot read every job of the queue",
    )
    begun = {path.name for path in (app.run / "jobs").glob("*") if JOB.fullmatch(path.name)}
    names = {f"{app.id}-{name}": name for name in begun | set(plan.jobs)}
    found = {names[row["id"]]: row for row in rows if row["id"] in names}
    # A failed job that somebody sent back goes on under another name, in place of the first.
    for name, first in found.items():
        tries = [first]
        while more := [row for row in rows if row.get("revises") in [x["id"] for x in tries]
                       and row not in tries]:
            tries += more
        now = next((row for row in tries if row["status"] not in FAILED), tries[-1])
        found[name] = {**now, "units": sum(row.get("units") or 0 for row in tries)}
    return found


def fingerprints(app, name):
    data, error = ask(app, "inspect", str(app.run / "jobs" / name / "mission.json"))
    if error:
        return None, error
    need(
        all(type(data.get(key)) is str for key in HASHES),
        "`spool queue inspect` gave an answer this program does not understand",
    )
    return data, None


def started_right(plan, job, base, begun, edits):
    """Whether a job that has begun started from all that it waits for in the plan now."""
    name = job.id
    if any(other not in edits for other in plan.behind[name]):
        return False
    try:
        files = combine(plan, plan.behind[name], base, begun, edits)
    except Misfit:
        return False
    return all(files[file] == text for file, text in begun[name].items())


def own(app, job, row):
    """What this job started from. A job that somebody else put there under this name, or
    whose files were changed since, is not believed."""
    folder = app.run / "jobs" / job.id
    strange = Refused(
        f"the queue has a job {app.id}-{job.id} that this run did not add as it is now. "
        "Begin a run with another --id"
    )
    if not folder.is_dir():
        raise strange
    prints, _ = fingerprints(app, job.id)
    if not prints or any(
        row.get(key) != prints[key] for key in ("input_sha256", "definition_sha256")
    ):
        raise strange
    return read_files(folder / "files", job.files, job.id)


def patch(app, job, row):
    """The checked change of a job, as whole files."""
    if row["status"] != "verified":
        return {}
    data, error = ask(app, "patch", row["id"])
    need(not error, f"cannot read the change of {job.id}: {error}")
    edits = data.get("edits")
    need(
        data.get("input_sha256") == row["input_sha256"]
        and type(edits) is dict
        and all(type(text) is str for text in edits.values()),
        f"the change of {job.id} is not the one the queue verified",
    )
    return edits


def combine(plan, wanted, base, begun, edits):
    """The starting files with every change of `wanted` in them."""
    files, writer = dict(base), {}
    for job in plan.order:
        if job.id not in wanted:
            continue
        for name, text in edits[job.id].items():
            # A change is a whole file. It fits only on the text it was made from.
            before = begun[job.id].get(name)
            if name in writer and files[name] not in (before, text):
                raise Misfit(
                    f"the changes of {writer[name]} and {job.id} do not fit: "
                    f"both changed {name}, each from another text"
                )
            if name not in job.writable:
                raise Misfit(f"{job.id} changed {name}, which it may not write")
            files[name], writer[name] = text, job.id
    return files


def add(app, job, files):
    """Hand one job in. The same job with the same files is only ever added once."""
    folder = app.run / "jobs" / job.id
    wanted = {name: files[name] for name in job.files}
    if not folder.is_dir():
        place(folder, under("files", wanted), mission=job.mission)
    if read_files(folder / "files", job.files, job.id) != wanted or (
        folder / "mission.json"
    ).read_bytes() != canonical(job.mission):
        return f"{folder} is not what this step would write. Remove it, then repeat the step"
    prints, error = fingerprints(app, job.id)
    if error:
        return error
    expect = [f"--expect-{key.split('_')[0]}={prints[key]}" for key in HASHES]
    receipt, error = ask(
        app, "add", str(folder / "mission.json"), "--id", f"{app.id}-{job.id}", *expect
    )
    if error:
        return error
    need(
        receipt.get("accepted") is True and receipt.get("input_sha256") == prints["input_sha256"],
        "`spool queue add` gave an answer this program does not understand",
    )
    return None


def step(app, plan, limits, submit):
    rows = known_jobs(app, plan)
    base = begin(app, plan, limits, rows, submit)
    begun, edits, state, added = {}, {}, {}, []
    # Whatever speaks against this plan has to come up before anything is added.
    for job in (job for job in plan.order if job.id in rows):
        name, row = job.id, rows[job.id]
        begun[name] = own(app, job, row)
        need(
            started_right(plan, job, base, begun, edits),
            f"{name} has begun without all that it waits for in the plan now. Give what you "
            "want now another name",
        )
        if row["status"] in DONE:
            edits[name] = patch(app, job, row)
    for job in plan.order:
        name = job.id
        now = state[name] = dict(id=name, job=f"{app.id}-{name}")
        if name in rows:
            row = rows[name]
            now["job"] = row["id"]
            now["queue"] = row.get("status")
            now["units"] = row.get("units", 0)
            if type(row.get("reason")) is str:
                now["reason"] = row["reason"]
            now["state"] = (
                "done" if now["queue"] in DONE else "failed" if now["queue"] in FAILED else "added"
            )
            continue
        for other in job.after:
            if state[other]["state"] in ("failed", "blocked"):
                now.update(state="blocked", reason=f"it waits for {other}, which did not pass")
        if "state" in now:
            continue
        waits = [other for other in state if other in plan.behind[name] and other not in edits]
        if waits:
            now.update(state="waiting", waits_for=waits)
            continue
        try:
            files = combine(plan, plan.behind[name], base, begun, edits)
        except Misfit as error:
            now.update(state="blocked", reason=str(error))
            continue
        now["state"] = "ready"
        if submit:
            error = add(app, job, files)
            if error:
                now["reason"] = error
            else:
                now["state"] = "added"
                added.append(now["job"])
    said = dict(version=1, id=app.id, status=None)
    states = {now["state"] for now in state.values()}
    if state[plan.last]["state"] == "done":
        said["status"] = "verified"
        if submit:
            # The very files the last check ran on, not a new mixture of all changes.
            result, files = app.run / "result", {**begun[plan.last], **edits[plan.last]}
            if not result.is_dir():
                place(result, files)
            need(
                read_files(result, list(files), "the result") == files,
                f"somebody changed {result}. Remove it, then repeat the step",
            )
            said["result"] = str(result)
            # One without a change has nothing to land.
            jobs = [state[job.id]["job"] for job in plan.order if edits[job.id]]
            if jobs:
                said["land"] = shlex.join(
                    ["spool", "queue", "land", *jobs, "--pool", str(app.pool.absolute())]
                )
    elif "added" in states:
        said["status"] = "running"
    else:
        said["status"] = "ready" if "ready" in states else "stopped"
    said["budget"] = dict(
        allowed=limits.budget,
        planned=plan.planned,
        spent=sum(row["units"] for row in rows.values()),
    )
    if submit:
        said["added"] = added
    else:
        said["would_add"] = [now["job"] for now in state.values() if now["state"] == "ready"]
    said["jobs"] = list(state.values())
    return said, any(now["state"] == "ready" and "reason" in now for now in state.values())


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("plan", type=Path, help="the jobs, as a planner wrote them")
    parser.add_argument("--limits", required=True, type=Path, help="what the plan may use")
    parser.add_argument("--step", action="store_true", help="read the queue and say what is next")
    parser.add_argument("--submit", action="store_true", help="with --step: add what is next")
    parser.add_argument("--id", help="the name of this run, the same for each step")
    parser.add_argument("--out", type=Path, help="a folder outside your project for the files")
    parser.add_argument("--pool", type=Path, default=Path("pool.json"))
    parser.add_argument("--spool", default="spool", help="the program, `spool` if left out")
    args = parser.parse_args(argv)
    try:
        need(args.step or not args.submit, "--submit goes with --step")
        limits = read_limits(args.limits.absolute())
        plan = read_plan(args.plan, limits)
        if not args.step:
            order = [job.id for job in plan.order]
            print(json.dumps(dict(version=1, status="ok", planned=plan.planned, order=order)))
            return 0
        need(args.id and args.out, "--step needs --id and --out")
        need(RUN.fullmatch(args.id), "--id has up to 48 small letters, digits and hyphens")
        run = args.out.resolve() / args.id
        root = limits.root.resolve()
        need(
            root not in (run, *run.parents) and run not in root.parents,
            "--out has to be outside your project, because a run never changes that",
        )
        app = SimpleNamespace(
            id=args.id, run=run, pool=args.pool, spool=shutil.which(args.spool) or args.spool
        )
        said, failed = step(app, plan, limits, args.submit)
    except Refused as error:
        print(json.dumps(dict(version=1, error=str(error))), file=sys.stderr)
        return 2
    except OSError as error:
        print(json.dumps(dict(version=1, error=str(error))), file=sys.stderr)
        return 2
    print(json.dumps(said))
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
