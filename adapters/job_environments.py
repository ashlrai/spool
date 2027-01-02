#!/usr/bin/env python3
"""Keep a record of the cloud machine that belongs to one job, until it is destroyed.

This starts no machine and runs no command of a provider. It says which step is allowed next
and writes down what the provider answered. The record is one JSON file:

  job_environments.py new RECORD < request.json     the job, image, longest time and limit
  job_environments.py next RECORD                   where the machine is, and the next step
  job_environments.py ask RECORD ACTION             before you ask the provider for it
  job_environments.py answer RECORD done            afterwards; also `failed` or `unknown`
  job_environments.py ended RECORD                  the job is over

request.json, where the limit is part of an allowance you approved before:

  {"provider": "example-cloud", "image": "example/build:1", "job": "issue-12", "minutes": 60,
   "limit": {"allowance": "cloud jobs", "approved": 500, "most": 200, "unit": "cents"}}

Ask first and act then. If something stops in between, the record still knows that a machine
may be there. A create without an answer is never repeated: look in the provider's account,
then answer `done --machine ID`, or `failed` if there is none. A machine with a result nobody
collected goes only with `ask RECORD destroy --lose-result`.
"""

import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import sys
import time

if not globals().get("READY"):
    import runpy

    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((k, _runtime[k]) for k in (
        "WINDOWS", "canonical", "decode_object", "read_upto", "sync_directory", "write_once"))
if WINDOWS:
    import msvcrt
else:
    import fcntl

KIND = "job_environment"
REQUEST_LIMIT, RECORD_LIMIT = 16 * 1024, 1024 * 1024
MONTH = 30 * 24 * 60  # In minutes. No machine that somebody forgot costs money for longer.
ACTIONS = ("create", "ready", "suspend", "resume", "collect", "destroy")
ANSWERS = ("done", "failed", "unknown")
AFTER = {"create": "created", "ready": "ready", "suspend": "suspended", "resume": "ready",
         "collect": "collected", "destroy": "destroyed"}
ALLOWED = {"planned": ("create",), "created": ("ready", "destroy"), "ready": ("suspend", "collect", "destroy"),
           "suspended": ("resume", "destroy"), "collected": ("destroy",), "destroyed": ()}
# What may follow an action nobody answered. A check or a copy that may have failed did
# nothing to the machine, so those two are missing here and count as not done.
IN_DOUBT = {"create": (), "suspend": ("suspend", "resume", "destroy"),
            "resume": ("suspend", "resume", "destroy"), "destroy": ("destroy",)}
# Once the job or its time is over, nothing may keep a machine that is no longer needed.
TOO_LATE = ("create", "ready", "suspend")
NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9._:/#-]{0,199}")
IMAGE = re.compile(NAME.pattern + r"(?:@sha256:[0-9a-f]{64})?")
WORDS = re.compile(r"[A-Za-z][A-Za-z0-9 ._-]{0,63}")
# Names of machines and images can be long and random. These beginnings belong to keys only.
A_KEY = re.compile(r"(?<![a-z0-9])(?:sk-|github_pat_|gh[pousr]_|[sr]k_(?:live|test)_|xox[abcdprs]-|AIza|AKIA|ASIA"
                   r"|glpat-|xai-|hf_|eyJ)[a-z0-9_-]{10,}", re.IGNORECASE)


class Refused(Exception):
    """Only fixed words, so that nothing from a request or a record is repeated."""


def require(ok, reason):
    if not ok:
        raise Refused(reason)


def damaged():
    raise Refused("record_damaged")


def name(value, pattern=NAME):
    require(isinstance(value, str) and pattern.fullmatch(value) and "://" not in value, "invalid_name")
    require(not A_KEY.search(value), "looks_like_a_key")


def check_request(request):
    fields = {"provider", "image", "job", "minutes", "limit"}
    require(request.keys() <= fields, "unknown_field")
    limit = request.get("limit")
    require(limit is not None, "limit_missing")
    require(request.keys() == fields, "missing_field")
    name(request["provider"])
    name(request["image"], IMAGE)
    name(request["job"])
    require(type(request["minutes"]) is int and 0 < request["minutes"] <= MONTH, "invalid_minutes")
    require(isinstance(limit, dict) and limit.keys() == {"allowance", "approved", "most", "unit"}
            and all(type(limit[k]) is int and limit[k] > 0 for k in ("approved", "most")), "invalid_limit")
    name(limit["allowance"], WORDS)
    name(limit["unit"], WORDS)
    require(limit["most"] <= limit["approved"], "limit_above_allowance")


class Machine:
    """Where the machine is after every event so far."""

    def __init__(self, request):
        self.request = request
        self.state, self.id, self.since = "planned", None, None
        self.asked, self.doubt, self.giving_up = None, False, False
        self.waiting = self.lost = self.ended = False  # `waiting` is a result nobody collected.
        self.now = 0

    def over(self):
        if self.ended:
            return "job_ended"
        return "time_over" if self.since is not None and self.now >= self.ends_at() else None

    def ends_at(self):
        return None if self.since is None else self.since + self.request["minutes"] * 60

    def open(self):
        """The actions that the order allows now, whatever becomes of the result."""
        if self.asked and not self.doubt:
            return ()
        steps = IN_DOUBT[self.asked] if self.doubt else ALLOWED[self.state]
        return tuple(step for step in steps if not (self.over() and step in TOO_LATE))

    def ask(self, action, giving_up=False):
        require(not self.asked or self.doubt, "answer_the_last_action_first")
        require(self.asked != "create", "look_for_the_machine_first")
        if action not in self.open():
            late = action in (IN_DOUBT[self.asked] if self.doubt else ALLOWED[self.state])
            raise Refused(self.over() if late else "out_of_order")
        # After no answer it is the same step once more, and the owner gave the result up already.
        giving_up = giving_up or action == "destroy" and self.giving_up
        require(not giving_up or action == "destroy" and self.waiting, "nothing_to_lose")
        require(action != "destroy" or not self.waiting or giving_up, "result_not_collected")
        self.asked, self.doubt, self.giving_up = action, False, giving_up
        if action == "create":
            # The machine may cost money from here on, however late the answer comes.
            self.since = self.now

    def answer(self, said, machine=None):
        action = self.asked
        require(action, "nothing_asked")
        require(said in ANSWERS, "arguments_check_help")
        made = action == "create" and said == "done"
        require(made or machine is None, "machine_only_with_create")
        require(not made or machine is not None, "machine_needed")
        if machine is not None:
            name(machine)
        if said == "unknown" and action in IN_DOUBT:
            self.doubt = True
            return
        if said == "done":
            self.state = AFTER[action]
            self.id = machine or self.id
            self.lost = self.lost or self.giving_up
            # The job can run from the first time the machine is ready until somebody has its result.
            self.waiting = action == "ready" or self.waiting and action not in ("collect", "destroy")
        elif action == "create":
            self.since = None
        self.asked, self.doubt, self.giving_up = None, False, False

    def next(self):
        over = self.over()
        if not self.open():
            return None
        if self.doubt:
            action = "resume" if over and self.asked in ("suspend", "resume") else self.asked
            why = "not_answered"
        elif self.state == "planned":
            keep = {k: self.request[k] for k in ("provider", "image", "minutes", "limit")}
            return dict(keep, action="create", why="no_machine_yet")
        elif self.state == "collected":
            action, why = "destroy", "result_collected"
        elif over:
            action = {"created": "destroy", "ready": "collect", "suspended": "resume"}[self.state]
            why = over
        elif self.state == "created":
            action, why = "ready", "not_ready_yet"
        else:
            return None
        return {"action": action, "why": why, "machine": self.id}

    def view(self):
        return {
            "version": 1, "job": self.request["job"], "provider": self.request["provider"],
            "state": "uncertain" if self.doubt else self.state, "machine": self.id, "asked": self.asked,
            "ends_at": self.ends_at(), "uncollected": self.request["job"] if self.waiting else None,
            "lost": self.lost, "next": self.next(),
            # A destroy that would lose the result needs `--lose-result` once, so it is not offered before.
            "allowed": [step for step in self.open() if step != "destroy" or not self.waiting or self.giving_up],
        }

    def take(self, event):
        fields = dict(event)
        self.now = fields.pop("at")
        if fields == {"job": "ended"}:
            self.ended = True
        elif "ask" in fields:
            self.ask(fields.pop("ask"), fields.pop("lose_result", False))
            require(not fields, "record_damaged")
        else:
            self.answer(fields.pop("answer"), fields.pop("machine", None))
            require(not fields, "record_damaged")


def replay(record):
    """The same rules read an old record as wrote it, so one that breaks them is no record."""
    if (record.keys() != {"version", "kind", "request", "events"} or record["version"] != 1
            or record["kind"] != KIND or not isinstance(record["request"], dict)
            or not isinstance(record["events"], list)):
        damaged()
    check_request(record["request"])
    machine, before = Machine(record["request"]), 0
    try:
        for event in record["events"]:
            if type(event["at"]) is not int or event["at"] < before or event.get("lose_result", True) is not True:
                damaged()
            before = event["at"]
            machine.take(event)
    except (Refused, KeyError, TypeError, AttributeError, ValueError):
        damaged()
    return machine


def load(path, now):
    try:
        with open(path, "rb") as stream:
            raw = read_upto(stream, RECORD_LIMIT)
    except FileNotFoundError:
        raise Refused("no_record")
    record = decode_object(raw, RECORD_LIMIT, damaged, catch=True)
    machine = replay(record)
    # A clock that went back gives the machine no more time.
    machine.now = max(now, machine.now)
    return record, machine


@contextmanager
def alone(path):
    """Two who ask at the same moment must not both hear yes."""
    handle = os.open(f"{path}.lock", os.O_RDWR | os.O_CREAT | getattr(os, "O_NOFOLLOW", 0), 0o600)
    try:
        try:
            if WINDOWS:
                msvcrt.locking(handle, msvcrt.LK_NBLCK, 1)
            else:
                fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            raise Refused("busy_try_again")
        yield
    finally:
        os.close(handle)


def note(path, now, event):
    if not os.path.lexists(path):
        raise Refused("no_record")
    with alone(path):
        record, machine = load(path, now)
        event = {"at": machine.now, **event}
        if event.get("job") and machine.ended:
            return machine
        machine.take(event)
        record["events"].append(event)
        raw = canonical(record) + b"\n"
        require(len(raw) <= RECORD_LIMIT, "record_full")
        part = f"{path}.part"
        if os.path.lexists(part):
            os.unlink(part)
        write_once(part, raw)
        os.replace(part, path)
        sync_directory(Path(path).resolve().parent)
        return machine


def invalid():
    raise Refused("invalid_request")


class Parser(argparse.ArgumentParser):
    def error(self, _):
        raise Refused("arguments_check_help")


def parse(argv):
    parser = Parser(prog="job_environments.py", description=__doc__, allow_abbrev=False,
                    formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    for command in ("new", "next", "ask", "answer", "ended"):
        one = commands.add_parser(command, allow_abbrev=False)
        one.add_argument("record", help="the JSON file of this machine")
        if command == "ask":
            one.add_argument("action", choices=ACTIONS)
            one.add_argument("--lose-result", action="store_true", help="destroy the machine with a result still on it")
        elif command == "answer":
            one.add_argument("said", choices=ANSWERS)
            one.add_argument("--machine", help="what the provider calls the machine it made")
    return parser.parse_args(argv)


def run(argv, stream, now):
    args = parse(argv)
    if args.command == "new":
        request = decode_object(read_upto(stream, REQUEST_LIMIT), REQUEST_LIMIT, invalid, catch=True)
        check_request(request)
        record = {"version": 1, "kind": KIND, "request": request, "events": []}
        try:
            write_once(args.record, canonical(record) + b"\n")
        except FileExistsError:
            raise Refused("record_exists")
        sync_directory(Path(args.record).resolve().parent)
        return replay(record).view()
    if args.command == "next":
        return load(args.record, now)[1].view()
    if args.command == "ask":
        event = {"ask": args.action, **({"lose_result": True} if args.lose_result else {})}
    elif args.command == "answer":
        event = {"answer": args.said, **({} if args.machine is None else {"machine": args.machine})}
    else:
        event = {"job": "ended"}
    return note(args.record, now, event).view()


def main():
    try:
        found = run(sys.argv[1:], sys.stdin.buffer, int(time.time()))
    except (Refused, OSError) as exc:
        reason = str(exc) if isinstance(exc, Refused) else "record_unavailable"
        print(json.dumps({"version": 1, "refused": reason}))
        return 2
    print(json.dumps(found, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
