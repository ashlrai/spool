#!/usr/bin/env python3
"""Turn mentions of Spool in one chosen Slack channel into draft missions.

The owner names the channel, the people who may ask and a folder of mission
templates. Messages arrive as JSON on standard input, or this adapter reads
the channel itself with --fetch through Slack's read-only history and replies
methods. A message that starts with a mention of Spool's member, then the
name of a template, then a short request becomes one draft in the drafts
folder: the template whose goal gained the quoted request. The channel, thread
and message time it came from are in a file of the same name in the folder
"from" beside it.

Messages from bots, edits, other people and other channels give nothing, an
unknown template is reported, and reading a message again gives the same
draft, never a second one. This adapter sends no Slack message and adds
nothing to the queue: `spool requests slack` asks the owner about each draft.
"""
import argparse
import http.client
import json
import os
from pathlib import Path
import re
import ssl
import sys
from urllib.parse import urlencode


if not globals().get("READY"):
    import runpy
    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

ORIGIN = "slack.com"
LIMIT = 512 * 1024
STAMP = r"[0-9]{10,12}\.[0-9]{6}"
NAME = r"[A-Za-z0-9][A-Za-z0-9_-]{0,63}"
MEMBER = r"[UW][A-Z0-9]{7,23}"
TARGET = r"[CG][A-Z0-9]{7,23}"
TEAM = r"T[A-Z0-9]{7,23}"
REQUEST_LIMIT = 1024
MESSAGE_LIMIT = 4096
SEEN_LIMIT = 8192
THREAD_LIMIT = 64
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


def decode(raw, object_only=True):
    try:
        return decode_object(raw, LIMIT, lambda: check(False), empty=True,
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
        data = decode(response.read(LIMIT + 1))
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


def pages(token, method, params, most=None):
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
        data = api(token, method, call)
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


def fetch(token, workspace, channel, state):
    """The channel's new messages, the new replies of every thread it knows, and
    from where to go on."""
    user = connect(token, workspace, channel)
    cursor = state["cursor"]
    call = {"channel": channel, "limit": 100}
    if cursor is not None:
        call.update(oldest=cursor, inclusive="false")
    # Slack gives the newest first. The first look begins there, and one after a
    # long pause ends somewhere, or a busy channel could never be read at all.
    rows = pages(token, "conversations.history", call, 4000 if cursor else 100)
    threads = set(state["threads"])
    for row in rows:
        ts = row.get("ts")
        check(isinstance(ts, str) and re.fullmatch(STAMP, ts))
        root = row.get("thread_ts")
        check(root is None or isinstance(root, str) and re.fullmatch(STAMP, root))
        if root in (None, ts) and isinstance(row.get("reply_count"), int) and row["reply_count"] > 0:
            threads.add(ts)
    found = list(rows)
    # A mention in a reply does not move its thread on the channel's timeline,
    # so every remembered thread is asked again for what came after the cursor.
    for root in sorted(threads, key=stamp, reverse=True)[:THREAD_LIMIT * 2]:
        call = {"channel": channel, "ts": root, "limit": 100}
        if cursor is not None:
            call.update(oldest=cursor, inclusive="false")
        for reply in pages(token, "conversations.replies", call):
            ts = reply.get("ts")
            check(isinstance(ts, str) and re.fullmatch(STAMP, ts))
            if ts != root:
                found.append(reply)
    for row in found:
        row["channel"] = channel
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
    match = re.match(rf"<@{bot}(?:\|[A-Za-z0-9._-]{{1,80}})?>[,:]?\s+({NAME})(?:\s+([\s\S]+))?$", text)
    if match is None:
        return None
    name, request = match.groups()
    if request is None:
        return name, None
    request = unescape(request.replace("\r\n", "\n").replace("\r", "\n")).strip()
    if not request or len(request) > REQUEST_LIMIT \
            or not all(sign.isprintable() or sign in "\n\t" for sign in request):
        return name, None
    return name, request


def draft_name(channel, ts):
    return channel + "-" + ts.replace(".", "-") + ".json"


def draft(template, request):
    """The template's mission with the quoted request added to its goal alone."""
    mission = dict(template)
    mission["goal"] = mission["goal"].rstrip() + '\n\n"' + request + '"'
    check(len(mission["goal"]) <= 65536, "request_too_long")
    return mission


def origin(name, channel, row, request):
    """Where a draft came from. The queue refuses a mission that holds this itself."""
    return {"version": 1, "kind": "slack_request", "template": name,
            "channel": channel, "thread": row.get("thread_ts") or row["ts"], "ts": row["ts"],
            "sender": row["user"], "request": request}


def write_new(path, item):
    raw = json.dumps(item, ensure_ascii=False, sort_keys=True, indent=2).encode() + b"\n"
    try:
        write_once(path, raw)
    except FileExistsError:
        # The same message gives the same draft; an existing file is that draft.
        return False
    sync_directory(path.parent)
    return True


def write_draft(folder, file, mission, source):
    sources = folder / "from"
    check(not sources.is_symlink(), "invalid_drafts")
    sources.mkdir(exist_ok=True)
    # The draft comes last, so none is ever there without its origin.
    write_new(sources / file, source)
    return write_new(folder / file, mission)


def process(rows, cfg, state, folder):
    report = {"drafts": [], "known": 0, "ignored": 0, "unknown_templates": []}
    ordered = sorted((row for row in rows if isinstance(row, dict)),
                     key=lambda row: row["ts"] if isinstance(row.get("ts"), str) else "")
    report["ignored"] = len(rows) - len(ordered)
    for row in ordered:
        channel = row.get("channel", cfg.channel)
        ts = row.get("ts")
        user = row.get("user")
        thread = row.get("thread_ts")
        if channel != cfg.channel or not (isinstance(ts, str) and re.fullmatch(STAMP, ts)) \
                or row.get("type") not in (None, "message") or row.get("subtype") is not None \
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
        if not isinstance(text, str) or not text.strip() or len(text) > MESSAGE_LIMIT:
            report["ignored"] += 1
            continue
        asked = mention(text.strip(), cfg.bot)
        if asked is None:
            report["ignored"] += 1
            continue
        name, request = asked
        if request is None:
            report["ignored"] += 1
            continue
        # Whatever the mention asked for, do not read it again.
        if name not in cfg.templates:
            state["seen"][key] = True
            report["unknown_templates"].append({"template": name, "ts": ts, "sender": user})
            continue
        file = draft_name(channel, ts)
        if write_draft(folder, file, draft(cfg.templates[name], request), origin(name, channel, row, request)):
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
    if not path.exists():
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
    raw = (json.dumps(state, sort_keys=True, separators=(",", ":")) + "\n").encode()
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_BINARY", 0), 0o600)
    with os.fdopen(fd, "wb") as stream:
        stream.write(raw)
        stream.flush()
        os.fsync(stream.fileno())
    sync_directory(path.parent)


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
    args = p.parse_args(argv)
    try:
        cfg = configure(args)
        state = load_state(cfg.state)
        if args.fetch:
            token = os.getenv("SPOOL_SLACK_TOKEN")
            user, rows, threads, state["cursor"] = fetch(token, cfg.workspace, cfg.channel, state)
            if cfg.bot is None:
                cfg.bot = user
            else:
                check(cfg.bot == user, "different_sender")
            state["threads"] = sorted(threads, key=stamp, reverse=True)[:THREAD_LIMIT]
        else:
            rows = stdin_rows()
        report = process(rows, cfg, state, cfg.drafts)
        save_state(cfg.state, state)
        print(json.dumps({"version": 1, "state": "recorded",
                          "cursor": state["cursor"], **report}))
        return 0
    except Hold as err:
        print(json.dumps({"state": str(err), **err.details}))
        return 2
    except Exception:
        print(json.dumps({"state": "unavailable"}))
        return 2


if __name__ == "__main__":
    sys.exit(main())
