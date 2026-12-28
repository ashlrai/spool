#!/usr/bin/env python3
"""Start, look at and stop a session on a maker's own computers.

  python3 -I -S hosted.py claude --routine trig_ID start < job.json
  python3 -I -S hosted.py codex --environment asenvcfg_ID look < session.json

`spool improve` runs it for the workers a program names in `cloud`. What a
session did is looked for in Git, so little is asked here. See docs/hosted.md.
"""
import argparse
import contextlib
import functools
import http.client
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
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
LINE_ENDS = re.compile(rb"[\n\r\v\f\x1c\x1d\x1e]")
RARE_ENDS = re.compile(rb"[\v\f\x1c\x1d\x1e]")
# bytes.splitlines passes these by. \x85 can be part of a UTF-8 character, so it stays.
NEWLINES = bytes.maketrans(b"\v\f\x1c\x1d\x1e", b"\n" * 5)
TURN_ENDS = re.compile(rb'"type"\s*:\s*"(?:turn\.completed|turn\.failed)"')
THREAD_STARTS = re.compile(rb'"type"\s*:\s*"(?:thread\.started)"')
TERMINAL_CODES = re.compile(rb"\x1b\[[0-?]*[ -/]*[@-~]")
UNICODE_ENDS = re.compile("[\x85\u2028\u2029]")


if not globals().get("READY"):
    import runpy
    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

trust = functools.cache(trust)


class Refused(Exception):
    """Nothing was started, so the job can still go to somebody else."""


class InvalidReply(Exception):
    """The request succeeded, but its response cannot establish what happened."""


class CodexStartTimeout(TimeoutError):
    """Codex has not confirmed a session before its start deadline."""


def repository(remote):
    found = re.fullmatch(
        r"(?:(?:https?|ssh|git)://(?:[^/@]+@)?github\.com(?::\d+)?/|[^/@:]+@github\.com:)([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+?)(?:\.git)?/?",
        remote, re.IGNORECASE | re.ASCII,
    )
    if not found or any(part in (".", "..") for part in found[1].split("/")):
        raise Refused("The project is not on github.com, where the session would look for it.")
    return found[1]


def codex_log(job):
    try:
        name = identity(job["job"])
        if name != name.lower():
            raise ValueError
    except ValueError:
        raise Refused("The job identity is not a safe file name.") from None
    return Path(job["folder"], name + ".jsonl")


def codex_mark(path):
    return path.with_name(path.name + ".seen")


def codex_thread(path):
    return path.with_name(path.name + ".thread")


def codex_stat(path):
    checked = path.lstat()
    if stat.S_ISLNK(checked.st_mode):
        raise OSError("The file is a symbolic link.")
    if not stat.S_ISREG(checked.st_mode):
        raise OSError("The file is not a regular file.")
    if checked.st_nlink != 1:
        raise OSError("The file has another hard link.")
    return checked


def codex_check_folder(folder):
    checked = folder.lstat()
    if stat.S_ISLNK(checked.st_mode):
        raise OSError("The log folder is a symbolic link.")
    if not stat.S_ISDIR(checked.st_mode):
        raise OSError("The log folder is not a directory.")


def codex_read(path, checked=None):
    if checked is None:
        checked = codex_stat(path)
    file = path.open("rb")
    opened = os.fstat(file.fileno())
    if (checked.st_dev, checked.st_ino) != (opened.st_dev, opened.st_ino) or opened.st_nlink != 1:
        file.close()
        raise OSError("The file changed while it was opened.")
    return file


def codex_read_text(path):
    with codex_read(path) as file:
        return file.read().decode()


def codex_write_json(path, data):
    temp = path.with_name(f"{path.name}.{uuid.uuid4().hex}.tmp")
    try:
        file = temp.open("x")
    except OSError:
        return
    try:
        with file:
            file.write(json.dumps(data))
        temp.replace(path)
    except OSError:
        with contextlib.suppress(OSError):
            temp.unlink()


def codex_note_thread(path, event):
    thread = identity(event["thread_id"])
    codex_write_json(codex_thread(path), thread)
    return thread


def codex_escaped(line, need):
    at, seen = 0, set()
    while True:
        at = line.find(b"\\u00", at)  # Only these can be ASCII.
        if at < 0:
            return False
        digits = line[at + 2:at + 6]
        at += 2
        if digits in seen:
            continue
        if len(seen) < 256:
            seen.add(digits)
        try:
            escaped = int(digits, 16)
        except ValueError:
            escaped = -1
        if 0 <= escaped < 128 and any(escaped in part for part in need):
            return True


def codex_events(lines, *kinds):
    need = tuple(kind.encode() for kind in kinds)
    if kinds == ("thread.started",):
        typed, mentions = THREAD_STARTS, (b"thread.started",)
    elif kinds == ("turn.completed", "turn.failed"):
        typed, mentions = TURN_ENDS, need
    else:
        typed = re.compile(rb'"type"\s*:\s*"(?:' + b"|".join(re.escape(part) for part in need) + rb')"') if need else None
        mentions = ()
    for line in lines:
        # An escaped key or event name can still match after JSON decoding.
        mentioned = not mentions or any(mention in line for mention in mentions)
        if (typed and (not mentioned or not typed.search(line))
                and not codex_escaped(line, (b"type", *need))):
            continue
        try:
            text = line.decode("utf-8")
        except UnicodeDecodeError:
            continue
        if UNICODE_ENDS.search(text):
            continue
        for part in text.splitlines():
            try:
                event = json.loads(part)
            except ValueError:
                continue
            if isinstance(event, dict) and (not kinds or event.get("type") in kinds):
                if event.get("type") == "thread.started":
                    try:
                        identity(event["thread_id"])
                    except (KeyError, TypeError, ValueError):
                        continue
                yield event


def codex_heard(lines, signed_out, last):
    # Whether Codex is signed out, and the last thing it said.
    signed_out = signed_out or any(b"Not logged in" in line for line in lines)
    for line in reversed(lines):
        text = TERMINAL_CODES.sub(b"", line).decode("utf-8", "replace")
        text = "".join(ch for ch in text if ch.isprintable()).strip()
        if text:
            return signed_out, text
    return signed_out, last


def codex_lines(pending, chunk):
    # The lines that are whole now, and the rest. An empty chunk means that nothing more comes.
    if RARE_ENDS.search(chunk):
        chunk = chunk.translate(NEWLINES)
    pending += chunk
    if chunk and not LINE_ENDS.search(chunk):
        return [], pending
    lines = pending.splitlines(True)
    return lines, lines.pop() if chunk and not LINE_ENDS.search(lines[-1][-1:]) else bytearray()


def codex_start(args, job):
    """Codex stays connected until the session has answered. So it goes on by
    itself, and what it says is read from a file."""
    path = codex_log(job)
    try:
        task = job["task"].encode()
    except UnicodeEncodeError:
        raise Refused("The task has a lone Unicode surrogate and cannot be written as UTF-8.") from None
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
    except OSError as failed:
        raise Refused(f"The Codex log folder could not be created: {failed.strerror or failed}.") from None
    try:
        codex_check_folder(path.parent)
    except OSError as failed:
        raise Refused(f"The Codex log folder is not usable: {failed}") from None
    argv = [getattr(args, "cli", None) or "codex", "exec", "--cloud", "--env", args.environment, "--ignore-user-config",
            "--skip-git-repo-check", "--json", *(["--model", args.model] if args.model else []), "-"]
    try:
        log = path.open("xb")  # A second session for a job ends here.
    except FileExistsError:
        checked = codex_stat(path)
        try:
            return started("codex", json.loads(codex_read_text(codex_thread(path))))
        except (OSError, ValueError, TypeError, InvalidReply):
            pass
        with codex_read(path, checked) as old:
            for event in codex_events(old, "thread.started"):
                return started("codex", codex_note_thread(path, event))
        raise
    except OSError as failed:
        raise Refused(f"The Codex job log could not be created: {failed.strerror or failed}. "
                      "Check that Spool can write to the log folder.") from None
    with log:
        created = os.fstat(log.fileno())
        try:
            codex_mark(path).unlink(missing_ok=True)
            codex_thread(path).unlink(missing_ok=True)
            env = {key: value for key, value in os.environ.items()
                   if key in ("HOME", "PATH", "TMPDIR", "USER", "LOGNAME", "SHELL", "LANG",
                              "CODEX_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME",
                              "OPENAI_API_KEY", "CODEX_API_KEY", "HTTPS_PROXY", "HTTP_PROXY",
                              "NO_PROXY", "SSL_CERT_FILE", "SSL_CERT_DIR", "NODE_EXTRA_CA_CERTS",
                              "https_proxy", "http_proxy", "no_proxy", "ALL_PROXY", "all_proxy")
                   or key in ("LC_ALL", "LC_COLLATE", "LC_CTYPE", "LC_MESSAGES", "LC_MONETARY",
                              "LC_NUMERIC", "LC_TIME", "LC_ADDRESS", "LC_IDENTIFICATION",
                              "LC_MEASUREMENT", "LC_NAME", "LC_PAPER", "LC_TELEPHONE")}
            errors = tempfile.TemporaryFile()
            with tempfile.TemporaryFile() as given:  # A pipe would wait for Codex to read a long task.
                given.write(task)
                given.seek(0)
                run = subprocess.Popen(argv, cwd=path.parent, start_new_session=True, env=env,
                                       stdin=given, stdout=log, stderr=errors)
        except OSError as failed:
            run = failed
    if isinstance(run, OSError):
        path.unlink(missing_ok=True)
        raise Refused(f"`codex` could not be started: {run.strerror or run}.") from None
    end = time.monotonic() + args.seconds
    over, pending, signed_out, last, delay = False, bytearray(), False, "nothing", 0.2
    begun = False  # Also when the session's identity cannot be used.
    checked = codex_stat(path)
    if (checked.st_dev, checked.st_ino) != (created.st_dev, created.st_ino):
        raise OSError("The file changed while the session started.")
    with codex_read(path, checked) as log:
        while True:
            over, got = run.poll() is not None, False
            while True:
                chunk = log.read(1 << 16)
                if not chunk:
                    if not over:
                        over = run.poll() is not None
                        if over:
                            continue
                        break
                    if not pending:
                        break
                got = True
                lines, pending = codex_lines(pending, chunk)
                signed_out, last = codex_heard(lines, signed_out, last)
                starts = [line for line in lines if b"thread.started" in line
                          or codex_escaped(line, (b"type", b"thread.started"))]
                for event in codex_events(starts, "thread.started"):
                    errors.close()
                    return started("codex", codex_note_thread(path, event))
                begun = begun or any(THREAD_STARTS.search(line) for line in starts)
                if not chunk:
                    break
                if not over and time.monotonic() >= end:
                    over = run.poll() is not None
                    if not over:
                        break
            if over or time.monotonic() >= end:
                break
            delay = 0.2 if got else delay
            time.sleep(min(delay, max(0, end - time.monotonic())))
            delay = min(5.0, delay * 2)
    # A signal can end Codex after it asked for a session and before it says so.
    # Without an error it can have run a session that its log does not name.
    if over and (begun or run.poll() <= 0):  # The log stays, so the job cannot begin twice.
        errors.close()
        raise InvalidReply("codex returned no usable session identity.")
    if over:
        errors.seek(0)
        pending = bytearray()
        while True:
            chunk = errors.read(1 << 16)
            if not chunk and not pending:
                break
            lines, pending = codex_lines(pending, chunk)
            signed_out, last = codex_heard(lines, signed_out, last)
            if not chunk:
                break
        errors.close()
        # The longer first: one key can be the start of the other.
        for key in sorted(("".join(ch for ch in env.get(name, "").strip() if ch.isprintable())
                           for name in ("OPENAI_API_KEY", "CODEX_API_KEY")), key=len, reverse=True):
            if key:
                last = last.replace(key, "[hidden]")
        last = re.sub(r"://[^/\s]*@", "://[hidden]@", last)
        last = re.sub(r"(?<![^\s/=])[^\s/:=]*:[^\s/]*@", "[hidden]@", last)  # A proxy can be set without a scheme.
        path.unlink()
        raise Refused("Codex is not signed in. Run `codex login`." if signed_out else
                      f"Codex started no session. It said: {last.rstrip('.')[:200]}. Its environment has to be "
                      "published, with this project in it: https://chatgpt.com/codex/settings/environments")
    errors.close()
    raise CodexStartTimeout


def codex_look(args, job):
    kept = {}  # Where the last piece ended, also when the mark cannot be written.
    logs = {}  # Opened once, however many pieces there are.
    rest = bytearray()  # What the last piece had after its last line end.
    path = codex_log(job)
    try:
        codex_check_folder(path.parent)
        checked = codex_stat(path)  # Once, too. A log that grows meanwhile is for the next look.
    except FileNotFoundError:
        raise InvalidReply("The Codex job log is missing. Session completion cannot be confirmed. "
                           f"Open {PAGES['codex']} to check the session.") from None
    try:
        while True:
            said = codex_step(path, checked, kept, logs, rest)
            if said:
                return said
    finally:
        for log in logs.values():
            log.close()


def codex_step(path, checked, kept, logs, rest):
    # The log is only added to. An unfinished line is read again only when
    # its end arrives.
    size = checked.st_size
    mark = codex_mark(path)
    try:
        old = kept or json.loads(codex_read_text(mark))
        at, ended = old["at"], old["end"]
        seen = old.get("seen")
        if (type(at) is not int or at < 0 or type(ended) is not bool
                or type(seen) is not int or seen < at or seen > size
                or old.get("dev") != checked.st_dev or old.get("ino") != checked.st_ino):
            raise ValueError
    except (OSError, ValueError, KeyError, TypeError):
        at, ended, seen = None, False, None
    if ended:
        return dict(state="ended")
    if size == seen:
        return dict(state="working")
    first = seen is None
    if first:
        at = seen = 0
    fresh = data = b""
    if seen < size:
        key = checked.st_dev, checked.st_ino
        with contextlib.nullcontext(logs.get(key) or logs.setdefault(key, codex_read(path, checked))) as log:
            # A turn mostly ends in the last lines, so a long piece is tried from there first.
            # Its line can be long or have more after it, so a very long piece is tried from further back, too.
            for tail, least in ((1 << 12, 1 << 16), (1 << 16, 1 << 20)):
                if kept or size - seen <= least or first and tail > 1 << 12:
                    break
                log.seek(size - tail)
                sample = log.read(tail)
                possible = TURN_ENDS.search(sample) or codex_escaped(
                    sample, (b"type", b"turn.completed", b"turn.failed"))
                if possible:
                    lines = sample.splitlines(True)
                    if lines and not LINE_ENDS.search(lines[-1][-1:]):
                        lines.pop()
                    if lines:
                        lines.pop(0)
                    if any(codex_events(lines, "turn.completed", "turn.failed")):
                        codex_write_json(mark, dict(at=size, end=True, seen=size,
                                                    dev=checked.st_dev, ino=checked.st_ino))
                        return dict(state="ended")
            most = 1 << 16
            if first and size > 1 << 16:
                most -= 1 << 12
            log.seek(seen)
            fresh = log.read(min(most, size - seen))
            if LINE_ENDS.search(fresh):
                data = fresh
                if at < seen:
                    if len(rest) < seen - at:  # An earlier look read the start of this line.
                        log.seek(at)
                        rest[:] = log.read(seen - at)
                    data = bytes(rest) + fresh
            else:
                rest += fresh
    if data:
        if RARE_ENDS.search(data):
            data = data.translate(NEWLINES)
        end = len(data) if data.endswith((b"\n", b"\r")) else max(data.rfind(b"\n"), data.rfind(b"\r")) + 1
        if end and (TURN_ENDS.search(data) or codex_escaped(data, (b"type", b"turn.completed", b"turn.failed"))):
            whole = data if end == len(data) else data[:end]
            ended = any(codex_events(whole.splitlines(True), "turn.completed", "turn.failed"))
        at += end
        rest[:] = data[end:]
    kept.update(at=at, end=ended, seen=seen + len(fresh), dev=checked.st_dev, ino=checked.st_ino)
    if fresh and not ended and kept["seen"] < size and not first:
        return None
    codex_write_json(mark, kept)
    return dict(state="ended" if ended else "working")


def identity(text):
    if not re.fullmatch(r"[\w-]{1,128}", text, re.ASCII):
        raise ValueError("odd identity")
    return text


def token(name):
    key = os.environ.get(name, "")
    return key if re.fullmatch(r"[\w.-]{8,512}", key, re.ASCII) else None


def api(host, name, method, path, body=None, headers=None):
    """One request to a maker's own service. No redirect is followed."""
    key = token(name)
    if not key:
        raise Refused(f"{name} is not set. Set it and see docs/hosted.md." if not os.environ.get(name) else
                      f"{name} is not a valid API key. Check it for spaces, newlines or truncation.")
    try:
        line = http.client.HTTPSConnection(host, timeout=30, context=trust())
    except OSError as failed:
        raise Refused(f"The trusted certificates could not be loaded: {failed.strerror or failed}. "
                      "No session request was sent. Check the certificate trust settings and try again.") from None
    try:
        try:
            line.connect()
        except ssl.SSLError as failed:
            raise Refused(f"{host} could not be reached over a trusted connection: {failed}. "
                          "No session request was sent. Check the certificate trust settings and the "
                          "network, then try again.") from None
        except OSError:
            raise Refused(f"{host} cannot be reached. No session request was sent. "
                          "Check the network connection and try again.") from None
        line.request(method, path, None if body is None else json.dumps(body).encode(), {
            "Authorization": "Bearer " + key, "Content-Type": "application/json", "User-Agent": "Spool",
            **(headers or {})})
        reply = line.getresponse()
        good = 200 <= reply.status < 300  # Any other status says enough without its body.
        raw = reply.read((4 << 20) + 1) if good else b""
        if good and reply.length is not None and reply.length > 0 and len(raw) <= 4 << 20:
            raise InvalidReply(f"{host} did not send a complete answer.")
    except (OSError, http.client.HTTPException):
        raise InvalidReply(f"{host} did not send a complete answer.") from None
    finally:
        line.close()
    # A timeout or conflict does not prove that no session started.
    if reply.status == 429:
        raise Refused(f"{host} is limiting requests. Try again later.")
    if 400 <= reply.status < 500 and reply.status not in (408, 409):
        raise Refused(f"{host} refused with status {reply.status}. Check {name}, the settings there and what the "
                      "plan has left.")
    if not good:
        raise OSError(reply.status)
    if len(raw) > 4 << 20:
        raise InvalidReply(f"{host} returned an answer that is too large.")
    try:
        data = json.loads(raw.strip() or b"{}")
    except (ValueError, TypeError):
        raise InvalidReply(f"{host} returned invalid JSON.") from None
    if not isinstance(data, dict):
        raise InvalidReply(f"{host} returned invalid JSON.")
    return data


def pull_request(items, field, remote):
    if not isinstance(items, list) or not items:
        return
    base = "https://github.com/"
    expected = None
    seen = set()
    for item in items:
        link = item.get(field) if isinstance(item, dict) else None
        if not isinstance(link, str) or not link.startswith(base) or link in seen:
            continue
        seen.add(link)
        if expected is None:
            expected = repository(remote).casefold() + "/pull/"
            end = len(base) + len(expected)
        if link[len(base):end].casefold() != expected:
            continue
        if re.fullmatch(r"https://github\.com/[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+/pull/[0-9]+", link):
            return link


def started(maker, session_id, link=None):
    hosts = {"claude": r"claude\.ai", "devin": r"app\.devin\.ai", "grok": r"(?:cursor|grok)\.com"}
    url = link if isinstance(link, str) and re.fullmatch(rf"https://{hosts[maker]}/[\x21-\x7e]{{0,2048}}", link) else PAGES[maker]
    try:
        session_id = identity(session_id)
    except (TypeError, ValueError):
        raise InvalidReply(f"{maker} returned no usable session identity.") from None
    return dict(state="started", id=session_id, url=url)


def status_is_working(maker, now, working, ended):
    found = now.get("status")
    if not isinstance(found, str) or found not in working + ended:
        shown = repr(found)
        for key in sorted((os.environ.get(name, "") for name in (CLAUDE_KEY, DEVIN_KEY, GROK_KEY)), key=len, reverse=True):
            if key:
                shown = shown.replace(key, "[hidden]")
        raise InvalidReply(f"{maker} returned the session status {shown[:80]}, which Spool does not "
                           f"recognize. Open {PAGES[maker]} to check the session.")
    return found in working


def claude_start(args, job):
    """`claude --cloud` starts nothing without somebody at the keyboard. A
    routine is its maker's way for a program. It keeps the repository, the model
    and the owner's word that it may do what comes in."""
    made = api(CLAUDE, CLAUDE_KEY, "POST", f"/v1/claude_code/routines/{args.routine}/fire", dict(text=job["task"]),
               {"anthropic-version": "2026-10-21", "anthropic-beta": "experimental-cc-routine-2026-04-01"})
    return started("claude", made.get("claude_code_session_id"), made.get("claude_code_session_url"))


def devin(args, method, path="", body=None):
    try:
        organization = identity(args.organization)
    except (TypeError, ValueError):
        raise Refused("Missing or invalid devin setting: --organization. See docs/hosted.md.") from None
    return api(DEVIN, DEVIN_KEY, method, f"/v3/organizations/{organization}/sessions{path}", body)


def devin_start(args, job):
    made = devin(args, "POST", body=dict(
        prompt=job["task"], title=job["title"], repos=[repository(job["remote"])], tags=["spool"],
        max_acu_limit=args.most_acus))
    return started("devin", made.get("session_id"), made.get("url"))


def devin_look(args, job):
    now = devin(args, "GET", "/" + identity(job["id"]))
    detail = now.get("status_detail")
    detail = detail if isinstance(detail, str) else ""
    over = not status_is_working("devin", now, ("new", "claimed", "running", "resuming"), ("exit", "error", "suspended")) or detail == "finished"
    return dict(state="ended" if over else "waiting" if detail.startswith("waiting") else "working",
                pull_request=pull_request(now.get("pull_requests"), "pr_url", job["remote"]))


def devin_stop(args, job):
    devin(args, "DELETE", f"/{identity(job['id'])}?archive=true")


def grok(method, path, body=None):
    return api(GROK, GROK_KEY, method, "/v1/agents" + path, body)


def grok_start(args, job):
    commit = job["commit"]
    if not isinstance(commit, str) or not re.fullmatch(r"(?:[0-9a-fA-F]{40}|[0-9a-fA-F]{64})", commit):
        raise Refused("The job's commit is not a full hash. Run `git rev-parse <ref>` in the job's repository "
                      "and use the full commit hash in the commit field.")
    commit = commit.lower()
    remote = "https://github.com/" + repository(job["remote"]).casefold()
    # The same job always has the same identity, so it cannot begin twice.
    own = "bc-" + str(uuid.uuid5(uuid.NAMESPACE_URL, f"{remote}/{commit}/{job['job']}"))
    body = dict(agentId=own, name=job["title"], prompt=dict(text=job["task"]), autoCreatePR=True,
                repos=[dict(url=remote, startingRef=commit)])
    if args.model:
        body["model"] = dict(id=args.model)
    try:
        made = grok("POST", "", body).get("agent")
        if not isinstance(made, dict):
            made = {}
        return started("grok", made.get("id"), made.get("url"))
    except (OSError, InvalidReply) as failed:
        # It can have begun anyway. Its identity is known, so ask for it.
        try:
            found = grok("GET", "/" + own)
        except (OSError, InvalidReply, Refused):
            raise failed from None
        return started("grok", own, found.get("url"))


def grok_run(job):
    agent = "/" + identity(job["id"])
    try:
        return f"{agent}/runs/" + identity(grok("GET", agent)["latestRunId"])
    except (KeyError, TypeError, ValueError):
        raise InvalidReply(f"{GROK} did not return a usable latest run identity. "
                           f"Open {PAGES['grok']} to check or stop the session.") from None


def grok_look(args, job):
    now = grok("GET", grok_run(job))
    works = status_is_working("grok", now, ("CREATING", "RUNNING", "WAITING_FOR_BACKGROUND_WORK"), ("FINISHED", "FAILED", "ERROR", "CANCELLED", "EXPIRED"))
    git = now.get("git")
    return dict(state="working" if works else "ended",
                pull_request=pull_request(git.get("branches") if isinstance(git, dict) else None, "prUrl", job["remote"]))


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
        "claude": lambda: [(token(CLAUDE_KEY), CLAUDE_KEY),
                           (re.fullmatch(r"trig_[\w-]{1,120}", args.routine or "", re.ASCII), "--routine (trig_...)")],
        "codex": lambda: [(re.fullmatch(r"asenvcfg_[\w-]{1,112}", args.environment or "", re.ASCII), "--environment (asenvcfg_...)"),
                          ((args.seconds or 0) > 0, "--seconds (> 0)")],
        "devin": lambda: [(token(DEVIN_KEY), DEVIN_KEY),
                          (re.fullmatch(r"[\w-]{1,128}", args.organization or "", re.ASCII), "--organization"),
                          ((args.most_acus or 0) > 0, "--most-acus (> 0)")],
        "grok": lambda: [(token(GROK_KEY), GROK_KEY)],
    }
    return [name for ok, name in checks[args.maker]() if not ok]


def lacks(args, missing=None):
    """What is missing for a start. A missing sign-in shows only there, because
    to ask for it can take longer than a probe may."""
    if args.maker == "codex":
        found = shutil.which(args.maker)
        if not found:
            return "cli_missing"
        args.cli = os.path.abspath(found)
    settings = missing_settings(args)
    if missing is not None:
        missing.extend(settings)
    return "settings_missing" if settings else None


def answer(args):
    if args.probe:
        missing = lacks(args)
        if missing:
            return dict(state="unavailable", evidence=missing)
        return dict(state="available", evidence="worker_ready", billing_class=BILLING[args.maker],
                    target=dict(kind="hosted_session", provider=args.maker))
    fallback = "unknown" if args.action == "look" else "by_hand"
    try:
        job = json.load(sys.stdin)
        if not isinstance(job, dict):
            raise ValueError("expected a JSON object")
    except ValueError as failed:
        return dict(state="refused" if args.action == "start" else fallback,
                    why=f"The job is not valid JSON: {failed}.")
    act = ACTIONS[args.maker].get(args.action)
    if not act:
        return dict(state=fallback,
                    why=f"Spool cannot {args.action} a {args.maker} session. "
                        f"Open {PAGES[args.maker]} to {'check' if args.action == 'look' else 'stop'} it.")
    if args.action == "start":
        try:
            settings = []
            missing = lacks(args, settings)
            if missing:
                raise Refused(
                    f"`{args.maker}` was not found on PATH. Install it and see docs/hosted.md." if missing == "cli_missing" else
                    f"Missing or invalid {args.maker} setting: {', '.join(settings)}. "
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
        except FileExistsError:
            return dict(state="unclear", why="A Codex job log already exists, so no new session was started, but no "
                                             "usable session identity is recorded. An earlier start may still be "
                                             f"running. Look for one at {PAGES[args.maker]} before trying again.")
        except CodexStartTimeout:
            return dict(state="unclear", why=f"{args.maker} did not say within {args.seconds} seconds that it "
                                             f"started a session. The session may still start. Look for one at "
                                             f"{PAGES[args.maker]} before trying again.")
        except Exception as failed:
            if isinstance(failed, InvalidReply):
                detail = f"{failed} "
            elif isinstance(failed, OSError) and str(failed).isdigit():
                detail = f"The service answered with status {failed}. "
            elif isinstance(failed, OSError) and str(failed):
                detail = f"{str(failed).rstrip('.')}. "
            else:
                detail = ""
            return dict(state="unclear", why=f"{detail}{args.maker} did not say whether it started a session. "
                                             f"Look for one at {PAGES[args.maker]}.")
    try:
        if args.maker != "codex":  # Its session is found by the job's log.
            try:
                identity(job.get("id", ""))
            except (TypeError, ValueError):
                raise Refused("The job has no usable session id. Use the id that start returned.") from None
        if args.action == "look":
            for key in ("folder", "job") if args.maker == "codex" else ("remote",):
                if not isinstance(job.get(key), str):
                    raise Refused(f"The job needs a text field {key}.")
        said = act(args, job)
        return said if args.action == "look" else dict(state="stopped")
    except (Refused, InvalidReply) as no:
        why = str(no)
        if isinstance(no, InvalidReply) and PAGES[args.maker] not in why:
            next_step = "check" if args.action == "look" else "stop"
            why = f"{why} Open {PAGES[args.maker]} to {next_step} the session."
        return dict(state=fallback, why=why)
    except Exception as failed:
        if args.action == "stop":
            return dict(state=fallback, why=f"Spool could not confirm that the {args.maker} session stopped. "
                                           f"Open {PAGES[args.maker]} to stop it.")
        if isinstance(failed, OSError):
            what = str(failed).rstrip(".")
            what = f"The service answered with status {what}" if what.isdigit() else what
            return dict(state=fallback, why=f"Spool could not look at the {args.maker} session. {what}. "
                                           f"Look again, or open {PAGES[args.maker]} to check it.")
        return dict(state=fallback)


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
