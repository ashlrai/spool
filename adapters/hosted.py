#!/usr/bin/env python3
"""A single, ledger-backed Codex Cloud turn for a public Spool fixture.

Inventory and plan never start a session. Only the worker may submit a
task. Read docs/hosted.md before enabling this optional resource.
"""

import argparse
from concurrent.futures import Future, TimeoutError as FutureTimeout
from contextlib import suppress
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
from threading import Thread
import time


# The public goal and prompt of each kind of challenge, without the size, so
# that the list can grow. Coverage and mutable labels do not count. Changes to
# the wording require a fresh review. See hosted.md.
CATALOG = "2cfcd49bfc03ae7f388a8d2bf5c93b78f1f168b5194e575aa0a631cabd751591"
# The largest number in an answer to each kind.
KINDS = dict(alias=64, busy=64, checks=150, grant=64, pause=149, tie=64, turn=250, weekly=64)
CHALLENGE = re.compile("(%s)-([1-9][0-9]{0,2})" % "|".join(KINDS))
VERSION = "0.179.0"
SHA = re.compile("[0-9a-f]{64}")
MODEL = re.compile(r"(?:gpt-[0-9]|o[0-9])[a-z0-9.-]{0,95}")
ENVIRONMENT = re.compile(r"asenvcfg_[A-Za-z0-9_-]{1,112}")
NAME = re.compile(r"[a-zA-Z0-9_][a-zA-Z0-9_-]{0,95}")
MAX = 2 * 1024 * 1024
WINDOWS = os.name == "nt"
PREFIX = (
    "Solve this public numerical example by reasoning alone. Do not use tools, "
    "access files, run commands, delegate, or contact any other service.\n\n"
)
ROUTE = ["exec", "--cloud", "--ignore-user-config", "-c", 'forced_login_method="chatgpt"']
TARGET = {"kind": "hosted_session", "provider": "codex"}


class Stop(Exception):
    """Only static codes may cross the adapter boundary."""


def require(test, code="invalid"):
    if not test:
        raise Stop(code)


def canonical(value):
    return json.dumps(value, allow_nan=False, ensure_ascii=True, sort_keys=True, separators=(",", ":")).encode()


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def decode(raw):
    def unique(items):
        obj = dict(items)
        require(len(items) == len(obj))
        return obj

    def invalid(_):
        raise Stop("invalid")

    require(0 < len(raw) <= MAX)
    try:
        result = json.loads(raw.decode("utf8"), object_pairs_hook=unique, parse_constant=invalid)
    except (UnicodeDecodeError, json.JSONDecodeError, RecursionError):
        raise Stop("invalid") from None
    require(isinstance(result, dict))
    return result


def read(path, limit=MAX, private=False):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_size <= limit and info.st_nlink == 1)
    if private and not WINDOWS:
        require(info.st_uid == os.getuid() and not info.st_mode & 0o077)
    with path.open("rb") as stream:
        require(os.path.samestat(info, os.fstat(stream.fileno())))
        raw = stream.read(limit + 1)
        require(len(raw) == info.st_size)
        return raw


def fingerprint(path):
    info = path.stat()
    require(stat.S_ISREG(info.st_mode) and 0 < info.st_size <= 768 * 1024 * 1024, "binary")
    state = hashlib.sha256()
    with path.open("rb") as f:
        require(os.path.samestat(info, os.fstat(f.fileno())))
        for block in iter(lambda: f.read(1024 * 1024), b""):
            state.update(block)
    return state.hexdigest()


def executable(name):
    path = shutil.which(name)
    require(path and os.path.isabs(path), "cli_unavailable")
    target = Path(path).resolve(strict=True)
    require(not WINDOWS or target.suffix.lower() == ".exe", "cli_unavailable")
    return target


def codex_binary():
    path = executable("codex")
    if path.name == "codex.js":
        # Bind approval to the native binary used by the official npm launcher,
        # not just a JavaScript shim that stays the same through upgrades.
        root = path.parent.parent
        require(root.name == "codex" and root.parent.name == "@openai", "unsupported_launcher")
        native = list(root.glob("node_modules/@openai/codex-*/vendor/*/bin/codex"))
        if not native:
            native = list(root.glob("vendor/*/bin/codex"))
        require(len(native) == 1, "unsupported_launcher")
        path = executable(str(native[0]))
        require(root in path.parents, "unsupported_launcher")
    return path


def environment(home):
    # Do not inherit provider keys, overrides, inherited shell startup files
    # or repository discovery variables. Authentication stays inside Codex.
    home = str(home)
    require(os.path.isabs(home), "home")
    env = dict(HOME=home, PATH=os.environ["PATH"], CI="1", TERM="dumb", NO_COLOR="1",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_TERMINAL_PROMPT="0")
    if WINDOWS:
        env.update(USERPROFILE=home, SYSTEMROOT=os.environ["SYSTEMROOT"])
    return env


def command(argv, cwd, env, deadline, prompt=None, rpc=None):
    require(time.monotonic() < deadline, "deadline")
    # Keep the live turn inside Spool's process group so cancellation can
    # stop the local client even if this adapter is killed first.
    isolated = not WINDOWS and prompt is None
    child = subprocess.Popen(
        argv, cwd=cwd, env=env, start_new_session=isolated,
        stdin=subprocess.PIPE if prompt or rpc else subprocess.DEVNULL,
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
    )
    result = Future()

    def collect():
        try:
            with child.stdout:
                if rpc:
                    with child.stdin:
                        value = rpc(child)
                    require(child.wait(timeout=1) == 0, "cli_failed")
                    result.set_result(value)
                    return
                if prompt:
                    with child.stdin:
                        child.stdin.write(prompt)
                raw = child.stdout.read(MAX + 1)
                require(len(raw) <= MAX and child.wait(timeout=1) == 0, "cli_failed")
                result.set_result(raw)
        except Exception as exc:
            result.set_exception(exc)

    Thread(target=collect, daemon=True).start()
    try:
        return result.result(timeout=max(0, deadline - time.monotonic()))
    except BaseException as exc:
        with suppress(OSError, subprocess.TimeoutExpired):
            if isolated:
                os.killpg(child.pid, signal.SIGKILL)
            else:
                child.kill()
            child.wait(timeout=1)
        if isinstance(exc, FutureTimeout):
            raise Stop("deadline") from None
        raise


def describe(name, binary, cwd, deadline):
    env = environment(cwd)
    env.update(DISABLE_AUTOUPDATER="1", CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1")
    raw = command([binary, "--version"], cwd, env, deadline)
    formats = {
        "codex": rb"codex-cli (\d+\.\d+\.\d+)",
        "claude": rb"(\d+\.\d+\.\d+) \(Claude Code\)",
        "devin": rb"devin (\d+\.\d+\.\d+)(?: \([a-f0-9]+\))?",
    }
    match = re.fullmatch(formats[name], raw.strip())
    require(match and len(raw) < 128, "version")
    version = match[1].decode()
    options = {}
    help_text = command([binary, "--help"], cwd, env, deadline)
    if name == "codex":
        require(re.search(rb"(?m)^\s*exec\s+", help_text), "exec_unavailable")
        help_text = command([binary, "exec", "--help"], cwd, env, deadline)
    flags = set(re.findall(r"(?m)(?:^|\s)(--[a-z-]+)(?=\s|$)", help_text.decode("utf8")))
    options.update(version=version, cloud="--cloud" in flags)
    if name == "codex":
        required = {"--cloud", "--env", "--json", "--model", "--output-last-message", "--ignore-user-config"}
        options.update(supported=version == VERSION and required <= flags,
                       environment_option="--env" if "--env" in flags else None,
                       saved_environment_count=None, environment_listing="unsupported")
    elif name == "claude":
        options.update(supported=False, self_hosted="--environment" in flags, reason="asynchronous_handoff")
    else:
        options.update(supported=False, print_mode="--print" in flags, reason="no_environment_binding")
    return options


def picker(binary, cwd, deadline, model, key=None):
    # Keep account and picker reads on the same connection. As in models.py,
    # bound the aggregate response and reject duplicate or hidden selections.
    def rpc(child):
        budget = MAX

        def send(method, **fields):
            child.stdin.write(canonical(dict(method=method, **fields)) + b"\n")
            child.stdin.flush()

        def ask(method, seq, **params):
            nonlocal budget
            send(method, id=seq, params=params)
            while True:
                raw = child.stdout.readline(budget + 1)
                budget -= len(raw)
                require(budget >= 0 and raw.endswith(b"\n"))
                frame = decode(raw)
                if "id" not in frame and isinstance(frame.get("method"), str):
                    continue
                require(type(frame.get("id")) is int and frame["id"] == seq
                        and "method" not in frame and "error" not in frame)
                return frame["result"]

        ask("initialize", 1, clientInfo=dict(name="spool", title="Spool", version="1"))
        send("initialized")
        binding = None
        if key:
            account = ask("account/read", 2, refreshToken=False)["account"]
            require(isinstance(account, dict) and account.get("type") == "chatgpt"
                    and isinstance(account.get("email"), str) and 0 < len(account["email"]) <= 320
                    and account.get("planType") in ("plus", "pro", "prolite", "promax", "team",
                                                   "business", "enterprise", "edu", "edu_plus", "edu_pro"),
                    "authorization_unknown")
            # Different plans produce unlinkable local review digests. No
            # account fields or raw response objects leave this function.
            binding = sha(canonical([key, account["email"], account["planType"], account.get("workspaceName")]))
        params = dict(modelProvider="openai", includeHidden=False, limit=64)
        cursors = set()
        matches = 0
        for seq in range(3 if key else 2, 19 if key else 18):
            page = ask("model/list", seq, **params)
            require(isinstance(page["data"], list) and len(page["data"]) <= 64)
            for row in page["data"]:
                if row["id"] == model or row["model"] == model:
                    require(row["hidden"] is False and row["id"] == row["model"] == model)
                    matches += 1
            cursor = page["nextCursor"]
            if cursor is None:
                require(matches <= 1)
                return matches == 1, binding
            require(isinstance(cursor, str) and 0 < len(cursor) <= 4096 and cursor not in cursors)
            cursors.add(cursor)
            params["cursor"] = cursor
        raise Stop("page_limit")

    return command([binary, "app-server"], cwd, environment(os.environ["HOME"]), deadline, rpc=rpc)


def inventory(args):
    require(not args.model or valid_model(args.model), "invalid_model")
    require(not args.environment or ENVIRONMENT.fullmatch(args.environment), "invalid_environment")
    report = {}
    with tempfile.TemporaryDirectory(prefix="spool-hosted-inventory-") as cwd:
        for name in ("codex", "claude", "devin"):
            try:
                binary = codex_binary() if name == "codex" else executable(name)
                report[name] = describe(name, binary, cwd, time.monotonic() + 5)
            except Exception:
                report[name] = {"supported": False, "reason": "cli_unavailable"}
        codex = report["codex"]
        if args.environment:
            codex.update(environment_syntax=True, environment_verified=False)
        if args.model:
            codex["model_listed"] = None
            if codex["supported"]:
                with suppress(Exception):
                    codex["model_listed"], _ = picker(codex_binary(), cwd, time.monotonic() + 15, args.model)
    return dict(version=1, observed_at=int(time.time()), providers=report, billing="unknown")


def valid_model(value):
    return MODEL.fullmatch(value) and ".." not in value and not value.endswith(("-latest", "-", "."))


def wording(row):
    match = CHALLENGE.fullmatch(row["id"])
    require(match, "public_catalog")
    kind, size = match.groups()
    # The size shows up only in these two forms. Any other number stays and
    # changes the hash.
    return [kind] + [row[key].replace("exactly " + size + " ", "exactly N ").replace('"' + row["id"] + '"', '"N"')
                     for key in ("goal", "prompt")]


def public_case(spool, challenge, cwd, deadline):
    raw = command([spool, "community", "list", "--all"], cwd, environment(cwd), deadline)
    catalog = decode(raw)
    rows = catalog["challenges"]
    kinds = sorted({tuple(wording(row)) for row in rows})
    require(catalog["version"] == 1 and sha(canonical(kinds)) == CATALOG, "public_catalog")
    selected = next((row for row in rows if row["id"] == challenge), None)
    require(selected and selected["status"] == "open", "challenge_not_open")
    return selected


def location(pool):
    path = Path(pool)
    require(path.is_absolute() and path.resolve() == path, "pool_path")
    return path.parent / ".spool" / "hosted"


def meter(args, pool):
    require(type(pool.get("version")) is int and pool["version"] == 1, "pool")
    sources = {name: c for name, c in pool.get("collectors", {}).items()
               if args.window in c["windows"]}
    require(len(sources) == 1 and next(iter(sources.values())).get("command"), "meter_required")
    # A single collector often supplies both a short reset and a weekly
    # ceiling. Preserve every named restriction and the original ledger keys.
    names = next(iter(sources.values()))["windows"]
    windows = {name: pool["windows"][name] for name in names}
    require(len(windows) == len(names), "meter_required")
    for window in windows.values():
        require(window.get("kind") == "observed"
                and type(window.get("limit")) is int and window["limit"] > 0
                and type(window.get("max_age_seconds")) is int and window["max_age_seconds"] > 0,
                "meter_required")
    return windows, sources, sha(canonical([windows, sources]))


def destination(args):
    location(args.pool)
    if args.operation == "plan" and args.out:
        target = Path(args.out)
        require(target.is_absolute() and target.parent == Path(args.pool).parent
                and target.resolve() == target and target.suffix == ".json", "unsafe_output")
        return str(target)
    return args.pool


def plan(args, cwd, deadline):
    target_pool = destination(args)
    require(valid_model(args.model), "invalid_model")
    require(ENVIRONMENT.fullmatch(args.environment), "invalid_environment")
    require(NAME.fullmatch(args.resource) and NAME.fullmatch(args.window), "invalid_scope")
    windows, _, meter_key = meter(args, decode(read(Path(args.pool))))
    now = int(time.time())
    expiry = args.expires_at if args.expires_at is not None else now + 3600
    require(now < expiry <= now + 86400, "expired_review")
    require(Path(args.spool).is_absolute(), "spool_path")
    if args.operation == "worker":
        # Without a review no worker can be ready. Do not start CLIs or hash
        # binaries to say so. The receipt itself is checked in authorize.
        receipt = location(args.pool) / (args.expect_plan + ".review.json")
        require(os.path.lexists(receipt), "review_required")
    elif args.operation == "review":
        require(SHA.fullmatch(args.expect_plan), "invalid_plan")
        receipt = location(args.pool) / (args.expect_plan + ".review.json")
        require(not os.path.lexists(receipt), "already_reviewed")
    spool = executable(args.spool)
    binary = codex_binary()
    require(describe("codex", binary, cwd, deadline)["supported"], "unsupported_codex")
    case = public_case(spool, args.challenge, cwd, deadline)
    preview = dict(
        version=1, provider="codex", cli_version=VERSION, model=args.model,
        challenge=case["id"], prompt=PREFIX + case["prompt"], billing="unknown",
        max_calls=1, ledger_units=1, expires_at=expiry, target=TARGET,
        source="empty_local_repository", environment_verified=False,
        environment_sha256=sha(args.environment.encode()),
        meter_sha256=meter_key, shared_window_count=len(windows),
        scope_sha256=sha(canonical([target_pool, args.resource, args.window])),
        codex_sha256=fingerprint(binary), spool_sha256=fingerprint(spool),
        adapter_sha256=fingerprint(Path(__file__)),
    )
    key = sha(canonical(preview))
    return preview, key, case, spool, binary


def directory(path, private=False):
    info = path.lstat()
    require(stat.S_ISDIR(info.st_mode) and path.resolve() == path, "unsafe_state")
    if not WINDOWS:
        require(info.st_uid == os.getuid() and not info.st_mode & (0o077 if private else 0o022), "unsafe_state")
    return path


def sync(path):
    if not WINDOWS:
        fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)


def once(path, obj):
    # An empty/torn intent still prevents a subsequent call. Never truncate.
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0), 0o600)
    with os.fdopen(fd, "wb") as out:
        out.write(canonical(obj) + b"\n")
        out.flush()
        os.fsync(out.fileno())
    sync(path.parent)


def export(args, obj):
    path = Path(args.out).absolute()
    # Another project's ledger or receipts are as private as our own. Some
    # filesystems ignore case. A pool may itself live in such a directory.
    require(path.parent.resolve() == path.parent
            and (path.parent == Path(args.pool).parent or ".spool" not in map(str.lower, path.parts)),
            "unsafe_output")
    once(path, obj)


def dedicated_pool(args, key, expiry):
    pool = decode(read(Path(args.pool)))
    windows, sources, _ = meter(args, pool)
    name = args.resource
    require(all(name not in pool.get(k, {}) for k in ("groups", "resources", "actions")), "name_in_use")
    cmd = [
        sys.executable, "-I", "-S", str(Path(__file__).resolve()), "worker",
        "--pool", destination(args), "--spool", args.spool, "--resource", name,
        "--window", args.window, "--challenge", args.challenge, "--model", args.model,
        "--environment", args.environment, "--expect-plan", key, "--expires-at", str(expiry),
        "--live", "--isolated-environment",
    ]
    return {
        "version": 1, "default": name, "windows": windows, "collectors": sources,
        "groups": {name: dict(billing="subscription", slots=1, limit=1, windows=sorted(windows))},
        "resources": {name: dict(group=name, target=TARGET, env=["HOME"], command=cmd,
                                 units=1, context_bytes=8192, probe=True)},
        "actions": {name: dict(writer=name)},
    }


def authorize(args, key, binary, cwd, deadline):
    # The public app-server does not expose saved environment membership.
    # An operator must review the exact target, isolation and subscription
    # before a probe can claim that a hosted worker is ready.
    root = location(args.pool)
    path = root / (key + ".review.json")
    approving = args.operation == "review"
    if approving:
        require(args.authorized_target and args.isolated_environment and args.subscription_approved, "review_required")
        # Asking for another review here would only repeat this step.
        require(not os.path.lexists(path), "already_reviewed")
        root.parent.mkdir(mode=0o700, exist_ok=True)
        directory(root.parent)
        root.mkdir(mode=0o700, exist_ok=True)
        sync(root.parent)
    directory(root, private=True)
    if not approving:
        saved = decode(read(path, 2048, private=True))
        require(type(saved["at"]) is int and 0 < saved["at"] <= int(time.time()), "review_required")
    found, binding = picker(binary, cwd, min(deadline, time.monotonic() + 15), args.model, key)
    require(found, "model_missing")
    now = int(time.time())
    require(binding and now < args.expires_at, "authorization_unknown")
    approval = dict(version=1, plan_sha256=key, at=now if approving else saved["at"],
                    expires_at=args.expires_at, binding=binding, isolated_environment=True,
                    authorized_target=True, subscription_approved=True)
    if approving:
        once(path, approval)
    else:
        require(canonical(saved) == canonical(approval), "authorization_unknown")


def route(args, meter_key):
    pool = decode(read(Path(args.pool)))
    windows, sources, current_meter = meter(args, pool)
    require(current_meter == meter_key, "changed")
    worker = pool["resources"][args.resource]
    account = worker["group"]
    group = pool["groups"][account]
    # This is the operator's admission class, not an assertion about vendor
    # pricing. Neither a local group nor an unmetered API fallback qualifies.
    require(pool["default"] == account == args.resource
            and all(set(pool[k]) == {account} for k in ("resources", "groups", "actions"))
            and pool["windows"] == windows and pool["collectors"] == sources
            and group["billing"] == "subscription"
            and all(type(n) is int and n == 1 for n in (group["limit"], group["slots"], worker["units"]))
            and worker.get("probe") is True and not worker.get("disabled")
            and not worker.get("host") and not worker.get("follow")
            and worker.get("target") == TARGET and worker.get("env") == ["HOME"], "resource_scope")
    cmd = worker["command"]
    require(cmd[1:3] == ["-I", "-S"] and Path(cmd[3]).is_absolute()
            and Path(cmd[3]).resolve() == Path(__file__).resolve()
            and cmd[4:] == sys.argv[1:len(sys.argv) - int(args.probe)], "resource_command")
    # The pool has no other action, as required above.
    action = pool["actions"][account]
    require(action["writer"] == account and len(action.get("readers", [])) == 0, "resource_scope")
    require(set(group.get("windows", []) + worker.get("windows", [])) == set(windows), "meter_required")
    return account, windows


def reservation(args, data, meter_key, pool_key):
    """Observe a live debit and exactly one matching, solo writer dispatch.

    The Rust coordinator is the only ledger writer. Do not re-charge a
    shared window here, even if it was named on both resource and group.
    """
    account, windows = route(args, meter_key)
    state = directory(location(args.pool).parent)
    ledger = decode(read(state / "capacity.json"))
    now = int(time.time())
    require(type(ledger["spent"][account]) is int and ledger["spent"][account] == 1, "reservation_required")
    for name, window in windows.items():
        usage = ledger["usage"][name]
        observation = usage["observation"]
        require(name not in ledger.get("unavailable", [])
                and usage["window"] == window
                and type(usage["used"]) is int and 1 <= usage["used"] <= window["limit"]
                and 0 <= now - observation["observed_at"] < window["max_age_seconds"]
                and now < observation["reset_at"]
                and type(observation["local_units"]) is int and observation["local_units"] >= 1
                and 0 <= now - observation["last_charge_at"] <= 120, "meter_required")
    matches = [(k, r) for k, r in ledger["pending"].items() if account in r["groups"]]
    require(len(matches) == 1, "reservation_required")
    run, pending = matches[0]
    require(NAME.fullmatch(run) and pending["role"] == "writer" and pending["groups"] == [account]
            and type(pending["total_units"]) is int and pending["total_units"] == 1, "reservation_required")
    folder = directory(directory(state / "runs") / run)
    record = decode(read(folder / "record.json"))
    start, end = record["events"][0], record["events"][-1]
    require(record["id"] == run and record["live"] is True and record["status"] == "running"
            and record["action"] == account and type(record["units"]) is int and record["units"] == 1
            and start["event"] == "plan" and start["detail"]["all_in"] is True
            and start["detail"]["pool_sha256"] == record["pool_sha256"] == pool_key
            and end["event"] == "dispatch" and end["run"] == run
            and 0 <= now - end["at"] <= 120, "reservation_required")
    event = end["detail"]
    require(event["family"] == "community-pace" and event["role"] == "writer"
            and event["step"] == pending["step"] and event["workers"] == [args.resource]
            and type(event["units"]) is int and event["units"] == 1
            and event["groups"] == {args.resource: account}
            and event["worker_units"] == {args.resource: 1}
            and type(event["worker_units"][args.resource]) is int
            and event["input_bytes"] == len(data) and event["request_sha256"] == sha(data),
            "dispatch_required")


def request(data, case):
    name = "case-" + case["id"] + ".json"
    # The frozen community verifier selects this sole public hint when it
    # rejects the empty baseline. Do not forward any feedback to the provider.
    feedback = canonical(dict(
        version=1, stage="baseline",
        hints=["Use exactly four integers. Recalculate both sides of the change."],
    )).decode()
    expected = dict(version=1, role="writer", goal=case["goal"], files={name: "[]\n"},
                    writable=[name], briefs=[], feedback=feedback)
    require(len(data) <= 8192, "public_fixture_required")
    asked = decode(data)
    # How long the call may take says nothing about the task.
    require(type(asked.pop("timeout_ms", 0)) is int and canonical(asked) == canonical(expected),
            "public_fixture_required")
    return name


def numbers(raw, challenge):
    value = decode(raw)
    require(set(value) == {"version", "challenge", "values"} and type(value["version"]) is int
            and value["version"] == 1 and value["challenge"] == challenge)
    items = value["values"]
    most = KINDS[challenge.split("-")[0]]
    require(isinstance(items, list) and len(items) == 4 and all(type(n) is int and 1 <= n <= most for n in items))
    return dict(version=1, challenge=challenge, values=items)


def completed(raw, output, args):
    require(len(output) <= 4096 and 0 < len(raw) <= MAX)
    lines = raw.splitlines()
    require(4 <= len(lines) <= 128)
    events = [decode(line) for line in lines]
    require(events[0]["type"] == "thread.started" and isinstance(events[0]["thread_id"], str)
            and 0 < len(events[0]["thread_id"]) <= 256
            and events[1]["type"] == "turn.started" and events[-1]["type"] == "turn.completed")
    for event in events:
        require(event.get("model", args.model) == args.model
                and event.get("environment_id", args.environment) == args.environment)
    messages = []
    for event in events[2:-1]:
        require(event["type"] in ("item.started", "item.updated", "item.completed"))
        item = event["item"]
        require(item["type"] in ("reasoning", "agent_message"))
        if event["type"] == "item.completed" and item["type"] == "agent_message":
            require(item.get("phase") in (None, "final_answer"))
            messages.append(item["text"])
    require(len(messages) == 1 and messages[0].encode().strip() == output.strip())
    return numbers(output, args.challenge)


def repository(cwd, deadline):
    repo = cwd / "empty"
    repo.mkdir(mode=0o700)
    # No working tree, remote, branch contents, hooks or inherited Git
    # configuration from the caller. --env is always explicit.
    command([executable("git"), "init", "--quiet", "--initial-branch=spool-public", "--template="],
            repo, environment(cwd), deadline)
    return repo


def answer(binary, cwd, repo, args, prompt, deadline):
    output = cwd / "answer.json"
    argv = [binary, *ROUTE, "--env", args.environment, "--model", args.model,
            "--json", "--output-last-message", output, "-"]
    raw = command(argv, repo, environment(os.environ["HOME"]), deadline, prompt.encode())
    return completed(raw, read(output, 4096), args)


def verify(spool, cwd, packet, deadline):
    path = cwd / "case.json"
    once(path, packet)
    result = decode(command([spool, "community", "check", path], cwd, environment(cwd), deadline))
    require(result.get("values") == packet["values"] and result.get("challenge") == packet["challenge"]
            and result.get("case_sha256") == sha(json.dumps(packet, separators=(",", ":")).encode())
            and isinstance(result.get("evidence"), dict), "replay_failed")
    return result["case_sha256"]


def worker(args, cwd):
    deadline = time.monotonic() + (4 if args.probe else 130)
    key = args.expect_plan
    require(SHA.fullmatch(key), "invalid_plan")
    root = location(args.pool)
    intent = root / (key + ".intent.json")
    done = root / (key + ".verified.json")
    # A spent plan stays spent. Do not start CLIs or hash binaries to say so.
    require(not os.path.lexists(intent) and not os.path.lexists(done), "already_attempted")
    preview, planned, case, spool, binary = plan(args, cwd, deadline)
    require(args.live and args.isolated_environment and planned == key, "review_required")
    route(args, preview["meter_sha256"])
    if not args.probe:
        data = sys.stdin.buffer.read(8193)
        name = request(data, case)
        # The caller stops this process after its own limit. A turn it would
        # cut short must not spend the plan.
        deadline -= max(0, 130 - decode(data).get("timeout_ms", 130000) / 1000)
        # Rust canonicalizes typed pools and includes selected models in the
        # hash. Ask that exact binary for its offline view, without refreshing
        # a collector or probing a second time.
        usage = decode(command([spool, "--pool", args.pool, "usage"], cwd, environment(cwd), deadline))
        pool_key = usage["pool_sha256"]
        require(SHA.fullmatch(pool_key), "pool")
        reservation(args, data, preview["meter_sha256"], pool_key)
    # Without a working Git no turn can start. Find out before a probe says
    # ready or an intent spends the plan.
    repo = repository(cwd, deadline)
    authorize(args, key, binary, cwd, deadline)
    if args.probe:
        return dict(version=1, state="available", evidence="worker_ready",
                    billing_class="subscription", target=TARGET)
    reservation(args, data, preview["meter_sha256"], pool_key)
    require(int(time.time()) < preview["expires_at"] and fingerprint(binary) == preview["codex_sha256"]
            and fingerprint(spool) == preview["spool_sha256"], "changed")
    # Leave time to check the answer. A turn that cannot start must not spend
    # the plan either.
    turn_deadline = deadline - 5
    require(time.monotonic() < turn_deadline, "deadline")
    claim = dict(version=1, plan_sha256=key, challenge=case["id"], at=int(time.time()))
    once(intent, claim)
    packet = answer(binary, cwd, repo, args, preview["prompt"], turn_deadline)
    digest = verify(spool, cwd, packet, deadline)
    once(done, dict(**claim, packet=packet, case_sha256=digest))
    return dict(brief="Public example checked by Spool.", edits={name: canonical(packet["values"]).decode() + "\n"})


def status(args):
    key = args.expect_plan
    require(SHA.fullmatch(key), "invalid_plan")
    root = location(args.pool)
    intent = root / (key + ".intent.json")
    done = root / (key + ".verified.json")
    report = dict(version=1, plan_sha256=key, billing="unknown", status="held",
                  environment_verified=False, output_available=False)
    if not os.path.lexists(root):
        return dict(report, status="not_started")
    directory(root, private=True)
    if not os.path.lexists(intent) and not os.path.lexists(done):
        return dict(report, status="not_started")
    try:
        claim = decode(read(intent, 2048, private=True))
        require(set(claim) == {"version", "plan_sha256", "challenge", "at"}
                and type(claim["version"]) is int and claim["version"] == 1
                and claim["plan_sha256"] == key and type(claim["at"]) is int
                and CHALLENGE.fullmatch(claim["challenge"]))
        record = decode(read(done, 4096, private=True))
        packet = numbers(canonical(record["packet"]), claim["challenge"])
        digest = sha(json.dumps(packet, separators=(",", ":")).encode())
        require(canonical(record) == canonical(dict(**claim, packet=packet, case_sha256=digest)))
    except Exception:
        return report
    if args.out:
        export(args, packet)
    return dict(report, status="verified", output_available=True, exported=bool(args.out),
                challenge=packet["challenge"], case_sha256=digest)


class Arguments(argparse.ArgumentParser):
    def error(self, message):
        raise Stop("arguments")


def parse(argv):
    parser = Arguments(prog="hosted.py", allow_abbrev=False)
    commands = parser.add_subparsers(dest="operation", required=True)
    local = commands.add_parser("inventory", allow_abbrev=False)
    local.add_argument("--json", action="store_true", help="Emit JSON (default)")
    local.add_argument("--model", help="Explicitly read model/list and check one requested model")
    local.add_argument("--environment", help="Check saved environment ID syntax only")
    for name in ("plan", "review", "worker", "status"):
        sub = commands.add_parser(name, allow_abbrev=False)
        sub.add_argument("--pool", required=True, help="Absolute pool path")
        if name != "plan":
            sub.add_argument("--expect-plan", required=True)
        if name == "status":
            sub.add_argument("--out", help="Write the verified public packet to a new file")
            continue
        for flag in ("spool", "resource", "window", "model", "environment", "challenge"):
            sub.add_argument("--" + flag, required=True)
        sub.add_argument("--expires-at", type=int, required=name != "plan")
        if name == "plan":
            sub.add_argument("--out", help="Write a new adjacent, dedicated private pool without enabling it")
        else:
            sub.add_argument("--isolated-environment", action="store_true", required=True)
        if name == "review":
            sub.add_argument("--authorized-target", action="store_true", required=True)
            sub.add_argument("--subscription-approved", action="store_true", required=True)
        if name == "worker":
            sub.add_argument("--live", action="store_true", required=True)
            sub.add_argument("--probe", action="store_true")
    return parser.parse_args(argv)


def main():
    args = result = None
    code = 0
    try:
        args = parse(sys.argv[1:])
        if args.operation == "inventory":
            result = inventory(args)
        elif args.operation == "status":
            result = status(args)
        else:
            with tempfile.TemporaryDirectory(prefix="spool-hosted-") as tmp:
                cwd = Path(tmp).resolve()
                if args.operation == "worker":
                    result = worker(args, cwd)
                else:
                    deadline = time.monotonic() + 20
                    preview, key, _, _, binary = plan(args, cwd, deadline)
                    if args.operation == "plan":
                        if args.out:
                            export(args, dedicated_pool(args, key, preview["expires_at"]))
                        result = dict(**preview, plan_sha256=key)
                    else:
                        require(key == args.expect_plan, "changed")
                        authorize(args, key, binary, cwd, deadline)
                        result = dict(version=1, status="reviewed", plan_sha256=key,
                                      expires_at=args.expires_at, environment_verified=False, billing="unknown")
    except Exception as exc:
        if result is not None:
            # Only removing the temporary directory can fail after there is a
            # result. That must not discard a finished, paid turn.
            pass
        elif args and args.operation == "worker":
            if args.probe:
                if isinstance(exc, Stop) and str(exc) in ("already_attempted", "expired_review", "model_missing"):
                    evidence = "model_missing" if str(exc) == "model_missing" else "worker_unavailable"
                    result = dict(version=1, state="unavailable", evidence=evidence)
                else:
                    result = dict(version=1, state="unknown", evidence="inventory_unknown")
            else:
                # No model output, nonzero CLI code or timeout says that the
                # session has ended, so nobody else may do the same work yet.
                code = 70
                result = dict(version=1, status="uncertain", stage="transport")
        else:
            code = 2
            reason = str(exc) if isinstance(exc, Stop) else "unavailable"
            result = dict(version=1, status="error", reason=reason)
    print(canonical(result).decode())
    return code


if __name__ == "__main__":
    sys.exit(main())
