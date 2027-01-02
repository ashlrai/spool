#!/usr/bin/env python3
"""Inventory public integration labels, without invoking a model or tool.

  python3 -I -S integrations.py                # standard SDK locations only
  python3 -I -S integrations.py --refresh      # also ask local CLIs for metadata

The engine supplies this over stdin, with the shared runtime in front. Never echo provider
diagnostics, argv, arbitrary names, server URLs, credentials or tool schemas.
"""

from concurrent.futures import FIRST_COMPLETED, TimeoutError as FutureTimeout, wait
from contextlib import suppress
from functools import cache
import json
import os
from pathlib import Path
import re
import shutil
import signal
import site
import stat
import subprocess
import sys
import sysconfig
import tempfile
import time



if not globals().get("READY"):
    import runpy
    _runtime_path = str(Path(__file__).resolve().with_name("runtime.py"))
    try:
        _runtime = runpy.run_path(_runtime_path)
    except FileNotFoundError as error:
        if error.filename != _runtime_path:
            raise
        raise SystemExit(
            "Shared runtime missing. Restore runtime.py beside integrations.py and retry."
        ) from None
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

LIMIT = 16 * 1024 * 1024
MAX_ITEMS = 128
MAX_ROWS = 1024
MAX_PAGES = 16
LIVE_TIMEOUT = 72
LOCAL_TIMEOUT = 18

# Only these literal labels may cross the boundary. Match complete public
# names (including common runtime spellings), never substrings or free text.
LABELS = """
adobe-for-creativity agent-sdk-dev airtable apple-music asana ashlr-ao ashlr-stack
atlassian atlassian-rovo aws azure browser-use canva chrome-devtools claude-code-setup
claude-md-management cloudflare cloudflare-docs code-review code-simplifier coderabbit
codex-apps codspeed confluence context7 datadog deepwiki docker dropbox exa feature-dev figma
filesystem firecrawl freefall noca skydive frontend-design fullstory game-studio git github gitlab gmail
google-calendar google-contacts google-docs google-drive google-maps google-sheets
google-slides google-workspace higgsfield hookify hubspot huggingface jira lexicon linear
linkedin locus measurably microsoft-sharepoint microsoft-teams miro mongodb neon netlify
nextjs-devtools notion openai-docs outlook outlook-calendar outlook-email pagerduty
phantom phantom-review phantom-secrets playwright plugin-dev postgres posthog
pr-review-toolkit prisma puppeteer pyright-lsp ralph-loop redis rust-analyzer-lsp
salesforce security-guidance sentry sequential-thinking shopify skill-creator slack
snowflake-cortex-code sqlite stripe supabase superpowers tavily terraform todoist trello
twilio typescript-lsp vercel vscode webflow zapier zoom
""".split()
ALIASES = {label: label for label in LABELS}
ALIASES.update(
    {
        "gcal": "google-calendar",
        "googlemail": "gmail",
        "google-mail": "gmail",
        "gdrive": "google-drive",
        "hugging-face": "huggingface",
        "postgresql": "postgres",
        "openai-developer-docs": "openai-docs",
        "openaideveloperdocs": "openai-docs",
        "post-hog": "posthog",
        "chrome-dev-tools": "chrome-devtools",
        "teams": "microsoft-teams",
        "sharepoint": "microsoft-sharepoint",
        "ashlr-locus": "locus",
        "ashlr-lexicon": "lexicon",
        "ashlr-phantom": "phantom",
        "locus-mcp": "locus",
        "phantom-secrets-mcp": "phantom-secrets",
        "lexicon-mcp": "lexicon",
    }
)
ALIASES.update(
    (name.replace("-", ""), name)
    for name in LABELS
    if name.startswith(("google-", "microsoft-"))
)
NORMALIZE = str.maketrans(" _ABCDEFGHIJKLMNOPQRSTUVWXYZ", "--abcdefghijklmnopqrstuvwxyz")
# Normalization preserves length, so longer names cannot match any alias.
MAX_LABEL_LENGTH = min(128, max(map(len, ALIASES)))
PYTHON = {
    "anthropic": "anthropic",
    "claude_agent_sdk": "claude-agent",
    "google_genai": "gemini",
    "mcp": "mcp",
    "ollama": "ollama",
    "openai": "openai",
    "openai_agents": "openai-agents",
    "xai_sdk": "xai",
}


def python_spellings(name):
    parts = name.split("_")
    variants = [parts[0]]
    for part in parts[1:]:
        variants = [
            variant + separator + part
            for variant in variants
            for separator in ("-", "_")
        ]
    return tuple(variants)


# SDK names may use hyphens or underscores after the first component.
PYTHON_PREFIXES = {}
for name in PYTHON:
    first = name.partition("_")[0]
    PYTHON_PREFIXES[first] = PYTHON_PREFIXES.get(first, ()) + tuple(
        spelling + "-" for spelling in python_spellings(name)
    )

NODE = {
    "@anthropic-ai/sdk": "anthropic",
    "@anthropic-ai/claude-agent-sdk": "claude-agent",
    "@google/genai": "gemini",
    "@modelcontextprotocol/sdk": "mcp",
    "ollama": "ollama",
    "openai": "openai",
    "@openai/agents": "openai-agents",
    "@openai/codex-sdk": "codex",
    "ai": "vercel-ai",
}


class MethodFailed(Exception):
    state = "failed"


class Unsupported(MethodFailed):
    state = "unsupported"


def require(value):
    if not value:
        raise ValueError()


def decode(raw):
    def integer(value):
        require(len(value) <= 32)
        return int(value)

    def invalid():
        raise ValueError()

    return decode_object(raw, LIMIT, invalid, empty=True, parse_int=integer, object_only=False)


def label(name):
    if not isinstance(name, str) or not name.isascii() or len(name) > MAX_LABEL_LENGTH:
        return None
    return ALIASES.get(name) or ALIASES.get(name.translate(NORMALIZE))


def item(key, *, enabled=None, reachable=None, callable=None, auth="unknown", tools=None):
    require(all(v is None or type(v) is bool for v in (enabled, reachable, callable)))
    require(tools is None or type(tools) is int and 0 <= tools <= 65535)
    return dict(
        id=key, enabled=enabled, reachable=reachable, callable=callable, auth=auth, tools=tools
    )


def source(state):
    return dict(state=state, items=[], other=0)


def merge(known, record):
    if not record or not record["id"]:
        return 1
    current = known.setdefault(record["id"], record)
    if current is not record:
        # Multiple scopes may disagree. Never mix positive evidence from
        # distinct installations to invent a single working connection.
        for field, value in record.items():
            if current[field] != value:
                current[field] = "unknown" if field == "auth" else None
    return 0


def finish(known, other):
    require(len(known) <= MAX_ITEMS)
    return dict(state="ok", items=[known[key] for key in sorted(known)], other=other)


def collect(rows, project):
    require(isinstance(rows, list) and len(rows) <= MAX_ROWS)
    known, other = {}, 0
    for row in rows:
        require(isinstance(row, dict))
        other += merge(known, project(row))
    return finish(known, other)


def app(row):
    app_id = row.get("id")
    if not isinstance(app_id, str):
        return None
    runtime = row.get("runtimeName")
    key = label(app_id)
    name = label(runtime) if runtime and runtime != app_id else None
    if key is None and name is None:
        return None
    enabled = row["enabled"]
    require(type(enabled) is bool)
    can_call = row["callable"]
    require(type(can_call) is bool and (enabled or not can_call))
    if name and key and key != name:
        return None
    return item(key or name, enabled=enabled, callable=can_call)


def mcp(row):
    require(isinstance(row, dict))
    key = label(row.get("name"))
    if key is None:
        return None
    tools_error = row.get("toolsError")
    tools = row.get("tools") if tools_error is None else None
    require(tools_error is not None or isinstance(tools, dict))
    state = row.get("runtimeStatus")
    # OAuth or bearer-token presence alone does not attest to a valid login.
    auth = "signed_out" if row.get("authStatus") == "notLoggedIn" else "unknown"
    reachable = {"connected": True, "failed": False}.get(state) if isinstance(state, str) else None
    # The tool list may be cached, including while offline.
    tools = len(tools) if tools_error is None else None
    return item(
        key,
        enabled=False if state == "disabled" else None,
        reachable=reachable,
        auth=auth,
        tools=tools,
    )


def plugin(name, row):
    key = label(name)
    if key is None:
        return None
    enabled = row.get("enabled")
    require(type(enabled) is bool)
    return item(key, enabled=enabled)


def claude_plugins(raw):
    rows = decode(raw)
    require(isinstance(rows, list) and len(rows) <= MAX_ROWS)
    known, other = {}, 0
    for row in rows:
        require(isinstance(row, dict))
        name = row.get("id")
        if not isinstance(name, str):
            other += 1
            continue
        # A Claude Code without any plugin lists its own parts too.
        if name.endswith("@builtin"):
            continue
        # A longer prefix cannot match a public label.
        end = name.find("@", 0, MAX_LABEL_LENGTH + 1)
        other += merge(known, plugin(name[:end] if end >= 0 else name, row))
    return finish(known, other)


def codex_plugins(result):
    require(result.get("marketplaceLoadErrors") in (None, []))
    markets = result["marketplaces"]
    require(isinstance(markets, list) and len(markets) <= MAX_ROWS)
    total = 0
    for market in markets:
        plugins = market["plugins"]
        require(isinstance(plugins, list))
        total += len(plugins)
        require(total <= MAX_ROWS)
    def project(row):
        require(row["installed"] is True)
        return plugin(row.get("name"), row)

    if len(markets) <= 1:
        return collect(markets[0]["plugins"] if markets else [], project)

    known, other = {}, 0
    for market in markets:
        for row in market["plugins"]:
            require(isinstance(row, dict))
            other += merge(known, project(row))
    return finish(known, other)


def sdks(labels):
    return dict(state="ok", items=[item(name) for name in sorted(set(labels))], other=0)


def real_entry(path, check):
    try:
        info = os.stat(path, follow_symlinks=False)
        # Windows reparse points can still have directory or regular file mode.
        if getattr(info, "st_reparse_tag", 0):
            return False
    except (FileNotFoundError, NotADirectoryError):
        return False
    return check(info.st_mode)


def real_directory(path):
    return real_entry(path, stat.S_ISDIR)


def real_file(path):
    return real_entry(path, stat.S_ISREG)


def isolated_user_site():
    override = os.environ.pop("PYTHONUSERBASE", None)
    user_base, user_site = site.USER_BASE, site.USER_SITE
    site.USER_BASE = site.USER_SITE = None
    try:
        return site.getusersitepackages()
    finally:
        site.USER_BASE, site.USER_SITE = user_base, user_site
        if override is not None:
            os.environ["PYTHONUSERBASE"] = override


def python_sdks(deadline=None):
    # -S skips site initialization. Resolve the interpreter's own standard
    # locations without adding them to sys.path, processing .pth or importing SDKs.
    roots = set()
    for root in (
        sysconfig.get_path("purelib"),
        sysconfig.get_path("platlib"),
        isolated_user_site(),
        *(site.getsitepackages() or ()), 
    ):
        root = Path(root or "")
        if root.is_absolute():
            # Keep ".." intact in case it follows a symlink.
            roots.add(str(root))

    def scan(root):
        if deadline is not None:
            require(time.monotonic() < deadline)
        try:
            entries = os.scandir(root)
        except FileNotFoundError:
            return
        with entries:
            for entry in entries:
                if deadline is not None:
                    require(time.monotonic() < deadline)
                if entry.name[-10:].lower() != ".dist-info":
                    continue
                lower = entry.name.lower()
                separator = lower.find("-")
                underscore = lower.find("_")
                if 0 <= underscore < separator:
                    separator = underscore
                for prefix in PYTHON_PREFIXES.get(lower[:separator], ()):
                    if lower.startswith(prefix) and lower[len(prefix)] in "0123456789":
                        break
                else:
                    continue
                # Each prefix is a known SDK spelling followed by a hyphen and a digit.
                version = re.search(r"-[0-9]", lower)
                name = lower[:version.start()].replace("-", "_")
                sdk = PYTHON[name]
                with suppress(FileNotFoundError, NotADirectoryError):
                    if (
                        real_directory(entry.path)
                        if WINDOWS
                        else entry.is_dir(follow_symlinks=False)
                    ):
                        yield sdk

    def site_directory(mode):
        if stat.S_ISREG(mode):
            raise NotADirectoryError()
        return stat.S_ISDIR(mode)

    return sdks(
        label
        for root in roots
        if (real_entry(root, site_directory) if WINDOWS else not os.path.islink(root))
        for label in scan(root)
    )


def absolute(entry):
    # Before Python 3.13, Windows isabs accepted \bin on the current drive.
    return os.path.isabs(entry) and (not WINDOWS or Path(entry).is_absolute())


def search_path():
    path = os.environ.get("PATH")
    entries = dict.fromkeys(path.split(os.pathsep)) if path is not None else ()
    filtered = os.pathsep.join(filter(absolute, entries))
    return filtered or os.pathsep.join(filter(absolute, os.defpath.split(os.pathsep)))


def executable(name, path=None):
    path = shutil.which(
        name + (".exe" if WINDOWS else ""), path=search_path() if path is None else path
    )
    if path and absolute(path):
        if WINDOWS:
            path = os.path.realpath(path)
            return path if path.lower().endswith(".exe") else None
        return path
    return None


def node_sdks(path=None):
    binary = executable("node", path)
    if not binary:
        return source("missing")
    # Never run npm, evaluate package.json or crawl a project tree.
    if WINDOWS:
        roots = {Path(binary).parent}
        appdata = Path(os.environ.get("APPDATA", ""))
        if appdata.is_absolute() and real_directory(appdata):
            roots.add(appdata / "npm")
    else:
        roots = {Path(node).parent.parent / "lib" for node in (binary, os.path.realpath(binary))}
    dirs = (root / "node_modules" for root in roots)
    scope_directory = cache(real_directory)

    return sdks(
        label
        for directory in dirs
        if real_directory(directory.parent) and real_directory(directory)
        for package, label in NODE.items()
        if ("/" not in package or scope_directory((directory / package).parent))
        and real_directory(directory / package)
        and real_file(directory / package / "package.json")
    )


def server(child, found):
    budget, index = LIMIT, 0

    def send(method, **extra):
        require(budget > 0)
        child.stdin.write(json.dumps(dict(method=method, **extra)).encode() + b"\n")
        child.stdin.flush()

    def request(method, params):
        nonlocal budget, index
        index += 1
        send(method, id=index, params=params)
        for _ in range(128):
            raw = child.stdout.readline(budget)
            budget -= len(raw)
            require(budget >= 0 and raw.endswith(b"\n"))
            frame = decode(raw)
            require(isinstance(frame, dict))
            if "id" not in frame and isinstance(frame.get("method"), str):
                require(budget > 0)
                # Release both copies of the notification before the next read.
                del raw, frame
                continue
            require(type(frame.get("id")) is int and frame["id"] == index)
            require("method" not in frame)
            result = frame.get("result")
            if isinstance(result, dict) and "error" not in frame:
                return result
            error = frame.get("error")
            if isinstance(error, dict) and "result" not in frame and error.get("code") == -32601:
                raise Unsupported()
            raise MethodFailed()
        raise ValueError()

    client = dict(name="spool", title="Spool", version="1")
    request("initialize", {"clientInfo": client})
    send("initialized")
    # Request only installed snapshots. The marketplace listing command can
    # scan remote catalogs even without its option to display available entries.
    for key, method, params, project in (
        ("codex_apps", "app/installed", {"forceRefresh": True}, lambda r: collect(r["apps"], app)),
        ("codex_plugins", "plugin/installed", {}, codex_plugins),
    ):
        try:
            result = request(method, params)
        except MethodFailed as error:
            found[key] = source(error.state)
        else:
            try:
                found[key] = project(result)
            except (KeyError, TypeError, ValueError):
                found[key] = source("failed")
            del result

    params = dict(detail="toolsAndAuthOnly", limit=160)
    known, other, total, seen = {}, 0, 0, set()
    for _ in range(MAX_PAGES):
        try:
            page = request("mcpServerStatus/list", params)
        except MethodFailed as error:
            found["codex_mcp"] = source(error.state)
            return
        require(isinstance(page["data"], list) and len(page["data"]) <= params["limit"])
        total += len(page["data"])
        require(total <= MAX_ROWS)
        cursor = page["nextCursor"]
        if cursor is not None:
            # Each earlier page supplied one distinct cursor.
            if not budget or len(seen) + 1 == MAX_PAGES:
                break
            require(isinstance(cursor, str) and 0 < len(cursor) <= 4096 and cursor not in seen)
        # One bad row fails the whole listing, so check before asking for more.
        for row in page["data"]:
            other += merge(known, mcp(row))
        if cursor is None:
            found["codex_mcp"] = finish(known, other)
            return
        seen.add(cursor)
        params["cursor"] = cursor
        # The last row can retain tool schemas even after the page is gone.
        page = row = None
    raise ValueError()


def run_cli(command, cwd, env, deadline, found=None):
    require(time.monotonic() < deadline)
    child = subprocess.Popen(
        command,
        cwd=cwd,
        env=env,
        start_new_session=not WINDOWS,
        stdin=subprocess.PIPE if found is not None else subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )

    def read():
        # The reader closes the pipes. Closing from another thread can hang
        # behind an inherited descriptor even when the direct child exits.
        with child.stdout:
            if found is not None:
                with child.stdin:
                    return server(child, found)
            # Buffered reads reserve the requested size even for short help text.
            output, budget = bytearray(), LIMIT
            while True:
                raw = child.stdout.read(min(64 * 1024, budget + 1))
                if not raw:
                    break
                budget -= len(raw)
                require(budget >= 0)
                output.extend(raw)
            require(exited.result(timeout=1) == 0)
            return bytes(output)

    def kill():
        with suppress(OSError):
            if not WINDOWS:
                os.killpg(child.pid, signal.SIGKILL)
            elif not exited.done():
                child.kill()

    exited = background(child.wait)
    job = background(read)
    try:
        # A helper can hold the output open after its CLI has answered and exited.
        wait([job, exited], timeout=max(0, deadline - time.monotonic()), return_when=FIRST_COMPLETED)
        if exited.done() and not job.done():
            kill()
        return job.result(timeout=max(0, deadline - time.monotonic()))
    finally:
        if job.done() and job.exception() is None and not exited.done():
            with suppress(FutureTimeout):
                exited.result(timeout=0.5)
        # Helpers can outlive a CLI that has answered and exited cleanly.
        kill()
        exited.result(timeout=1)
        wait([job], timeout=0.25)


def scan(cli, binary, keys, deadline, path=None):
    rpc = cli == "codex"
    found, fallback = {}, "failed"
    try:
        # Background services may start without HOME; use the account's own.
        home = os.environ.get("HOME")
        if home is None:
            home = os.path.expanduser("~")
        if not home or not Path(home).is_absolute():
            if WINDOWS:
                home = os.environ.get("USERPROFILE")
            else:
                import pwd

                home = pwd.getpwuid(os.getuid()).pw_dir
            require(home and Path(home).is_absolute())
        # Relative or empty entries resolve against the scratch directory below.
        env = {"HOME": home, "PATH": search_path() if path is None else path}
        if WINDOWS:
            env.update(USERPROFILE=home, SYSTEMROOT=os.environ["SYSTEMROOT"])
            require(Path(env["SYSTEMROOT"]).is_absolute())

        def run(command, **extra):
            # Files left by one command must not affect the next.
            with tempfile.TemporaryDirectory(prefix="spool-integrations-") as cwd:
                cwd = os.path.abspath(cwd)
                child_env = dict(env, TMPDIR=cwd, TEMP=cwd, TMP=cwd)
                return run_cli(command, cwd, child_env, deadline, **extra)

        # Older CLIs can mistake an unknown subcommand for a prompt.
        # Nothing reads the help again, so free it before the next reply.
        command = rb"app-server" if rpc else rb"plugin(?:\|plugins)?"
        if not re.search(rb"(?m)^[ \t]+" + command + rb"(?=\s|$)", run([binary, "--help"])):
            raise Unsupported()
        if rpc:
            run([binary, "app-server"], found=found)
        else:
            cmd = [binary, "plugin", "list"]
            try:
                raw = run([*cmd, "--json"])
            except (OSError, FutureTimeout):
                raise
            except Exception:
                # Only a failure needs the option list, to tell a CLI without
                # --json from a broken one. Each start of the CLI is the slow step.
                help_text = run([*cmd, "--help"])
                if not re.search(
                    rb"(?m)^[ \t]+(?:-[a-zA-Z][, \t]+)?--json(?:[ \t,]|\r?$)", help_text
                ):
                    raise Unsupported()
                raise
            found[keys[0]] = claude_plugins(raw)
    except Unsupported:
        fallback = "unsupported"
    except FileNotFoundError:
        fallback = "missing"
    except Exception:
        # Never send a provider's error, stderr or paths across this boundary.
        pass
    return {key: found.get(key, source(fallback)) for key in keys}


def inventory(refresh):
    deadline = time.monotonic() + (LIVE_TIMEOUT if refresh else LOCAL_TIMEOUT)
    path = search_path()

    def probe(cli, keys):
        binary = executable(cli, path)
        if refresh and binary:
            return scan(cli, binary, keys, deadline, path)
        return {key: source("offline" if binary else "missing") for key in keys}

    sources = {}
    jobs = {
        ("python_sdks",): background(lambda: {"python_sdks": python_sdks(deadline)}),
        ("node_sdks",): background(lambda: {"node_sdks": node_sdks(path)}),
    }
    for cli, keys in (
        ("codex", ("codex_apps", "codex_plugins", "codex_mcp")),
        ("claude", ("claude_plugins",)),
    ):
        jobs[keys] = background(probe, cli, keys)

    wait(jobs.values(), timeout=max(0, deadline - time.monotonic()) + 2)
    for keys, job in jobs.items():
        try:
            sources.update(job.result(timeout=0))
        except Exception:
            sources.update({key: source("failed") for key in keys})
    return dict(version=1, observed_at=int(time.time()), refresh=refresh, sources=sources)


def main(args):
    def fail(status, message):
        # print(file=None) would send diagnostics to stdout.
        if sys.stderr is not None:
            with suppress(OSError, ValueError):
                print(message, file=sys.stderr)
        return status

    if args not in ([], ["--refresh"]):
        return fail(
            2,
            "Unknown arguments. Run python3 -I -S integrations.py to check local SDKs only. "
            "Add --refresh to also ask local CLIs for metadata.",
        )

    def write_error():
        return fail(
            1,
            "Could not write the integration inventory. "
            "Redirect stdout to a writable file and retry.",
        )

    try:
        require(sys.stdout is not None and not getattr(sys.stdout, "closed", False))
        writable = getattr(sys.stdout, "writable", None)
        require(writable is None or writable())
    except Exception:
        return write_error()
    try:
        result = json.dumps(inventory(bool(args)), separators=(",", ":"), sort_keys=True)
    except Exception:
        hint = (
            "Retry without --refresh to check local SDKs only."
            if args
            else "From the adapters directory, run python3 -I -S integrations.py "
            "to retry the local SDK check in isolated mode."
        )
        return fail(1, "Integration inventory unavailable. " + hint)
    try:
        result += "\n"
        require(sys.stdout.write(result) == len(result))
        sys.stdout.flush()
        return 0
    except Exception:
        return write_error()


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
