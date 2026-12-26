"""Pure Codex positive-execution evidence classifier. Not wired to dispatch.
A future caller must independently bind a fresh, exact Codex CLI subprocess.
This function performs no provider, storage, network or process access.
It describes observed model output, not an exact execution start or consent.
"""
import json
import re

MAX_STREAM = 2 * 1024 * 1024
MAX_LINE = 128 * 1024
MAX_EVENTS = 4096
MAX_TOKENS = 1_000_000_000
PROOF = "codex_completed_turn_positive_usage"
KNOWN_ITEMS = frozenset((
    "agent_message", "reasoning", "command_execution", "file_change",
    "mcp_tool_call", "web_search", "todo_list", "plan_update",
))


def _unique(pairs):
    row = dict(pairs)
    if len(row) != len(pairs):
        raise ValueError("duplicate key")
    return row


def _finite(_):
    raise ValueError("nonfinite")


def _identifier(x):
    return isinstance(x, str) and bool(re.fullmatch(r"[A-Za-z0-9_-]{1,128}", x))


def _positive_tokens(x):
    return type(x) is int and 0 < x <= MAX_TOKENS


def _optional_tokens(usage):
    # Official Codex non-interactive JSONL usage includes these version-optional
    # counters. Absence is fine; present values must be bounded exact integers.
    return all(name not in usage or (type(usage[name]) is int and 0 <= usage[name] <= MAX_TOKENS)
               for name in ("cached_input_tokens", "cache_write_input_tokens", "reasoning_output_tokens"))


def codex_execution_proof(provider, trusted_fresh_exec, code, raw):
    # "trusted_fresh_exec" must be set by the owning adapter after binding the
    # known local subprocess and job/attempt, never accepted from its output.
    # Absence or unqualified evidence is UNKNOWN, not proof of no execution.
    if provider != "codex" or trusted_fresh_exec is not True or type(code) is not int or code != 0:
        return None
    if not isinstance(raw, bytes) or not raw or len(raw) > MAX_STREAM:
        return None
    rows = raw.split(b"\n")
    if rows[-1] == b"":
        rows.pop()
    if not 3 <= len(rows) <= MAX_EVENTS:
        return None
    thread, turn, done, message = False, False, False, False
    item_types, finished_items = {}, set()
    try:
        for n, line in enumerate(rows):
            if not line or len(line) > MAX_LINE:
                return None
            e = json.loads(line.decode("utf-8"), object_pairs_hook=_unique, parse_constant=_finite)
            if not isinstance(e, dict) or done or e.get("error") is not None:
                return None
            kind = e.get("type")
            if kind == "thread.started":
                if n != 0 or thread or not _identifier(e.get("thread_id")):
                    return None
                thread = True
            elif kind == "turn.started":
                if not thread or turn or n != 1:
                    return None
                turn = True
            elif kind in ("item.started", "item.updated", "item.completed"):
                if not turn:
                    return None
                item = e.get("item")
                if not isinstance(item, dict) or not _identifier(item.get("id")) or not isinstance(item.get("type"), str) or item["type"] not in KNOWN_ITEMS:
                    return None
                item_id, item_type = item["id"], item["type"]
                if item_id in finished_items or item_types.get(item_id, item_type) != item_type:
                    return None
                item_types[item_id] = item_type
                if kind == "item.completed":
                    finished_items.add(item["id"])
                    if item["type"] == "agent_message":
                        if item.get("error") is not None or item.get("status") not in (None, "completed"):
                            return None
                        body = item.get("text")
                        if not isinstance(body, str) or not body.strip() or len(body.encode("utf-8")) > MAX_LINE:
                            return None
                        message = True
            elif kind == "turn.completed":
                if not turn or not message or n != len(rows) - 1:
                    return None
                usage = e.get("usage")
                if not isinstance(usage, dict) or not _positive_tokens(usage.get("input_tokens")) or not _positive_tokens(usage.get("output_tokens")) or not _optional_tokens(usage):
                    return None
                # An explicit error alongside completion is contradictory.
                if e.get("error") is not None:
                    return None
                done = True
            else:
                # Error/turn.failed/unsupported or future event: unavailable.
                return None
    except (UnicodeError, ValueError, TypeError, RecursionError):
        return None
    return PROOF if thread and turn and message and done else None
