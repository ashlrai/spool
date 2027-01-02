#!/usr/bin/env python3
"""See the factories that run on other computers in one list.

The app's factory switcher only knows the factories of this computer. An owner
can name others in `remote-factories.json`, an SSH alias and a pool folder for
each:

    {"factories": [{"host": "mini", "pool": "~/spool-home"}]}

This reads every one with the fixed read-only command

    spool --pool FOLDER/pool.json queue status --json --all

over noninteractive SSH, all at once, and prints one list: computer, factory,
the number of jobs in each state, and when it was read. A computer that does
not answer is `unknown` and keeps its last good reading, never a zero. The
reason says whether nobody reached it (`unreachable`, `timeout`), it has no Spool
(`no_spool`), or Spool there said no, as for a folder without a pool (`refused`).
It starts, stops and moves nothing. Standard library only.
"""

import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

CONFIG = Path.home() / "spool-home" / "remote-factories.json"
READINGS = "remote-factories.readings.json"  # Kept beside the list above.
LIMIT = 15  # Seconds for one computer, unless the entry asks otherwise.
MAX_LIMIT = 60
MAX_ANSWER = 1 << 20

# The alias is one argv element of a local `ssh` call and never enters a shell,
# so the only real danger is looking like an option: the first letter must be
# a letter or a digit.
ALIAS = re.compile(r"[A-Za-z0-9][A-Za-z0-9._@-]{0,127}")
# The folder goes inside a remote shell command. Only letters, digits and the
# few signs a path needs survive; anything else would let a folder name run
# another command.
FOLDER = re.compile(r"(?:/|~/)[A-Za-z0-9._~/-]+")

SSH = ["ssh", "-T", "-oBatchMode=yes", "-oForwardAgent=no",
       "-oClearAllForwardings=yes", "-oPermitLocalCommand=no",
       "-oStrictHostKeyChecking=yes", "-oConnectTimeout=8", "-oControlMaster=no", "--"]

# The remote command is always this one. Only the folder changes, and it is
# checked by FOLDER before it is allowed in.
PATHS = ('export PATH="$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin'
         ':/usr/bin:/bin:$PATH"; ')


def remote_command(folder):
    """The only command this program ever sends: one fixed read."""
    return (PATHS + f"exec spool --pool {folder}/pool.json "
            "queue status --json --all")


# Fields this command really prints, per queue.rs `summary`: a status->count
# map, a unit total, and the three flags of the queue itself.
READ = ("counts", "units", "paused", "consumer_active", "unreadable")


class Refused(Exception):
    """An entry the owner wrote that cannot be used as written."""


class Missed(Exception):
    """A computer that gave nothing usable this time. Its kind is its reason."""


def now():
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def factory_name(folder):
    """What to call a remote factory: the last part of its pool folder."""
    return folder.rstrip("/").rsplit("/", 1)[-1] or folder


def entry(raw):
    """One `{host, pool, name?, timeout?}` the owner wrote, checked for use."""
    if not isinstance(raw, dict):
        raise Refused("each factory is an object")
    host, folder = raw.get("host"), raw.get("pool")
    if not isinstance(host, str) or not ALIAS.fullmatch(host):
        raise Refused("host is not a plain ssh name")
    if not isinstance(folder, str) or not folder.startswith(("/", "~/")):
        raise Refused("pool is the folder of the factory there, such as ~/spool-home")
    if not FOLDER.fullmatch(folder) \
            or "//" in folder or ".." in folder:
        raise Refused("pool folder has characters a shell would read")
    timeout = raw.get("timeout", LIMIT)
    if not isinstance(timeout, (int, float)) or isinstance(timeout, bool) \
            or not 1 <= timeout <= MAX_LIMIT:
        raise Refused("timeout is outside 1..60 seconds")
    name = raw.get("name")
    if name is not None and (not isinstance(name, str) or "\n" in name):
        raise Refused("name is not a plain line")
    return {"host": host, "folder": folder.rstrip("/"),
            "name": name or factory_name(folder), "timeout": timeout}


def invoke(argv, timeout):
    """One noninteractive SSH call. The only place a subprocess runs."""
    return subprocess.run(argv, stdin=subprocess.DEVNULL, capture_output=True,
                          encoding="utf-8", errors="replace", timeout=timeout)


def read_counts(text):
    """Only the fields the status command really prints."""
    try:
        answer = json.loads(text)
    except (ValueError, TypeError):
        raise Missed("unreadable")
    if not isinstance(answer, dict) or not isinstance(answer.get("counts"), dict):
        raise Missed("unreadable")
    counts = {}
    for state, number in answer["counts"].items():
        if isinstance(state, str) and isinstance(number, int) \
                and not isinstance(number, bool) and number >= 0:
            counts[state] = number
    out = {"counts": counts}
    units, unreadable = answer.get("units"), answer.get("unreadable")
    out["units"] = units if isinstance(units, int) \
        and not isinstance(units, bool) and units >= 0 else None
    # The status command lists these jobs, and here their number is enough.
    out["unreadable"] = len(unreadable) if isinstance(unreadable, list) else None
    for key in ("paused", "consumer_active"):
        flag = answer.get(key)
        out[key] = flag if isinstance(flag, bool) else None
    return out


def ask(one):
    """The live reading of one computer, or the kind of its miss."""
    argv = SSH + [one["host"], remote_command(one["folder"])]
    try:
        out = invoke(argv, one["timeout"])
    except subprocess.TimeoutExpired:
        raise Missed("timeout")
    except OSError:
        raise Missed("unreachable")
    if out.returncode != 0:
        # Only 255 is of ssh itself. With any other, the computer has answered.
        raise Missed({255: "unreachable", 127: "no_spool"}.get(out.returncode, "refused"))
    if len(out.stdout) > MAX_ANSWER:
        raise Missed("unreadable")
    # The shell there can greet at every login, before the answer.
    return read_counts(re.sub(r"\A[^{].*?\n(?={)", "", out.stdout, flags=re.S))


def load_readings(path):
    """The last good answer of every computer that ever gave one."""
    try:
        raw = json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}
    return {key: value for key, value in raw.items()
            if isinstance(value, dict) and isinstance(value.get("counts"), dict)
            and isinstance(value.get("read_at"), str)}


def save_readings(path, readings):
    """Writes the new last-good answers beside the owner's list, atomically."""
    path = Path(path)
    try:
        tmp = path.with_name(path.name + ".tmp")
        tmp.write_text(json.dumps(readings, indent=1, sort_keys=True),
                       encoding="utf-8")
        tmp.replace(path)
    except OSError:
        pass  # Never fail a list over its memory of the last one.


def key_of(one):
    return f'{one["host"]}|{one["folder"]}'


def collect(entries, readings_path):
    """One row per entry: live counts, or `unknown` with the last good ones."""
    rows = [None] * len(entries)
    readings = load_readings(readings_path)

    def work(i, one):
        if "refused" in one:
            rows[i] = {"computer": one.get("host") or "?",
                       "factory": one.get("folder") or "?",
                       "state": "invalid", "reason": one["refused"],
                       "counts": None, "read_at": None}
            return
        try:
            fresh = ask(one)
        except Missed as why:
            last = readings.get(key_of(one))
            row = {"computer": one["host"], "factory": one["name"],
                   "state": "unknown", "reason": str(why),
                   "counts": last["counts"] if last else None,
                   "units": last.get("units") if last else None,
                   "paused": last.get("paused") if last else None,
                   "consumer_active": last.get("consumer_active") if last else None,
                   "unreadable": last.get("unreadable") if last else None,
                   "read_at": last["read_at"] if last else None}
            rows[i] = row
            return
        fresh.update({"computer": one["host"], "factory": one["name"],
                      "state": "ok", "read_at": now()})
        readings[key_of(one)] = {k: fresh[k] for k in
                                 (*READ, "read_at")}
        rows[i] = fresh

    # Each computer answers on its own clock; the reads run side by side.
    with ThreadPoolExecutor(max_workers=min(8, max(1, len(entries)))) as pool:
        list(pool.map(lambda i_one: work(*i_one), enumerate(entries)))
    save_readings(readings_path, readings)
    return rows


def entries_of(raw):
    """Every entry, kept in the owner's order even when one cannot be used."""
    out = []
    for raw_one in raw:
        try:
            out.append(entry(raw_one))
        except Refused as why:
            out.append({"host": raw_one.get("host") if isinstance(raw_one, dict) else None,
                        "folder": raw_one.get("pool") if isinstance(raw_one, dict) else None,
                        "refused": str(why)})
    return out


def report(config):
    config = Path(config)
    try:
        raw = json.loads(config.read_text(encoding="utf-8"))
    except FileNotFoundError:
        return {"version": 1, "factories": [],
                "note": f"no list at {config}"}
    except ValueError:
        return {"version": 1, "factories": [],
                "note": f"{config} is not JSON"}
    entries = raw.get("factories") if isinstance(raw, dict) else None
    if not isinstance(entries, list):
        return {"version": 1, "factories": [],
                "note": f"{config} has no \"factories\" list"}
    rows = collect(entries_of(entries), config.parent / READINGS)
    return {"version": 1, "as_of": now(), "factories": rows}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", default=str(CONFIG),
                        help="the owner-written list of SSH names and pool folders")
    args = parser.parse_args(argv)
    json.dump(report(args.config), sys.stdout, indent=1)
    sys.stdout.write("\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
