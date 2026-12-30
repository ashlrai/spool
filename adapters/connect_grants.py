#!/usr/bin/env python3
"""Keep connected computers and plans, storing only a fingerprint of each grant.

Read one JSON object from standard input:

    {"user": "usr_1", "action": "connect", "grants": [],
     "provider": "claude", "kind": "claude", "account": "work",
     "scopes": ["usage"], "token": "…"}

`action` is `connect`, `revoke` or `list`. `grants` is the current list for
this store. Each stored grant has `id`, `user`, `provider`, `kind`, `account`,
`scopes` and a SHA-256 `fingerprint`. Kinds are mac, linux, ssh, local_model,
codex, claude, devin, grok, gemini, antigravity, glm, duet and dot.

Connect takes a nonempty `token`, or an `oauth` object with `access_token` or
`token`. The token is fingerprinted and dropped. The same provider and account
for this user replaces the old grant; the answer then has `"replaced": true`.
Revoke takes `id` and drops that grant of this user. An unknown id is refused.
List returns this user's grants. When `caller` is `dashboard`, fingerprints
are left out.

The answer is `{"grants": […]}` plus `replaced` and `grant` on connect.
Unknown kind or malformed input writes a message on stderr, nothing on
stdout, and exits 2. Error text never copies a token.
"""

import hashlib
import json
import sys

KINDS = frozenset({
    "mac", "linux", "ssh", "local_model", "codex", "claude", "devin", "grok",
    "gemini", "antigravity", "glm", "duet", "dot",
})
STORED = ("id", "user", "provider", "kind", "account", "scopes", "fingerprint")
HEX = frozenset("0123456789abcdef")


def unique(pairs):
    found = dict(pairs)
    if len(found) != len(pairs):
        raise ValueError("a JSON key appears more than once")
    return found


def fail(message):
    print(message, file=sys.stderr)
    raise SystemExit(2)


def text(value, field):
    if not isinstance(value, str) or not value or value != value.strip() or not value.isprintable():
        raise ValueError(f"{field} must be a nonempty string without surrounding spaces")
    return value


def scopes_of(value):
    if value is None:
        return []
    if not isinstance(value, list) or not all(
            isinstance(item, str) and item and item == item.strip() and item.isprintable()
            for item in value):
        raise ValueError("scopes must be a list of nonempty strings")
    if len(value) != len(set(value)):
        raise ValueError("a scope appears more than once")
    return list(value)


def fingerprint_of(secret):
    return hashlib.sha256(secret.encode("utf-8")).hexdigest()


def secret_of(data):
    token = data.get("token")
    oauth = data.get("oauth")
    if token is not None and oauth is not None:
        raise ValueError("connect takes a token or an OAuth result, not both")
    if isinstance(token, str) and token:
        return token
    if isinstance(oauth, dict):
        for key in ("access_token", "token"):
            value = oauth.get(key)
            if isinstance(value, str) and value:
                return value
        raise ValueError("OAuth result needs an access token")
    raise ValueError("connect needs a token or an OAuth result")


def grant_id(user, provider, account, given):
    if given is not None:
        return text(given, "id")
    digest = hashlib.sha256(f"{user}\n{provider}\n{account}".encode("utf-8")).hexdigest()
    return "gnt_" + digest[:16]


def stored(row, index):
    where = f"grants[{index}]"
    if not isinstance(row, dict):
        raise ValueError(f"{where} must be an object")
    grant = {
        "id": text(row.get("id"), f"{where}.id"),
        "user": text(row.get("user"), f"{where}.user"),
        "provider": text(row.get("provider"), f"{where}.provider"),
        "kind": row.get("kind"),
        "account": text(row.get("account"), f"{where}.account"),
        "scopes": scopes_of(row.get("scopes")),
        "fingerprint": row.get("fingerprint"),
    }
    if grant["kind"] not in KINDS:
        raise ValueError("unknown kind")
    mark = grant["fingerprint"]
    if not isinstance(mark, str) or len(mark) != 64 or any(ch not in HEX for ch in mark):
        raise ValueError(f"{where}.fingerprint must be a SHA-256 hex digest")
    return grant


def public(grant, dashboard):
    row = {key: grant[key] for key in STORED}
    if dashboard:
        del row["fingerprint"]
    return row


def load(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    user = text(data.get("user"), "user")
    action = data.get("action")
    if action not in ("connect", "revoke", "list"):
        raise ValueError("action must be connect, revoke or list")
    rows = data.get("grants")
    if not isinstance(rows, list):
        raise ValueError("grants must be a list")
    grants = [stored(row, index) for index, row in enumerate(rows)]
    ids = [grant["id"] for grant in grants]
    if len(ids) != len(set(ids)):
        raise ValueError("a grant id appears more than once")
    return user, action, grants


def connect(user, grants, data):
    provider = text(data.get("provider"), "provider")
    kind = data.get("kind", provider)
    if kind not in KINDS:
        raise ValueError("unknown kind")
    account = text(data.get("account"), "account")
    scopes = scopes_of(data.get("scopes"))
    mark = fingerprint_of(secret_of(data))
    match = next((grant for grant in grants
                  if grant["user"] == user and grant["provider"] == provider
                  and grant["account"] == account), None)
    identifier = grant_id(user, provider, account, data.get("id") if match is None else match["id"])
    if match is None and any(grant["id"] == identifier for grant in grants):
        raise ValueError("grant id is already used")
    grant = {
        "id": identifier, "user": user, "provider": provider, "kind": kind,
        "account": account, "scopes": scopes, "fingerprint": mark,
    }
    kept = [row for row in grants if row is not match]
    kept.append(grant)
    return kept, grant, match is not None


def revoke(user, grants, data):
    identifier = text(data.get("id"), "id")
    kept = [grant for grant in grants
            if not (grant["user"] == user and grant["id"] == identifier)]
    if len(kept) == len(grants):
        raise ValueError("unknown grant")
    return kept


def apply(data):
    user, action, grants = load(data)
    dashboard = data.get("caller") == "dashboard"
    replaced = None
    changed = None
    if action == "connect":
        grants, changed, replaced = connect(user, grants, data)
    elif action == "revoke":
        grants = revoke(user, grants, data)
    mine = [public(grant, dashboard) for grant in grants if grant["user"] == user]
    answer = {"grants": mine}
    if action == "connect":
        answer["replaced"] = replaced
        answer["grant"] = public(changed, dashboard)
    return answer


def main():
    try:
        raw = sys.stdin.buffer.read().decode("utf-8")
        data = json.loads(raw, object_pairs_hook=unique)
        answer = apply(data)
        encoded = json.dumps(answer, separators=(",", ":"), ensure_ascii=True)
    except SystemExit:
        raise
    except (ValueError, UnicodeDecodeError, RecursionError, TypeError):
        # Parser messages can quote stdin, which may hold a token.
        fail("invalid input")
    print(encoded)
    return 0


if __name__ == "__main__":
    sys.exit(main())
