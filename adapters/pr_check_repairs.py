#!/usr/bin/env python3
"""Make one repair job when a pull request of the factory fails its checks.

    python3 -I -B pr_check_repairs.py --checks checks.json --job made-pr \
        --mission mission.json --hints hints.json
    python3 -I -B pr_check_repairs.py --fetch --repo owner/name --pr 12 \
        --job made-pr --mission mission.json --hints hints.json \
        --state repairs.json --submit

The checks file holds what `gh api` says about one open pull request, saved:

    {"version": 1, "number": 12, "head_sha": "<commit>", "checks": [<checks>]}

Each check is a check run (`name`, `status`, `conclusion`, `head_sha`,
`output`) or a status context (`context`, `state`, `description`) as the API
returns it. With --fetch, the pull request and the check runs of its head
commit are read through `gh api` instead. The hints file names the required
checks and may give each a hint for the agent:

    {"version": 1, "checks": {"build": "The wheel for Linux needs ...", "lint": null}}

A required check that failed on the current head commit gives one revision
draft. The draft says what failed only through the hints; a named check
without a hint is only said to have failed. Raw check output never reaches
the draft. A check the owner did not name, a Vercel preview refused for a
fork, and a check of an older commit start nothing. Missing, pending or
skipped required checks never count as a pass.

With --submit the draft goes to `spool queue revise` under a stable ID made
from the pull request and its head commit, and the state file remembers it.
If the head commit changed since the checks were read, nothing is handed in.
The second repair goes on from the first one if that passed its checks.
At most two repair jobs are made for one pull request; after that it reports
that the pull request still fails. Without --submit it only prints the draft,
and below it the command that hands it in.
"""

import argparse
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys

MAX_FILE = 4 << 20
MAX_TEXT = 2000
MAX_REPAIRS = 2
REPO = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,200}/[A-Za-z0-9][A-Za-z0-9_.-]{0,200}\Z")
IDENT = re.compile(r"[a-z0-9][a-z0-9_-]{0,93}\Z")
SHA = re.compile(r"[0-9a-f]{7,64}\Z")
PASS = frozenset({"success", "neutral"})
FAIL = frozenset({"failure", "timed_out", "action_required", "startup_failure"})

REFUSALS = {
    "invalid_options": "run pr_check_repairs --help and correct the options",
    "no_state": "add --state FILE, where it writes down which repairs were made",
    "missing": "restore it or correct its path",
    "unreadable": "make it readable or correct its path",
    "invalid": "correct its JSON or version",
    "not_open": "use an open pull request",
    "gh_failed": "make gh able to read the repository and try again",
}


class Refused(ValueError):
    def __init__(self, reason, component=None):
        self.fields = {"reason": reason, "action": REFUSALS[reason]}
        if component is not None:
            self.fields["component"] = component


def require(ok):
    if not ok:
        raise ValueError()


def read_json(path, kind):
    try:
        raw = Path(path).read_bytes()
    except PermissionError:
        raise Refused("unreadable", kind) from None
    except OSError:
        raise Refused("missing", kind) from None
    try:
        require(len(raw) <= MAX_FILE)
        data = json.loads(raw)
        require(isinstance(data, dict) and data.get("version") == 1)
    except (ValueError, TypeError):
        raise Refused("invalid", kind) from None
    return data


def text_of(value):
    return value if isinstance(value, str) else ""


def clean(text):
    """What a comment may carry: no control characters beside a line break."""
    text = text.replace("\r\n", "\n").replace("\r", "")
    return "".join(
        c for c in text if c in "\n\t" or (c.isprintable() and ord(c) != 0x7F)
    ).strip()


def name_of(check):
    return text_of(check.get("name")) or text_of(check.get("context"))


def head_of(check):
    return text_of(check.get("head_sha")) or text_of(check.get("headSha"))


def fork_refused(check):
    """A Vercel preview that was refused for a fork is not a real failure."""
    app = check.get("app") if isinstance(check.get("app"), dict) else {}
    names = " ".join(
        [name_of(check), text_of(app.get("slug")), text_of(app.get("name"))]
    ).lower()
    if "vercel" not in names:
        return False
    output = check.get("output") if isinstance(check.get("output"), dict) else {}
    words = " ".join(
        text_of(source.get(key))
        for source, keys in (
            (check, ("description", "text", "title")),
            (output, ("title", "summary", "text")),
        )
        for key in keys
    )
    return "fork" in words.lower()


def outcome(check):
    """pass, fail, pending, skipped or cancelled, in the words of the API."""
    if "state" in check and "status" not in check and "conclusion" not in check:
        state = text_of(check.get("state")).upper()
        if state == "SUCCESS":
            return "pass"
        if state in ("FAILURE", "ERROR"):
            return "fail"
        return "pending"
    conclusion = text_of(check.get("conclusion")).lower()
    if text_of(check.get("status")).lower() != "completed" or not conclusion:
        return "pending"
    if conclusion in PASS:
        return "pass"
    if conclusion in FAIL:
        return "fail"
    if conclusion == "cancelled":
        return "cancelled"
    # Skipped, stale and anything unknown are done without a verdict.
    return "skipped"


def classify(checks, name, head):
    """What the runs of one required check on the head commit say together."""
    results = [
        outcome(c)
        for c in checks
        if isinstance(c, dict)
        and name_of(c) == name
        and head_of(c) in ("", head)
        and not fork_refused(c)
    ]
    if not results:
        return "missing"
    # A cancelled run says nothing once a real failure is known.
    if "fail" in results or all(r == "cancelled" for r in results):
        return "fail"
    if any(r in ("pending", "cancelled") for r in results):
        return "pending"
    if "skipped" in results and "pass" not in results:
        return "skipped"
    return "pass"


def repair_id(number, head):
    return f"pr-check-repair-{number}-{head[:12]}"


def draft_text(number, head, failing, hints):
    """What the agent hears: the owner's hints, or only that a check failed."""
    lines = [
        f"Pull request #{number} has failed required checks on commit {head[:12]}.",
        "",
    ]
    lines += [
        f"- {clean(name)}: {clean(hints[name])}"
        if hints.get(name)
        else f"- {clean(name)}: A required check failed."
        for name in failing
    ]
    lines += [
        "",
        "Make the change again so the named checks pass. "
        "The check and the writable files of the mission stay as they are.",
    ]
    text = "\n".join(lines)
    if len(text.encode()) > MAX_TEXT:
        # The hints are the longest part; name the checks alone.
        lines[2:-2] = [f"- {clean(name)}" for name in failing]
        text = "\n".join(lines)
        while len(text.encode()) > MAX_TEXT and len(lines) > 4:
            del lines[2]
            text = "\n".join(lines)
    return text


def gh(binary, endpoint):
    # It finds its sign-in in the owner's environment, like in a terminal.
    try:
        out = subprocess.run(
            [str(binary), "api", endpoint],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            timeout=60,
        )
    except (OSError, subprocess.SubprocessError):
        raise Refused("gh_failed", "gh") from None
    if out.returncode or len(out.stdout) > MAX_FILE:
        raise Refused("gh_failed", "gh")
    try:
        return json.loads(out.stdout)
    except ValueError:
        raise Refused("gh_failed", "gh") from None


def pull_request(binary, repo, number):
    pr = gh(binary, f"repos/{repo}/pulls/{number}")
    if not isinstance(pr, dict):
        raise Refused("gh_failed", "gh")
    if pr.get("state") != "open":
        raise Refused("not_open", "pull request")
    try:
        head = pr["head"]["sha"]
        require(SHA.fullmatch(head))
    except (KeyError, TypeError, ValueError):
        raise Refused("gh_failed", "gh") from None
    return head


def fetch(binary, repo, number):
    head = pull_request(binary, repo, number)
    checks = []
    # GitHub keeps at most 1,000 checks of a commit.
    for page in range(1, 11):
        runs = gh(binary, f"repos/{repo}/commits/{head}/check-runs?per_page=100&page={page}")
        rows = runs.get("check_runs") if isinstance(runs, dict) else None
        if not (isinstance(rows, list) and all(isinstance(c, dict) for c in rows)):
            raise Refused("gh_failed", "gh")
        checks += rows
        if len(rows) < 100:
            break
    return number, head, checks


def saved_checks(path):
    data = read_json(path, "checks")
    try:
        number = data["number"]
        head = data["head_sha"]
        checks = data["checks"]
        require(type(number) is int and number > 0)
        require(SHA.fullmatch(head))
        require(isinstance(checks, list) and all(isinstance(c, dict) for c in checks))
    except (KeyError, ValueError, TypeError):
        raise Refused("invalid", "checks") from None
    if text_of(data.get("state")) not in ("", "open"):
        raise Refused("not_open", "pull request")
    return number, head, checks


def fresh_head(app, number):
    if app.fetch:
        return pull_request(app.gh, app.repo, number)
    return saved_checks(app.checks)[1]


def newest(app, repairs):
    """The job to go on from: the latest repair with a verified change, or the first job."""
    for repair in reversed(repairs):
        if not IDENT.fullmatch(repair["id"]):
            continue
        try:
            out = subprocess.run(
                [app.spool, "queue", "status", repair["id"], "--pool", str(app.pool)],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                timeout=30,
            )
            if out.returncode == 0 and json.loads(out.stdout)["status"] == "verified":
                return repair["id"]
        except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError):
            continue
    return app.job


def revise(app, draft):
    """Hand the draft to `spool queue revise`; the text stays off argv."""
    try:
        out = subprocess.run(
            [app.spool, "queue", "revise", draft["job"], "--id", draft["id"], "--pool", str(app.pool)],
            input=json.dumps({"text": draft["text"]}).encode(),
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=30,
        )
    except (OSError, subprocess.SubprocessError):
        return False
    return out.returncode == 0


def read_state(path):
    try:
        data = json.loads(Path(path).read_bytes())
    except OSError:
        return {}
    except ValueError:
        raise Refused("invalid", "state") from None
    try:
        prs = data.get("pull_requests", {})
        require(isinstance(data, dict) and isinstance(prs, dict))
        state = {}
        for number, repairs in prs.items():
            require(isinstance(repairs, list))
            # Every recorded repair counts toward the limit, valid or not.
            require(all(isinstance(r, dict) for r in repairs))
            state[str(number)] = [
                {"id": text_of(r.get("id")), "head": text_of(r.get("head"))}
                for r in repairs
            ]
        return state
    except (ValueError, TypeError, AttributeError):
        raise Refused("invalid", "state") from None


def write_state(path, state):
    path = Path(path)
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(
        json.dumps({"version": 1, "pull_requests": state}, indent=1, sort_keys=True)
    )
    os.replace(tmp, path)


def hand_in(app, number, head, failing, draft):
    """At most two repair jobs per pull request, one per head commit."""
    state = read_state(app.state)
    repairs = state.setdefault(str(number), [])
    if any(r["id"] == draft["id"] for r in repairs):
        return "already"
    if fresh_head(app, number) != head:
        return "head_changed"
    if len(repairs) >= MAX_REPAIRS:
        return "still_failing"
    if not revise(app, draft):
        return "failed"
    repairs.append({"id": draft["id"], "head": head, "checks": failing})
    write_state(app.state, state)
    return "made"


def read_hints(path):
    data = read_json(path, "hints")
    checks = data.get("checks")
    try:
        require(isinstance(checks, dict))
        hints = {}
        for name, hint in checks.items():
            require(
                isinstance(name, str)
                and 0 < len(name) <= 200
                and (hint is None or isinstance(hint, str))
            )
            hints[name] = clean(hint or "")
        return hints
    except (ValueError, TypeError):
        raise Refused("invalid", "hints") from None


def read_mission(path):
    data = read_json(path, "mission")
    try:
        files = data.get("files")
        writable = data.get("writable")
        verify = data.get("verify")
        require(
            text_of(data.get("goal"))
            and isinstance(files, list)
            and isinstance(writable, list)
            and isinstance(verify, list) and verify
            and all(isinstance(f, str) for f in files + writable)
        )
    except (ValueError, TypeError):
        raise Refused("invalid", "mission") from None


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # The message can repeat private arguments.
        raise Refused("invalid_options")


def hand_in_with(argv, *more):
    """Print the same command with what hands it in, for whoever typed it. Spool itself starts this
    without a file, and hands it in on its own."""
    if sys.argv[0].endswith(".py"):
        windows = os.name == "nt"
        words = ["python" if windows else "python3", sys.argv[0], *argv, *more]
        line = subprocess.list2cmdline(words) if windows else shlex.join(words)
        print(f"Nothing was handed in. This does it:\n  {line}", file=sys.stderr)


def main(argv):
    cli = Parser(description=__doc__, allow_abbrev=False)
    where = cli.add_mutually_exclusive_group(required=True)
    where.add_argument("--checks", type=Path, help="saved check runs of the pull request")
    where.add_argument("--fetch", action="store_true", help="read them through gh api")
    cli.add_argument("--repo", help="owner/name of the repository, with --fetch")
    cli.add_argument("--pr", type=int, help="number of the pull request, with --fetch")
    cli.add_argument("--job", required=True, help="the queue job that made the pull request")
    cli.add_argument("--mission", required=True, type=Path, help="that job's original mission")
    cli.add_argument("--hints", required=True, type=Path, help="the owner's check-name to hint map")
    cli.add_argument("--state", type=Path, help="which repairs were made already")
    cli.add_argument("--spool", default="spool", help="the trusted Spool executable")
    cli.add_argument("--gh", default="gh", help="the trusted gh executable, with --fetch")
    cli.add_argument("--pool", type=Path, default="pool.json")
    cli.add_argument("--submit", action="store_true", help="hand the draft to spool queue revise")
    app = cli.parse_args(argv)
    if not IDENT.fullmatch(app.job):
        raise Refused("invalid_options", "job")
    if app.fetch:
        if not app.repo or not REPO.fullmatch(app.repo) or not app.pr or app.pr < 1:
            raise Refused("invalid_options", "fetch")
    elif app.repo is not None or app.pr is not None:
        raise Refused("invalid_options", "checks")
    if app.submit and app.state is None:
        raise Refused("no_state", "state")

    hints = read_hints(app.hints)
    read_mission(app.mission)
    number, head, checks = (
        fetch(app.gh, app.repo, app.pr) if app.fetch else saved_checks(app.checks)
    )
    states = {name: classify(checks, name, head) for name in hints}
    failing = [name for name, state in states.items() if state == "fail"]
    if failing:
        verdict = "failing"
    elif all(state == "pass" for state in states.values()):
        verdict = "clean"
    else:
        # Missing, pending or skipped required checks never count as a pass.
        verdict = "waiting"
    result = {
        "version": 1,
        "pull_request": number,
        "head": head,
        "required": states,
        "verdict": verdict,
    }
    if failing:
        result["failing"] = failing
        rid = repair_id(number, head)
        repairs = read_state(app.state).get(str(number), []) if app.state else []
        draft = {
            "job": newest(app, [r for r in repairs if r["id"] != rid]),
            "id": rid,
            "text": draft_text(number, head, failing, hints),
        }
        result["draft"] = draft
        if app.submit:
            result["submission"] = hand_in(app, number, head, failing, draft)
            if result["submission"] == "failed":
                print(json.dumps(result, separators=(",", ":")))
                return 1
        elif any(r["id"] == rid for r in repairs):
            result["recorded"] = True
    print(json.dumps(result, separators=(",", ":")), flush=True)
    if failing and not app.submit and "recorded" not in result:
        hand_in_with(argv, *([] if app.state else ["--state", "repairs.json"]), "--submit")
    return 0


if __name__ == "__main__":
    try:
        try:
            sys.exit(main(sys.argv[1:]))
        except BrokenPipeError:
            raise
        except Refused as error:
            print(json.dumps({"version": 1, "refused": error.fields}, separators=(",", ":")))
            sys.exit(2)
        except (ValueError, OSError, RuntimeError, TypeError, KeyError, AttributeError):
            print(json.dumps({"version": 1, "refused": {}}, separators=(",", ":")))
            sys.exit(2)
    except KeyboardInterrupt:
        sys.exit(130)
    except BrokenPipeError:
        os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())
        sys.exit(141)
