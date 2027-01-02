#!/usr/bin/env python3
"""Start, look at and stop a session on a maker's own computers.

  python3 -I -S hosted.py claude --routine trig_ID start < job.json
  python3 -I -S hosted.py codex --environment asenvcfg_ID look < session.json

`spool improve` runs it for the workers a program names in `cloud`. What a
session did is looked for in Git, so little is asked here. See docs/hosted.md.
"""
import argparse
import http.client
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time
import uuid

# What a session is paid with. Devin and Grok go on with credit once the plan
# is used up, so their account in the pool needs a limit of its own.
BILLING = {"claude": "subscription", "codex": "subscription", "devin": "credit", "grok": "credit"}
PAGES = {"claude": "https://claude.ai/code", "codex": "https://chatgpt.com/codex", "devin": "https://app.devin.ai",
         "grok": "https://grok.com/dashboard/cloud-agents"}
CLAUDE, CLAUDE_KEY = "api.anthropic.com", "CLAUDE_ROUTINE_TOKEN"
DEVIN, DEVIN_KEY = "api.devin.ai", "DEVIN_API_KEY"
GROK, GROK_KEY = "api.cursor.com", "GROK_BUILD_API_KEY"
# Some makers answer a start only once the session runs. `spool improve` gives up after 300 seconds.
START = 280


if not globals().get("READY"):
    import runpy
    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))


class Refused(Exception):
    """Nothing was started, so the job can still go to somebody else."""


class Gone(Refused):
    """Its maker knows no such session any more, so somebody deleted it there."""


class InvalidReply(Exception):
    """The request succeeded, but its response cannot establish what happened."""


def repository(remote):
    found = re.fullmatch(
        r"(?:(?:https?|ssh|git)://(?:[^/@]+@)?github\.com(?::\d+)?/|[^/@:]+@github\.com:)([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+?)(?:\.git)?/?",
        remote,
    )
    if not found or any(part in (".", "..") for part in found[1].split("/")):
        raise Refused("The project is not on github.com, where the session would look for it.")
    return found[1]


def codex_log(job):
    return Path(job["folder"], identity(job["job"]) + ".jsonl")


def codex_mark(path):
    return path.with_name(path.name + ".seen")


def codex_thread(path):
    return path.with_name(path.name + ".thread")


def codex_note(path):
    return path.with_name(path.name + ".process")


def began(pid):
    """When this process began, in words that only this computer understands. None if it is gone."""
    if sys.platform == "linux":
        try:
            state, *rest = Path(f"/proc/{pid}/stat").read_text().rpartition(")")[2].split()
        except (FileNotFoundError, ProcessLookupError):
            return None
        return None if state in "ZX" else rest[18]
    said = subprocess.run(["/bin/ps", "-o", "stat=,lstart=", "-p", str(pid)], env=dict(LC_ALL="C", TZ="UTC"),
                          stdout=subprocess.PIPE, timeout=20).stdout.decode().split()
    return None if not said or said[0].startswith("Z") else " ".join(said[1:])


def codex_gone(path):
    """Whether nobody writes the log any more. Its number alone can belong to another process by now."""
    try:
        pid, at = json.loads(codex_note(path).read_text())
        return began(pid) != at
    except (OSError, ValueError, TypeError, subprocess.SubprocessError):
        return False


def codex_note_thread(path, event):
    thread = identity(event["thread_id"])
    try:
        codex_thread(path).write_text(json.dumps(thread))
    except OSError:
        pass
    return thread


def codex_events(lines, *kinds):
    need = tuple(kind.encode() for kind in kinds)
    for line in lines:
        if need and not any(part in line for part in need):
            continue
        for part in line.decode("utf-8", "replace").splitlines():
            try:
                event = json.loads(part)
            except ValueError:
                continue
            if isinstance(event, dict) and (not kinds or event.get("type") in kinds):
                yield event


def codex_start(args, job):
    """Codex stays connected until the session has answered. So it goes on by
    itself, and what it says is read from a file."""
    try:
        path = codex_log(job)
    except ValueError:
        raise Refused("The job identity is not a safe file name.") from None
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
    except OSError as failed:
        raise Refused(f"The Codex log could not be created: {failed.strerror or failed}.") from None
    argv = [getattr(args, "cli", None) or "codex", "exec", "--cloud", "--env", args.environment, "--ignore-user-config",
            "--skip-git-repo-check", "--json", *(["--model", args.model] if args.model else []), "-"]
    try:
        # A second session for a job ends here. Only the owner of the log may read what Codex says.
        log = open(path, "xb", opener=lambda name, flags: os.open(name, flags, 0o600))
    except FileExistsError:
        try:
            return started("codex", json.loads(codex_thread(path).read_text()))
        except (OSError, ValueError, TypeError):
            pass
        with path.open("rb") as old:
            for event in codex_events(old, "thread.started"):
                return started("codex", codex_note_thread(path, event))
        raise
    except OSError as failed:
        raise Refused(f"The Codex log could not be created: {failed.strerror or failed}.") from None
    with log:
        try:
            codex_mark(path).unlink(missing_ok=True)
            env = {key: value for key, value in os.environ.items()
                   if key not in (CLAUDE_KEY, DEVIN_KEY, GROK_KEY)}
            run = subprocess.Popen(argv, cwd=path.parent, start_new_session=True, env=env,
                                   stdin=subprocess.PIPE, stdout=log, stderr=log)
        except OSError as failed:
            run = failed
    if isinstance(run, OSError):
        path.unlink(missing_ok=True)
        raise Refused(f"`codex` could not be started: {run.strerror or run}.") from None
    try:
        codex_note(path).write_text(json.dumps([run.pid, began(run.pid)]))
    except (OSError, subprocess.SubprocessError):
        pass  # Then only the log says when it ends.
    try:
        run.stdin.write(job["task"].encode())
        run.stdin.close()
    except BrokenPipeError:
        pass  # It has ended, and says why below.
    end = time.monotonic() + args.seconds
    over, pending, signed_out, last, delay = False, b"", False, "nothing", 0.2
    with path.open("rb") as log:
        while True:
            over = run.poll() is not None
            while True:
                chunk = log.read(1 << 16)
                if not chunk:
                    if not over and run.poll() is not None:
                        over = True
                        continue
                    if not (over and pending):
                        break
                delay = 0.2
                pending += chunk
                lines = pending.splitlines(True)
                pending = b"" if over and not chunk or lines[-1].endswith(b"\n") else lines.pop()
                if not signed_out and any(b"Not logged in" in line for line in lines):
                    signed_out = True
                for line in reversed(lines):
                    if line.strip():
                        last = line.decode("utf-8", "replace").strip()
                        last = "".join(ch for ch in last if ch.isprintable())
                        break
                for event in codex_events(lines, "thread.started"):
                    return started("codex", codex_note_thread(path, event))
                if not chunk:
                    break
                if not over and time.monotonic() >= end:
                    over = run.poll() is not None
                    if not over:
                        break
            if over or time.monotonic() >= end:
                break
            time.sleep(min(delay, max(0, end - time.monotonic())))
            delay = min(5.0, delay * 2)
    if over:
        path.unlink()
        codex_note(path).unlink(missing_ok=True)
        raise Refused("Codex is not signed in. Run `codex login`." if signed_out else
                      f"Codex started no session. It said: {last.rstrip('.')[:200]}. Its environment has to be "
                      "published, with this project in it: https://chatgpt.com/codex/settings/environments")
    raise TimeoutError


def failure(said=None):
    """What a look adds where the maker itself calls the session failed."""
    said = "".join(ch for ch in said if ch.isprintable()).strip(" .")[:200] if isinstance(said, str) else ""
    return dict(failed=True, why=f"The session failed{': ' + said if said else ''}.")


def codex_look(args, job):
    # The log is only added to. An unfinished line is read again only when
    # its end arrives.
    path = codex_log(job)
    mark = codex_mark(path)
    try:
        old = json.loads(mark.read_text())
        at, ended = old["at"], old["end"]
        if type(at) is not int or at < 0 or type(ended) is not bool:
            raise ValueError
        if ended:
            return dict(state="ended", **old.get("more", {}))
        seen = old.get("seen")
        if type(seen) is not int or seen < at:
            raise ValueError
    except (OSError, ValueError, KeyError, TypeError):
        at, ended, seen = None, False, None
    # Asked before the log is read, since its last line can come in between.
    gone = codex_gone(path)
    size, more = path.stat().st_size, {}
    if size == seen and not gone:
        return dict(state="working")
    if seen is None or seen > size:
        at = seen = 0
    at = max(at, size - (1 << 16))
    seen = max(seen, at)
    fresh = b""
    if seen < size:
        with path.open("rb") as log:
            log.seek(seen)
            fresh = log.read()
    lines = fresh.splitlines(True)
    if any(line.endswith((b"\n", b"\r")) for line in lines):
        data = fresh
        if at < seen:
            with path.open("rb") as log:
                log.seek(at)
                data = log.read(seen - at) + fresh
            lines = data.splitlines(True)
        if lines and not lines[-1].endswith((b"\n", b"\r")):
            data = data[:-len(lines.pop())]
        last = next(codex_events(reversed(lines), "turn.completed", "turn.failed"), None)
        ended = last is not None
        if ended and last["type"] == "turn.failed":
            error = last.get("error")
            more = failure(error.get("message") if isinstance(error, dict) else None)
        at += len(data)
    # A restart or a broken line ends the program without a last word. What the session did
    # still shows in Git, so this is no failure.
    ended = ended or gone
    try:
        mark.write_text(json.dumps(dict(at=at, end=ended, seen=seen + len(fresh), more=more)))
    except OSError:
        pass
    return dict(state="ended" if ended else "working", **more)


def identity(text):
    if not re.fullmatch(r"[\w-]{1,128}", text):
        raise ValueError("odd identity")
    return text


def token(name):
    key = os.environ.get(name, "")
    return key if re.fullmatch(r"[\w.-]{8,512}", key, re.ASCII) else None


def api(host, name, method, path, body=None, headers=None, wait=30):
    """One request to a maker's own service, with `wait` seconds for it. No redirect is followed."""
    key = token(name)
    if not key:
        raise Refused(f"{name} is not set.")
    end = time.monotonic() + wait
    line = http.client.HTTPSConnection(host, timeout=min(wait, 30), context=trust())
    try:
        try:
            line.connect()
        except OSError:
            raise Refused(f"{host} cannot be reached.") from None
        line.sock.settimeout(max(1, end - time.monotonic()))
        line.request(method, path, None if body is None else json.dumps(body).encode(), {
            "Authorization": "Bearer " + key, "Content-Type": "application/json", "User-Agent": "Spool",
            **(headers or {})})
        reply = line.getresponse()
        if method == "GET" and reply.status in (404, 410):
            raise Gone(f"{host} knows nothing of it.")
        # 409 says that it knows this job, so a session may work on it.
        if 400 <= reply.status < 500 and reply.status != 409:
            raise Refused(f"{host} refused with status {reply.status}. Check {name}, the settings there and what the "
                          "plan has left.")
        if not 200 <= reply.status < 300:
            raise OSError(reply.status)
        raw = reply.read(4 << 20)
    finally:
        line.close()
    try:
        return json.loads(raw.strip() or b"{}")
    except (ValueError, TypeError):
        raise InvalidReply(f"{host} returned invalid JSON.") from None


def pull_request(items, field, remote):
    if not isinstance(items, list) or not items:
        return
    own = repository(remote).casefold()
    for item in items:
        link = item.get(field) if isinstance(item, dict) else None
        found = isinstance(link, str) and re.fullmatch(
            r"https://github\.com/([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)/pull/\d+", link)
        if found and found[1].casefold() == own:
            return link


def started(maker, session_id, link=None):
    hosts = {"claude": r"claude\.ai", "devin": r"app\.devin\.ai", "grok": r"(?:cursor|grok)\.com"}
    url = link if isinstance(link, str) and re.fullmatch(rf"https://{hosts[maker]}/[\x21-\x7e]*", link) else PAGES[maker]
    return dict(state="started", id=identity(session_id), url=url)


def status_is_working(now, working, ended):
    found = now["status"]
    if not isinstance(found, str) or found not in working + ended:
        raise ValueError("odd status")
    return found in working


def claude_start(args, job):
    """`claude --cloud` starts nothing without somebody at the keyboard. A
    routine is its maker's way for a program. It keeps the repository, the model
    and the owner's word that it may do what comes in."""
    made = api(CLAUDE, CLAUDE_KEY, "POST", f"/v1/claude_code/routines/{args.routine}/fire", dict(text=job["task"]),
               {"anthropic-version": "2026-10-21", "anthropic-beta": "experimental-cc-routine-2026-04-01"}, START)
    return started("claude", made["claude_code_session_id"], made.get("claude_code_session_url"))


def devin(args, method, path="", body=None, wait=30):
    return api(DEVIN, DEVIN_KEY, method, f"/v3/organizations/{identity(args.organization)}/sessions{path}", body,
               wait=wait)


def devin_start(args, job):
    made = devin(args, "POST", body=dict(
        prompt=job["task"], title=job["title"], repos=[repository(job["remote"])], tags=["spool"],
        max_acu_limit=args.most_acus), wait=START)
    return started("devin", made["session_id"], made.get("url"))


def devin_look(args, job):
    now = devin(args, "GET", "/" + identity(job["id"]))
    detail = now.get("status_detail")
    detail = detail if isinstance(detail, str) else ""
    over = not status_is_working(now, ("new", "claimed", "running", "resuming"), ("exit", "error", "suspended")) or detail == "finished"
    return dict(state="ended" if over else "waiting" if detail.startswith("waiting") else "working",
                pull_request=pull_request(now.get("pull_requests"), "pr_url", job["remote"]),
                **(failure(detail) if now["status"] == "error" else {}))


def devin_stop(args, job):
    devin(args, "DELETE", f"/{identity(job['id'])}?archive=true")


def grok(method, path, body=None, wait=30):
    return api(GROK, GROK_KEY, method, "/v1/agents" + path, body, wait=wait)


def grok_start(args, job):
    commit = job["commit"]
    if not isinstance(commit, str) or not re.fullmatch(r"(?:[0-9a-f]{40}|[0-9a-f]{64})", commit):
        raise Refused("The commit is not a full hash.")
    remote = "https://github.com/" + repository(job["remote"])
    # The same job always has the same identity, so it cannot begin twice.
    own = "bc-" + str(uuid.uuid5(uuid.NAMESPACE_URL, f"{remote}/{commit}/{job['job']}"))
    body = dict(agentId=own, name=job["title"], prompt=dict(text=job["task"]), autoCreatePR=True,
                repos=[dict(url=remote, startingRef=commit)])
    if args.model:
        body["model"] = dict(id=args.model)
    try:
        made = grok("POST", "", body, START - 20)["agent"]
        return started("grok", made["id"], made.get("url"))
    except Refused:
        raise
    except Exception as failed:
        # It can run all the same, and then it has the name that it was given here.
        try:
            return started("grok", own, grok("GET", "/" + own, wait=10).get("url"))
        except Exception:
            raise failed from None


def grok_run(job):
    agent = "/" + identity(job["id"])
    return f"{agent}/runs/" + identity(grok("GET", agent)["latestRunId"])


def grok_look(args, job):
    now = grok("GET", grok_run(job))
    works = status_is_working(now, ("CREATING", "RUNNING", "WAITING_FOR_BACKGROUND_WORK"), ("FINISHED", "FAILED"))
    git = now.get("git")
    return dict(state="working" if works else "ended",
                pull_request=pull_request(git.get("branches") if isinstance(git, dict) else None, "prUrl", job["remote"]),
                **(failure() if now["status"] == "FAILED" else {}))


def grok_stop(args, job):
    grok("POST", grok_run(job) + "/cancel", {})


# Claude and Codex offer no command that looks at a session or stops it.
ACTIONS = {
    "claude": dict(start=claude_start),
    "codex": dict(start=codex_start, look=codex_look),
    "devin": dict(start=devin_start, look=devin_look, stop=devin_stop),
    "grok": dict(start=grok_start, look=grok_look, stop=grok_stop),
}


def missing_settings(args):
    checks = {
        "claude": [(token(CLAUDE_KEY), CLAUDE_KEY),
                   (re.fullmatch(r"trig_[\w-]{1,120}", args.routine or ""), "--routine (trig_...)")],
        "codex": [(re.fullmatch(r"asenvcfg_[\w-]{1,112}", args.environment or ""), "--environment (asenvcfg_...)"),
                  ((args.seconds or 0) > 0, "--seconds (> 0)")],
        "devin": [(token(DEVIN_KEY), DEVIN_KEY),
                  (re.fullmatch(r"[\w-]{1,128}", args.organization or ""), "--organization"),
                  ((args.most_acus or 0) > 0, "--most-acus (> 0)")],
        "grok": [(token(GROK_KEY), GROK_KEY)],
    }
    return [name for ok, name in checks[args.maker] if not ok]


def lacks(args):
    """What is missing for a start. A missing sign-in shows only there, because
    to ask for it can take longer than a probe may."""
    if args.maker == "codex":
        found = shutil.which(args.maker)
        if not found:
            return "cli_missing"
        args.cli = os.path.abspath(found)
    return "settings_missing" if missing_settings(args) else None


def answer(args):
    if args.probe:
        missing = lacks(args)
        if missing:
            return dict(state="unavailable", evidence=missing)
        return dict(state="available", evidence="worker_ready", billing_class=BILLING[args.maker],
                    target=dict(kind="hosted_session", provider=args.maker))
    try:
        job = json.load(sys.stdin)
        if not isinstance(job, dict):
            raise ValueError("expected a JSON object")
    except ValueError as failed:
        why = f"The job is not valid JSON: {failed}."
        if args.action == "start":
            return dict(state="refused", why=why)
        return dict(state="unknown", why=why)
    act = ACTIONS[args.maker].get(args.action)
    if args.action == "start":
        try:
            missing = lacks(args)
            if missing:
                raise Refused(
                    f"`{args.maker}` is not installed or not on PATH. Install it and see docs/hosted.md."
                    if missing == "cli_missing" else
                    f"Missing or invalid {args.maker} setting: {', '.join(missing_settings(args))}. "
                    "See docs/hosted.md."
                )
            for key in {"claude": ("remote", "task"), "codex": ("folder", "job", "remote", "task"),
                        "devin": ("remote", "task", "title"),
                        "grok": ("commit", "job", "remote", "task", "title")}[args.maker]:
                if not isinstance(job.get(key), str):
                    raise Refused(f"The job needs a text field {key}.")
            # A routine or an environment has a repository of its own, and that can be another one.
            job["task"] = (f"This is about {repository(job['remote'])} on GitHub. If that is not the repository "
                           f"you have, change nothing. Do not wait for a person: if a choice is unclear, make "
                           f"the smallest safe choice and go on; if no choice is safe, stop and say why.\n\n{job['task']}")
            return act(args, job)
        except Refused as no:
            return dict(state="refused", why=str(no))
        except Exception as failed:
            detail = f"{failed} " if isinstance(failed, InvalidReply) else ""
            return dict(state="unclear", why=f"{detail}{args.maker} did not say whether it started a session. "
                                             f"Look for one at {PAGES[args.maker]}.")
    if not act:
        if args.action == "look":
            return dict(state="unknown")
        return dict(state="by_hand", why=f"Spool cannot stop this session. Open {PAGES[args.maker]} and stop it there.")
    try:
        said = act(args, job)
        return said if args.action == "look" else dict(state="stopped")
    except Gone:
        return dict(state="ended" if args.action == "look" else "stopped")
    except Exception:
        pass
    if args.action == "stop":
        # One that is over can refuse to be stopped.
        try:
            if ACTIONS[args.maker]["look"](args, job)["state"] == "ended":
                return dict(state="stopped")
        except Gone:
            return dict(state="stopped")
        except Exception:
            pass
    return dict(state="unknown")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0], allow_abbrev=False)
    parser.add_argument("maker", choices=ACTIONS)
    parser.add_argument("action", nargs="?", choices=["start", "look", "stop"])
    parser.add_argument("--model", help="Codex and Grok: the model to ask for")
    parser.add_argument("--routine", help="Claude: the ID of a routine with an API trigger")
    parser.add_argument("--environment", help="Codex: the ID of an environment saved and published there")
    parser.add_argument("--organization", help="Devin: the ID of your organization there")
    parser.add_argument("--most-acus", type=int, help="Devin: end a session that has used this many ACUs")
    parser.add_argument("--seconds", type=int, default=120, help="Codex: how long a start may take")
    parser.add_argument("--probe", action="store_true", help="only say whether a start can be tried")
    # The action comes last, after the options. Python before 3.12 needs this for it.
    args = parser.parse_intermixed_args()
    if not args.probe and not args.action:
        parser.error("say start, look or stop")
    print(json.dumps(dict(version=1, **answer(args))))


if __name__ == "__main__":
    main()
