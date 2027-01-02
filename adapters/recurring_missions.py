#!/usr/bin/env python3
"""Submit owner-approved missions to the local Spool queue on a schedule.

The owner keeps a JSON file of schedules, each off until "enabled" is true:

    {"version": 1, "schedules": [{
      "name": "tidy",
      "enabled": true,
      "mission": "missions/tidy.json",
      "mission_sha256": "<sha256 of the approved mission file>",
      "schedule": {"kind": "daily", "at": "02:30", "offset": "+02:00"},
      "daily_limit": 1,
      "grace_seconds": 3600,
      "precheck": ["./something-to-fix"],
      "precheck_timeout_seconds": 60}]}

"kind" is "hourly" with "minute", "daily" or "weekdays" with "at", or "weekly"
with "weekday" and "at"; "offset" is a fixed UTC offset like "+02:00", or "Z".
A job counts for the day of its due time, also when it is added after midnight.
Each run looks for the latest due time. Inside "grace_seconds" it runs the
precheck without a shell; only exit 0 goes on to `spool queue inspect` and
`spool queue add`, so the mission's own check still decides whether there is
work. Prechecks run with the schedules file's folder as working directory.
Due times and the last job live in a state file, so restarts, long sleeps and
repeated missed times still give at most one job at a time. If the last job passed
and its change is not in the project yet, the same files give no second one.

`spool queue schedule FILE` runs this, and `spool service start` keeps that going.

Events go to standard output and name no text of your files. If the queue
refuses a mission, what it says about it goes to standard error, and so does
which schedule is not right.
"""

import argparse
from datetime import datetime, time as clock, timedelta, timezone
import errno
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
from types import SimpleNamespace

MAX = 2 * 1024 * 1024
FIELDS = ("input_sha256", "pool_sha256", "definition_sha256")
FINISHED = {"cancelled", "verified", "already_passing", "failed", "unanswered", "abandoned"}
SHA = re.compile(r"[0-9a-f]{64}")
AT = re.compile(r"([01][0-9]|2[0-3]):([0-5][0-9])")
OFFSET = re.compile(r"([+-])([01][0-9]|2[0-3]):([0-5][0-9])")
NAME = re.compile(r"[A-Za-z0-9][\w.-]{0,63}")
WEEKDAYS = dict(
    zip(
        "monday tuesday wednesday thursday friday saturday sunday".split(),
        range(7),
    )
)
WEEKDAYS.update((name[:3], day) for name, day in list(WEEKDAYS.items()))
KINDS = ("hourly", "daily", "weekdays", "weekly")
EX_TEMPFAIL = getattr(os, "EX_TEMPFAIL", 75)
# The way to the internet where that leads through a proxy or needs certificates of its own, and where
# settings are. `spool service` keeps the same ones.
WAYS = ("HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "NO_PROXY", "no_proxy", "SSL_CERT_FILE",
        "SSL_CERT_DIR", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME")
# The queue has no such job: it never got there, or somebody removed it.
GONE = "gone"


def crowded(error):
    """Whether this computer has too much to do just now. That passes."""
    return isinstance(error, BlockingIOError) or error.errno in (errno.ENOMEM, errno.EMFILE, errno.ENFILE)


def require(ok):
    if not ok:
        raise ValueError()


REFUSALS = {
    "invalid_options": "run recurring_missions --help, correct the options, then restart",
    "missing": "restore it or correct its path, then restart",
    "unreadable": "make it readable or correct its path, then restart",
    "invalid": "correct its JSON or version, then restart",
    "invalid_reply": "point --spool at a compatible spool executable, then restart",
    "not_executable": "make it executable or point --spool at a spool executable, then restart",
}


class Refused(ValueError):
    def __init__(self, reason, component=None):
        self.fields = dict(reason=reason, action=REFUSALS[reason])
        if component is not None:
            self.fields["component"] = component


def locate(path, kind):
    try:
        return path.resolve(strict=True)
    except PermissionError:
        raise Refused("unreadable", kind) from None
    except (OSError, RuntimeError):
        raise Refused("missing", kind) from None


def event(name, **fields):
    print(json.dumps(dict(version=1, event=name, **fields), separators=(",", ":")), flush=True)


def decode(raw):
    def unique(pairs):
        data = dict(pairs)
        require(len(data) == len(pairs))
        return data

    data = json.loads(raw.decode(), object_pairs_hook=unique)
    require(type(data) is dict and type(data["version"]) is int and data["version"] == 1)
    return data


def offset_seconds(text):
    if text in ("Z", "UTC"):
        return 0
    found = OFFSET.fullmatch(text)
    require(found)
    sign, hours, minutes = found.groups()
    seconds = int(hours) * 3600 + int(minutes) * 60
    return -seconds if sign == "-" else seconds


def at_seconds(text):
    found = AT.fullmatch(text)
    require(found)
    return int(found[1]) * 3600 + int(found[2]) * 60


class Asked(dict):
    """Knows what was looked at last, so that a mistake can be named."""

    last = None

    def __getitem__(self, key):
        self.last = key
        return super().__getitem__(key)

    def get(self, key, default=None):
        self.last = key
        return super().get(key, default)


def schedule(data, folder, number):
    try:
        require(type(data) is dict)
        data = Asked(data)
        name = data["name"]
        require(type(name) is str and NAME.fullmatch(name))
        mission = data["mission"]
        require(type(mission) is str and mission and "\x00" not in mission)
        sha = data["mission_sha256"]
        require(type(sha) is str and SHA.fullmatch(sha))
        enabled = data.get("enabled", False)
        require(enabled is True or enabled is False)
        limit = data["daily_limit"]
        require(type(limit) is int and 1 <= limit <= 1000)
        grace = data.get("grace_seconds", 3600)
        require(type(grace) in (int, float) and 0 <= grace <= 604800)
        precheck = data["precheck"]
        require(type(precheck) is list and 1 <= len(precheck) <= 32)
        require(all(type(arg) is str and arg and "\x00" not in arg for arg in precheck))
        timeout = data.get("precheck_timeout_seconds", 60)
        require(type(timeout) in (int, float) and 0.1 <= timeout <= 3600)
        when = data["schedule"]
        require(type(when) is dict)
        kind = when["kind"]
        off = when.get("offset", "Z")
        require(type(off) is str)
        out = SimpleNamespace(
            name=name,
            mission=str(folder / mission),
            sha=sha,
            enabled=enabled,
            limit=limit,
            grace=grace,
            precheck=precheck,
            timeout=timeout,
            kind=kind,
            minute=None,
            at=None,
            offset=offset_seconds(off),
            weekday=None,
        )
        if kind == "hourly":
            minute = when["minute"]
            require(type(minute) is int and 0 <= minute <= 59)
            out.minute = minute
            return out
        require(kind in KINDS and type(when["at"]) is str)
        out.at = at_seconds(when["at"])
        if kind == "weekly":
            require(type(when["weekday"]) is str)
            out.weekday = WEEKDAYS[when["weekday"].lower()]
        return out
    except (ValueError, KeyError, TypeError):
        about = getattr(data, "last", None)
        about = f'"{about}" is missing or wrong' if about else "it is no object"
        print(f"schedule {number}: {about}", file=sys.stderr, flush=True)
        raise Refused("invalid", "schedule") from None


def load(path):
    try:
        raw = path.read_bytes()
    except PermissionError:
        raise Refused("unreadable", "schedules") from None
    except OSError:
        raise Refused("missing", "schedules") from None
    try:
        require(len(raw) <= MAX)
        items = decode(raw)["schedules"]
        require(type(items) is list and len(items) <= 256)
        schedules = [schedule(item, path.parent, at) for at, item in enumerate(items, 1)]
        require(len({item.name for item in schedules}) == len(schedules))
        return schedules
    except Refused:
        raise
    except (ValueError, KeyError, TypeError):
        raise Refused("invalid", "schedules") from None


def latest_due(item, now):
    """The latest due time of the schedule at or before now, in seconds."""
    if item.kind == "hourly":
        # Some clocks are half an hour away from the full hours of UTC.
        due = now - (now + item.offset) % 3600 + item.minute * 60
        return due - 3600 if due > now else due
    zone = timezone(timedelta(seconds=item.offset))
    today = datetime.fromtimestamp(now, zone).date()
    for back in range(8):
        day = today - timedelta(days=back)
        if item.kind == "weekdays" and day.weekday() >= 5:
            continue
        if item.kind == "weekly" and day.weekday() != item.weekday:
            continue
        moment = clock(item.at // 3600, item.at % 3600 // 60, tzinfo=zone)
        due = datetime.combine(day, moment).timestamp()
        if due <= now:
            return due
    return None


def local_day(item, now):
    return datetime.fromtimestamp(now, timezone(timedelta(seconds=item.offset))).toordinal()


def read_state(path):
    try:
        raw = path.read_bytes()
    except FileNotFoundError:
        return {}
    except PermissionError:
        raise Refused("unreadable", "state") from None
    except OSError:
        raise Refused("missing", "state") from None
    try:
        entries = decode(raw)["schedules"]
        require(type(entries) is dict)
        return entries
    except (ValueError, KeyError, TypeError):
        raise Refused("invalid", "state") from None


def write_state(path, entries):
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(dict(version=1, schedules=entries), separators=(",", ":")))
    os.chmod(tmp, 0o600)
    os.replace(tmp, path)


def mission_sha(path):
    """The sha256 of the mission file, or None when it cannot be read."""
    try:
        with open(path, "rb") as stream:
            raw = stream.read(MAX + 1)
        return hashlib.sha256(raw).hexdigest() if len(raw) <= MAX else None
    except OSError:
        return None


def said(raw):
    """What the queue says is wrong, if it says so."""
    try:
        why = json.loads(raw)["error"]
        require(type(why) is str)
    except (ValueError, KeyError, TypeError):
        return None
    return why


def shell():
    """What the queue needs of ours: its programs, where a person is signed in to them, and how they
    get there."""
    path = os.environ.get("PATH", os.defpath).split(os.pathsep)
    kept = {key: os.environ[key] for key in ("HOME", "USERPROFILE", "SystemRoot", *WAYS) if key in os.environ}
    return dict(kept, PATH=os.pathsep.join(filter(os.path.isabs, path)))


def call(app, *args):
    try:
        result = subprocess.run(
            [app.spool, "queue", *args, "--pool", app.pool],
            env=shell(),
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=10,
        )
    except subprocess.TimeoutExpired:
        return None, 124, "spool_timeout"
    except OSError as error:
        if error.errno in (errno.ENOEXEC, errno.ENOENT):
            raise Refused("not_executable", "spool") from None
        # Process, memory and descriptor limits are transient. The next tick can retry.
        if not crowded(error):
            raise
        return None, EX_TEMPFAIL, "resource_limit"
    if result.returncode:
        why = said(result.stderr)
        # A job that the queue does not have is no mistake of anybody.
        if why and args[0] != "status":
            print(why, file=sys.stderr, flush=True)
        return (
            why,
            result.returncode if result.returncode > 0 else 128 - result.returncode,
            "spool_exit",
        )
    try:
        require(len(result.stdout) <= 65536)
        return decode(result.stdout), 0, None
    except (ValueError, KeyError, TypeError):
        raise Refused("invalid_reply", "spool") from None


def job_status(app, job):
    """The last submission's status, GONE without one, or None while nobody can say. With it, what
    the job began from."""
    data, code, _ = call(app, "status", job)
    if code:
        return GONE if data == f"there is no job called {job}" else None, None
    return data["status"] if type(data.get("status")) is str else None, data.get("input_sha256")


def names(app, item, due):
    """What the job of this time is called, and what else it can have been called."""
    due_at = datetime.fromtimestamp(due, timezone(timedelta(seconds=item.offset)))
    short = re.sub(r"[^a-z0-9_-]+", "-", item.name.lower())
    name = f"{short}-{due_at:%Y-%m-%d-%H%M}"
    mark = hashlib.sha256(
        json.dumps([str(app.schedules), item.name, due], separators=(",", ":")).encode()
    ).hexdigest()
    longer = f"{name}-{mark[:6]}"
    # An older version called it by the hash alone.
    other = "recurring-" + mark
    return (longer, name, other) if short != item.name or shared(app, item) else (name, longer, other)


def shared(app, item):
    """Two files can have schedules of one name. What is remembered of them lies side by side."""
    for path in app.state.parent.glob("*.json"):
        try:
            if path != app.state and item.name in decode(path.read_bytes())["schedules"]:
                return True
        except (OSError, ValueError, KeyError, TypeError):
            continue
    return False


def submit(app, item, job, passed):
    """The receipt, the exit code and why there is none. Without a reason, the mission is
    no longer the approved one."""
    data, code, reason = call(app, "inspect", item.mission)
    if code:
        return None, code, reason
    # A precheck can take an hour. What `inspect` read just now is all that `add` accepts,
    # so this look is late enough.
    if not approved(app, item):
        return None, 1, None
    try:
        require(all(SHA.fullmatch(data[k]) for k in FIELDS))
    except (ValueError, KeyError, TypeError):
        raise Refused("invalid_reply", "spool") from None
    if data["input_sha256"] == passed:
        return None, 0, "unlanded"
    receipt, code, reason = call(
        app,
        "add",
        item.mission,
        "--id",
        job,
        "--expect-input",
        data["input_sha256"],
        "--expect-pool",
        data["pool_sha256"],
        "--expect-definition",
        data["definition_sha256"],
    )
    if code:
        return None, code, reason
    try:
        require(receipt["id"] == job and all(receipt[k] == data[k] for k in FIELDS))
        require(receipt["accepted"] is True and type(receipt["duplicate"]) is bool)
    except (ValueError, KeyError, TypeError):
        raise Refused("invalid_reply", "spool") from None
    return receipt, 0, None


def say(app, item, reason, code=0, **more):
    """Record why a run was skipped, once per reason."""
    if app.said.get(item.name) == (reason, code):
        return
    app.said[item.name] = (reason, code)
    fields = dict(schedule=item.name, reason=reason, **more)
    if code:
        fields["code"] = code
    event("skipped", **fields)


def approved(app, item):
    """Whether the mission is still the one that the owner approved. If not, say so."""
    sha = mission_sha(item.mission)
    if sha is None:
        say(app, item, "mission_unreadable")
    elif sha != item.sha:
        say(app, item, "mission_changed", mission_sha256=sha)
    return sha == item.sha


def added(app, item, entry, due, job, name):
    """The queue has it, so this time is done."""
    day = local_day(item, due)
    if entry.get("day") != day:
        entry["day"], entry["runs"] = day, 0
    entry.update(due=due, job=job, runs=entry["runs"] + 1)
    entry.pop("passed", None)
    app.said[item.name] = None
    event(name, schedule=item.name, id=job)
    return True


def process(app, item, entry, now):
    """One schedule's newest due time, or nothing when it is not due."""
    looked = entry.get("looked", 0)
    entry["looked"] = int(now)
    if not item.enabled:
        say(app, item, "disabled")
        return False
    # The mission the owner approved is gone. Stop until it is approved again,
    # and say so before its time, when they may still be there to do that.
    if not approved(app, item):
        return False
    # A look while the clock was ahead can have written a due time that is still
    # in the future. That look does not keep later times from running.
    if entry.get("due", 0) > now:
        del entry["due"]
        say(app, item, "clock_ahead")
    due = latest_due(item, now)
    if due is None or entry.get("due", 0) >= due:
        return True
    due = int(due)
    late = now - due
    # Looks are a minute apart, so a shorter grace still gets the first look
    # after the due time. A later look past grace is missed.
    if late > item.grace and (looked >= due or late > item.grace + 60):
        entry["due"] = due
        say(app, item, "missed")
        return True
    # One that is added late, after midnight, still belongs to the day before.
    if entry.get("day") == local_day(item, due) and entry.get("runs", 0) >= item.limit:
        say(app, item, "daily_limit")
        return False
    job, *others = names(app, item, due)
    if entry.get("job"):
        status, began = job_status(app, entry["job"])
        if status is None:
            say(app, item, "uncertain")
            return False
        if status != GONE and entry["job"] in (job, *others):
            # The queue took it after all. Only its answer came too late.
            return added(app, item, entry, due, entry["job"], "queued")
        if status != GONE and status not in FINISHED:
            say(app, item, "in_flight")
            return False
        last = entry.pop("job")
        if status == "verified":
            entry["passed"] = [last, began]
    try:
        result = subprocess.run(
            item.precheck,
            cwd=app.folder,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=item.timeout,
        )
    except subprocess.TimeoutExpired:
        entry["due"] = due
        say(app, item, "precheck_timeout", 124)
        return True
    except OSError as error:
        say(app, item, "precheck_error", error.errno or 1)
        if crowded(error):
            return False
        entry["due"] = due
        return True
    if result.returncode:
        entry["due"] = due
        code = result.returncode if result.returncode > 0 else 128 - result.returncode
        say(app, item, "precheck_failed", code)
        return True
    last, began = entry.get("passed") or (None, None)
    receipt, code, reason = submit(app, item, job, began)
    if reason == "unlanded":
        # The same work on the same files would be paid twice. Its change still waits for a person.
        entry["due"] = due
        say(app, item, reason, id=last)
        return True
    if code and reason is None:
        return False
    if code:
        say(app, item, "submission_failed", code)
        # It can work with the next look. A public mission can fail while the
        # network is not there yet, and the job may already be in the queue.
        entry["job"] = job
        return True
    return added(app, item, entry, due, job, "duplicate" if receipt["duplicate"] else "queued")


def tick(app, now):
    schedules = load(app.schedules)
    entries = read_state(app.state)
    dirty = False
    for item in schedules:
        entry = entries.setdefault(item.name, {})
        if type(entry) is not dict:
            entries[item.name] = entry = {}
        dirty = process(app, item, entry, now) or dirty
    if dirty:
        write_state(app.state, entries)


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # The message can repeat private arguments.
        raise Refused("invalid_options")


def main():
    cli = Parser(description=__doc__, allow_abbrev=False)
    cli.add_argument(
        "--spool", required=True, type=Path, help="path to the trusted Spool executable"
    )
    cli.add_argument("--pool", required=True, type=Path)
    cli.add_argument(
        "--schedules", required=True, type=Path, help="the owner's JSON file of schedules"
    )
    cli.add_argument(
        "--state",
        type=Path,
        help="where due times are remembered (default: beside --schedules)",
    )
    cli.add_argument(
        "--interval",
        type=float,
        default=60,
        help="seconds between checks with --watch, 0.01-3600 (default 60)",
    )
    mode = cli.add_mutually_exclusive_group()
    mode.add_argument("--once", action="store_true", help="check once and exit (default)")
    mode.add_argument("--watch", action="store_true", help="keep checking until stopped")
    app = cli.parse_args()
    if not 0.01 <= app.interval <= 3600:
        cli.error("interval")
    app.spool = locate(app.spool, "spool")
    app.pool = locate(app.pool, "pool")
    if os.name == "posix" and not os.access(app.spool, os.X_OK):
        raise Refused("not_executable", "spool")
    app.schedules = locate(app.schedules, "schedules")
    if app.state is None:
        app.state = app.schedules.with_name(app.schedules.stem + ".state.json")
    else:
        app.state = app.state.resolve()
    app.folder = str(app.schedules.parent)
    app.said = {}
    while True:
        tick(app, time.time())
        if not app.watch:
            return


if __name__ == "__main__":
    try:
        try:
            sys.exit(main())
        except BrokenPipeError:
            raise
        except Refused as error:
            event("refused", **error.fields)
            sys.exit(2)
        except (ValueError, OSError, RuntimeError, TypeError, KeyError, AttributeError, OverflowError):
            # Configuration, child diagnostics and parser errors can include private source or paths.
            event("refused")
            sys.exit(2)
    except KeyboardInterrupt:
        sys.exit(130)
    except BrokenPipeError:
        # Nobody reads our events. Drop the unsent one so the exit flush cannot fail again.
        os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())
        sys.exit(141)
