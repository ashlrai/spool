#!/usr/bin/env python3
"""Turn mentions of Spool in one chosen Slack channel into draft missions.

The owner names the channel, the people who may ask and a folder of mission
templates. Messages arrive as JSON on standard input, or this adapter reads
the channel itself with --fetch through Slack's read-only history and replies
methods. A message that starts with a mention of Spool's member, then the
name of a template, then a short request becomes one draft in the drafts
folder: the template whose goal gained the quoted request. The channel, thread
and message time it came from are in a file of the same name in the folder
"from" beside it. With --waiting, standard input names the drafts without an
answer, and each that nobody changed is made anew from its template.

Messages from bots, edits, other people and other channels give nothing, an
unknown template and a request without words are reported, and reading a message again gives the same
draft, never a second one. This adapter sends no Slack message and adds
nothing to the queue: `spool requests slack` asks the owner about each draft.
"""
import argparse
import contextlib
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import ssl
import sys
import time
from urllib.parse import urlencode


if not globals().get("READY"):
    import runpy
    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

ORIGIN = "slack.com"
LIMIT = 512 * 1024
# A page of a hundred long posts, each with all that Slack knows about it.
ANSWER_LIMIT = 16 * 1024 * 1024
STAMP = r"[0-9]{10,12}\.[0-9]{6}"
NAME = r"[A-Za-z0-9][A-Za-z0-9_-]{0,63}"
MEMBER = r"[UW][A-Z0-9]{7,23}"
TARGET = r"[CG][A-Z0-9]{7,23}"
TEAM = r"T[A-Z0-9]{7,23}"
# Slack takes no longer message than 40,000 characters, and a goal holds 65,536.
REQUEST_LIMIT = 40_000
FILE = "(A file came with this. It is only in Slack.)"
SEEN_LIMIT = 8192
THREAD_LIMIT = 64
# Slack can ask for a pause in the middle of a look. All of them together take no longer.
PATIENCE = 240
# Read-only. No method that writes to Slack exists in this adapter.
METHODS = ("auth.test", "conversations.info", "conversations.history", "conversations.replies")


def trust():
    """Verify every certificate, without SSLKEYLOGFILE."""
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.load_default_certs()
    # Python from python.org comes to a Mac with no root certificates. Use the
    # set that macOS itself maintains, so a fresh computer can connect.
    if (
        sys.platform == "darwin"
        and not context.cert_store_stats()["x509_ca"]
        and not ssl.get_default_verify_paths().capath
    ):
        context.load_verify_locations("/etc/ssl/cert.pem")
    return context


class Hold(Exception):
    """An operator-facing state from a closed vocabulary."""

    def __init__(self, state, **details):
        super().__init__(state)
        self.details = details


def check(ok, why="invalid_input"):
    if not ok:
        raise Hold(why)


def decode(raw, object_only=True, limit=LIMIT):
    try:
        return decode_object(raw, limit, lambda: check(False), empty=True,
                             parse_constant=False, object_only=object_only)
    except (UnicodeDecodeError, ValueError):
        raise Hold("invalid_input")


_CONNECTION = None


def _connection():
    global _CONNECTION
    if _CONNECTION is None:
        _CONNECTION = http.client.HTTPSConnection(ORIGIN, 443, timeout=15, context=trust())
    return _CONNECTION


def _drop(connection):
    global _CONNECTION
    if _CONNECTION is connection:
        _CONNECTION = None
    connection.close()


def _retry_details(response):
    retry = response.getheader("Retry-After")
    if isinstance(retry, str) and re.fullmatch(r"[0-9]{1,10}", retry):
        return {"retry_after_seconds": int(retry)}
    return {}


def api(token, method, params):
    """The origin and method set are fixed and read-only. Nothing is ever posted."""
    check(method in METHODS, "unsupported_method")
    check(isinstance(token, str) and token and token.isascii() and token.isprintable()
          and not any(c.isspace() for c in token) and len(token) < 2048, "missing_oauth")
    conn = _connection()
    try:
        headers = {"Authorization": "Bearer " + token, "Accept": "application/json"}
        path = "/api/" + method
        if method == "auth.test":
            headers["Content-Type"] = "application/json; charset=utf-8"
            conn.request("POST", path, json.dumps(params).encode("utf8"), headers)
        else:
            conn.request("GET", path + "?" + urlencode(params), headers=headers)
        response = conn.getresponse()
        if response.status == 429:
            raise Hold("rate_limited", **_retry_details(response))
        check(response.status == 200, "service_unavailable")
        data = decode(response.read(ANSWER_LIMIT + 1), limit=ANSWER_LIMIT)
        if data.get("ok") is not True:
            code = data.get("error")
            # Each of these needs a new token, so name the credential as the cause.
            if code in ("token_expired", "account_inactive", "not_authed"):
                code = "invalid_auth"
            elif code == "ratelimited":
                # The same state as an HTTP 429.
                raise Hold("rate_limited", **_retry_details(response))
            elif code in ("internal_error", "fatal_error", "request_timeout"):
                # The same state as an HTTP 5xx: Slack failed, it did not refuse.
                code = "service_unavailable"
            raise Hold(code if code in ("not_in_channel", "channel_not_found", "missing_scope",
                                        "invalid_auth", "token_revoked", "rate_limited",
                                        "service_unavailable") else "service_declined")
        if getattr(response, "will_close", False) is True:
            _drop(conn)
        return data
    except (http.client.HTTPException, OSError):
        _drop(conn)
        raise Hold("service_unavailable")
    except Exception:
        _drop(conn)
        raise


def connect(token, workspace, channel):
    """The token's own member is Spool's mention, in the owner's workspace and channel."""
    auth = api(token, "auth.test", {})
    check(auth.get("team_id") == workspace, "different_workspace")
    user = auth.get("user_id")
    check(isinstance(user, str) and re.fullmatch(MEMBER, user), "unknown_sender")
    info = api(token, "conversations.info", {"channel": channel}).get("channel")
    check(isinstance(info, dict) and info.get("id") == channel
          and info.get("is_member") is True
          and info.get("is_archived") is False and info.get("is_ext_shared") is False
          and all(info.get(key) in (None, False)
                  for key in ("is_shared", "is_org_shared", "is_pending_ext_shared",
                              "is_im", "is_mpim"))
          and all(info.get(key) in (None, [])
                  for key in ("pending_shared", "pending_connected_team_ids",
                              "connected_team_ids", "connected_limited_team_ids",
                              "shared_team_ids")), "channel_not_approved")
    return user


def stamp(value):
    # These are opaque Slack IDs with exact microseconds. Floats can collapse
    # two distinct reply boundaries, especially for longer timestamps.
    seconds, micros = value.split(".")
    return int(seconds), int(micros)


def timed(rows):
    check(all(isinstance(row.get("ts"), str) and re.fullmatch(STAMP, row["ts"]) for row in rows))
    return rows


def patient(end, token, method, params):
    """Ask again after the pause that Slack names, instead of throwing the whole look away."""
    while True:
        try:
            return api(token, method, params)
        except Hold as err:
            pause = err.details.get("retry_after_seconds")
            if str(err) != "rate_limited" or pause is None or time.monotonic() + pause > end:
                raise
            time.sleep(max(pause, 1))


def pages(ask, method, params, most=None):
    """Every page of one read method, following each next_cursor at most once.

    With `most` it is enough once that many are there. Without it, more than
    4096 are refused.
    """
    rows, seen, cursor = [], set(), ""
    while cursor not in seen:
        seen.add(cursor)
        call = dict(params)
        if cursor:
            call["cursor"] = cursor
        data = ask(method, call)
        found = data.get("messages")
        check(isinstance(found, list) and len(found) <= 100
              and all(isinstance(row, dict) for row in found))
        rows.extend(found)
        meta = data.get("response_metadata")
        check(meta is None or isinstance(meta, dict))
        nxt = (meta or {}).get("next_cursor")
        check((nxt in (None, "") or isinstance(nxt, str))
              and data.get("has_more") in (None, True, False))
        if data.get("has_more") is not True or most and len(rows) >= most:
            break
        check(nxt and nxt not in seen and len(rows) <= 4096, "too_many_messages")
        cursor = nxt
    check(len(rows) <= 4096, "too_many_messages")
    return rows


def fetch(token, workspace, channel, state, held=None):
    """The channel's new messages, the new replies of every thread it knows, and
    from where to go on. If Slack stops answering among the threads, `held` gets the
    reason, and the next look begins where this one did."""
    user = connect(token, workspace, channel)
    end = time.monotonic() + PATIENCE

    def ask(method, params):
        return patient(end, token, method, params)

    cursor = state["cursor"]
    call = {"channel": channel, "limit": 100}
    new = lambda ts: cursor is None or stamp(ts) > stamp(cursor)
    # Slack gives the newest first. The first look begins there. Later ones read these again,
    # because only they say in which thread somebody wrote.
    newest = timed(pages(ask, "conversations.history", call, 100))
    rows = [row for row in newest if new(row["ts"])]
    if cursor is not None and rows and len(rows) == len(newest):
        # One after a long pause ends somewhere, or a busy channel could never be read at all.
        call.update(oldest=cursor, inclusive="false")
        rows = timed(pages(ask, "conversations.history", call, 4000))
    threads, quiet = set(state["threads"]), set()
    for row in newest + rows:
        ts, root, latest = row["ts"], row.get("thread_ts"), row.get("latest_reply")
        check(root is None or isinstance(root, str) and re.fullmatch(STAMP, root))
        if root not in (None, ts):
            continue
        if isinstance(row.get("reply_count"), int) and row["reply_count"] > 0:
            threads.add(ts)
            if not (isinstance(latest, str) and re.fullmatch(STAMP, latest)) or new(latest):
                continue
        quiet.add(ts)
    found = list(rows)
    # A mention in a reply does not move its thread on the channel's timeline, so every
    # thread is asked for what came after the cursor, unless it says that nothing did.
    for root in sorted(threads - quiet, key=stamp, reverse=True)[:THREAD_LIMIT * 2]:
        call = {"channel": channel, "ts": root, "limit": 100}
        if cursor is not None:
            call.update(oldest=cursor, inclusive="false")
        try:
            replies = timed(pages(ask, "conversations.replies", call))
        except Hold as err:
            if held is None or str(err) not in ("rate_limited", "service_unavailable"):
                raise
            held.append(err)
            break
        found.extend(reply for reply in replies if reply["ts"] != root)
    for row in found:
        row["channel"] = channel
    if held:
        return user, found, threads, cursor
    # Not from the newest reply: whoever wrote in the channel while the threads were
    # read is older than that one. A reply that is read twice gives one draft.
    latest = max([row["ts"] for row in rows] + [cursor or "0.0"], key=stamp)
    return user, found, threads, latest if latest != "0.0" else None


ESCAPED = {"&lt;": "<", "&gt;": ">", "&amp;": "&"}


def unescape(text):
    # Slack returns &, < and > as entities. One pass, so a doubled entity stays.
    return re.sub(r"&lt;|&gt;|&amp;", lambda match: ESCAPED[match.group()], text)


def mention(text, bot):
    """The template name and request of a leading mention of Spool, or None."""
    match = re.match(rf"<@{bot}(?:\|[A-Za-z0-9._-]{{1,80}})?>[,:]?\s+({NAME})[,:]?(?:\s+([\s\S]+))?$", text)
    if match is None:
        return None
    name, request = match.groups()
    request = (request or "").replace("\r\n", "\n").replace("\r", "\n")
    return name, legible(unescape(request)).strip()


def draft_name(channel, ts):
    # The job gets this name, and the queue takes no capital letters.
    return channel.lower() + "-" + ts.replace(".", "-") + ".json"


def draft(template, request):
    """The template's mission with the quoted request added to its goal alone."""
    mission = dict(template)
    mission["goal"] = mission["goal"].rstrip() + '\n\n"' + request + '"'
    return mission


def written(item):
    return json.dumps(item, ensure_ascii=False, sort_keys=True, indent=2).encode() + b"\n"


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def renew(cfg, waiting):
    """Make these drafts from their templates as those are now. Returns how many changed."""
    changed = 0
    for name in waiting:
        file, source = cfg.drafts / name, cfg.drafts / "from" / name
        try:
            row, old = json.loads(source.read_bytes()), file.read_bytes()
            template = cfg.templates.get(row["template"]) if row["channel"] == cfg.channel else None
        except (OSError, ValueError, KeyError, TypeError):
            continue
        # A draft that somebody changed stays, and so does one of an older Spool.
        if template is None or row.get("draft_sha256") != digest(old):
            continue
        new = draft(template, row["request"])
        if written(new) == old or len(new["goal"]) > 65536:
            continue
        for path, item in ((file, new), (source, dict(row, draft_sha256=digest(written(new))))):
            at = path.stat()
            replace(path, written(item))
            os.utime(path, ns=(at.st_atime_ns, at.st_mtime_ns))  # It is as old as it was.
        changed += 1
    return changed


def origin(name, channel, row, request, mission):
    """Where a draft came from. The queue refuses a mission that holds this itself."""
    return {"version": 1, "kind": "slack_request", "template": name,
            "draft_sha256": digest(written(mission)),
            "channel": channel, "thread": row.get("thread_ts") or row["ts"], "ts": row["ts"],
            "sender": row["user"], "request": request}


def replace(path, raw):
    """All of it or nothing, also when the disk is full or the computer stops."""
    part = path.with_name(f".{path.name}.part")
    part.unlink(missing_ok=True)
    try:
        write_once(part, raw)
        os.replace(part, path)
    finally:
        with contextlib.suppress(OSError):
            part.unlink()
    sync_directory(path.parent)


def write_new(path, item):
    check(not path.is_symlink(), "invalid_drafts")
    # The same message gives the same draft; an existing file is that draft. An empty one is
    # what an older version left on a full disk.
    if path.exists() and path.stat().st_size:
        return False
    replace(path, written(item))
    return True


def write_draft(folder, file, mission, source):
    sources = folder / "from"
    check(not sources.is_symlink(), "invalid_drafts")
    sources.mkdir(exist_ok=True)
    # The draft comes last, so none is ever there without its origin.
    write_new(sources / file, source)
    return write_new(folder / file, mission)


def process(rows, cfg, state, folder):
    report = {"drafts": [], "known": 0, "ignored": 0, "unknown_templates": [], "refused": []}
    ordered = sorted((row for row in rows if isinstance(row, dict)),
                     key=lambda row: row["ts"] if isinstance(row.get("ts"), str) else "")
    report["ignored"] = len(rows) - len(ordered)
    for row in ordered:
        channel = row.get("channel", cfg.channel)
        ts = row.get("ts")
        user = row.get("user")
        thread = row.get("thread_ts")
        if channel != cfg.channel or not (isinstance(ts, str) and re.fullmatch(STAMP, ts)) \
                or row.get("type") not in (None, "message") \
                or row.get("subtype") not in (None, "thread_broadcast", "file_share") \
                or row.get("edited") is not None or row.get("bot_id") is not None \
                or not (isinstance(user, str) and user in cfg.people) \
                or cfg.workspace is not None and row.get("team", cfg.workspace) != cfg.workspace \
                or thread is not None and not (isinstance(thread, str)
                                               and re.fullmatch(STAMP, thread)):
            report["ignored"] += 1
            continue
        key = channel + ":" + ts
        if key in state["seen"]:
            report["known"] += 1
            continue
        text = row.get("text")
        asked = mention(text.strip(), cfg.bot) if isinstance(text, str) else None
        if asked is None:
            report["ignored"] += 1
            continue
        name, request = asked
        # A phone begins a sentence with a capital letter.
        same = [each for each in cfg.templates if each.casefold() == name.casefold()]
        name = name if name in cfg.templates or len(same) != 1 else same[0]
        # Whatever the mention asked for, do not read it again.
        if name not in cfg.templates:
            state["seen"][key] = True
            report["unknown_templates"].append({"template": name, "ts": ts, "sender": user})
            continue
        if row.get("files"):
            request = f"{request}\n\n{FILE}".strip()
        mission = draft(cfg.templates[name], request)
        why = "no_request" if not request else "too_long" \
            if len(request) > REQUEST_LIMIT or len(mission["goal"]) > 65536 else None
        if why:
            state["seen"][key] = True
            report["refused"].append({"why": why, "ts": ts, "sender": user})
            continue
        file = draft_name(channel, ts)
        if write_draft(folder, file, mission, origin(name, channel, row, request, mission)):
            report["drafts"].append(file)
        else:
            report["known"] += 1
        state["seen"][key] = file
    while len(state["seen"]) > SEEN_LIMIT:
        state["seen"].pop(next(iter(state["seen"])))
    return report


def root_from(template, here, drafts):
    """The template's project as its drafts name it, because a root begins at its own file."""
    root = template.get("root", ".")
    if not isinstance(root, str) or Path(root).is_absolute():
        return root
    project = (here / root).resolve()
    try:
        return Path(os.path.relpath(project, drafts.resolve())).as_posix()
    except ValueError:  # Another drive on Windows.
        return project.as_posix()


def load_templates(folder, drafts):
    check(folder.is_dir() and not folder.is_symlink(), "invalid_templates")
    found = {}
    for path in sorted(folder.glob("*.json")):
        check(re.fullmatch(NAME, path.stem) and path.is_file() and not path.is_symlink()
              and len(found) < 256, "invalid_template")
        item = decode(path.read_bytes())
        check(item.get("version") == 1 and isinstance(item.get("goal"), str) and item["goal"].strip(),
              "invalid_template")
        found[path.stem] = dict(item, root=root_from(item, folder, drafts))
    check(found, "invalid_templates")
    return found


def load_state(path):
    check(not path.is_symlink() and path.parent.is_dir(), "invalid_state")
    # An older version left an empty one when it was stopped while it wrote.
    if not path.exists() or not path.stat().st_size:
        return {"version": 1, "seen": {}, "cursor": None, "threads": []}
    item = decode(path.read_bytes())
    seen, threads, cursor = item.get("seen"), item.get("threads"), item.get("cursor")
    check(item.get("version") == 1 and isinstance(seen, dict) and len(seen) <= SEEN_LIMIT
          and all(isinstance(k, str) and re.fullmatch(TARGET + ":" + STAMP, k)
                  and (v is True or isinstance(v, str)) for k, v in seen.items())
          and (cursor is None or isinstance(cursor, str) and re.fullmatch(STAMP, cursor))
          and isinstance(threads, list) and len(threads) <= THREAD_LIMIT
          and all(isinstance(t, str) and re.fullmatch(STAMP, t) for t in threads),
          "invalid_state")
    return {"version": 1, "seen": dict(seen), "cursor": cursor, "threads": list(threads)}


def save_state(path, state):
    replace(path, (json.dumps(state, sort_keys=True, separators=(",", ":")) + "\n").encode())


def stdin_rows():
    raw = sys.stdin.buffer.read(LIMIT + 1)
    data = decode(raw, object_only=False)
    rows = data.get("messages") if isinstance(data, dict) else data
    check(isinstance(rows, list) and len(rows) <= 16384
          and all(isinstance(row, dict) for row in rows))
    return rows


def configure(args):
    check(re.fullmatch(TARGET, args.channel), "invalid_channel")
    people = {part for value in args.person for part in value.split(",") if part}
    check(0 < len(people) <= 64 and all(re.fullmatch(MEMBER, person) for person in people),
          "invalid_person")
    check(args.bot is None or re.fullmatch(MEMBER, args.bot), "invalid_bot")
    check(args.workspace is None or re.fullmatch(TEAM, args.workspace), "invalid_workspace")
    if args.fetch:
        check(args.workspace is not None, "missing_workspace")
    else:
        check(args.bot is not None, "missing_bot")
    drafts = args.drafts.resolve()
    check(not drafts.is_symlink() and not args.drafts.is_symlink(), "invalid_drafts")
    if not drafts.exists():
        drafts.mkdir()
    check(drafts.is_dir(), "invalid_drafts")
    state = args.state if args.state is not None else drafts / ".slack-requests.json"
    return argparse.Namespace(channel=args.channel, people=people, bot=args.bot,
                              workspace=args.workspace, drafts=drafts, state=state.resolve(),
                              templates=load_templates(args.templates.resolve(), drafts))


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--channel", required=True)
    p.add_argument("--person", action="append", required=True)
    p.add_argument("--templates", required=True, type=Path)
    p.add_argument("--drafts", required=True, type=Path)
    p.add_argument("--bot")
    p.add_argument("--workspace")
    p.add_argument("--state", type=Path)
    p.add_argument("--fetch", action="store_true")
    p.add_argument("--waiting", action="store_true")
    args = p.parse_args(argv)
    try:
        cfg = configure(args)
        state, held = load_state(cfg.state), []
        changed = renew(cfg, json.load(sys.stdin)) if args.fetch and args.waiting else 0
        if args.fetch:
            token = os.getenv("SPOOL_SLACK_TOKEN")
            user, rows, threads, state["cursor"] = fetch(
                token, cfg.workspace, cfg.channel, state, held)
            if cfg.bot is None:
                cfg.bot = user
            else:
                check(cfg.bot == user, "different_sender")
            state["threads"] = sorted(threads, key=stamp, reverse=True)[:THREAD_LIMIT]
        else:
            rows = stdin_rows()
        report = process(rows, cfg, state, cfg.drafts)
        save_state(cfg.state, state)
        if held:
            # What was read is kept. The next look asks for the rest.
            raise held[0]
        print(json.dumps({"version": 1, "state": "recorded",
                          "cursor": state["cursor"], "changed": changed, **report}))
        return 0
    except Hold as err:
        print(json.dumps({"state": str(err), **err.details}))
        return 2
    except Exception:
        print(json.dumps({"state": "unavailable"}))
        return 2


if __name__ == "__main__":
    sys.exit(main())
