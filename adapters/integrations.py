#!/usr/bin/env python3
"""Inventory public integration labels, without invoking a model or tool.

  python3 -I -S integrations.py                # standard SDK locations only
  python3 -I -S integrations.py --refresh      # also ask local CLIs for metadata

The engine supplies this over stdin, with the shared runtime in front. Never echo provider
diagnostics, argv, arbitrary names, server URLs, credentials or tool schemas.
"""

from concurrent.futures import FIRST_COMPLETED, TimeoutError as FutureTimeout, wait
from contextlib import suppress
from functools import lru_cache
import json
import ntpath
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
import threading
import time



if not globals().get("READY"):
    import runpy
    try:
        _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    except Exception as error:
        if sys.stderr is not None:
            with suppress(OSError, ValueError):
                print(
                    f"Integration inventory unavailable ({type(error).__name__}). "
                    "Restore runtime.py beside integrations.py, then run integrations.py again.",
                    file=sys.stderr,
                    flush=True,
                )
        raise SystemExit(1)
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

LIMIT = 16 * 1024 * 1024
MAX_ITEMS = 128
MAX_ROWS = 1024
MAX_PAGES = 16
LIVE_TIMEOUT = 72
LOCAL_TIMEOUT = 18
running = {}  # Each CLI's kill function maps to its inventory deadline.
launching = threading.Lock()  # Held until a new CLI is in running.
stopped = []  # The deadline of each interrupted inventory.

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
        "microsoftteams": "microsoft-teams",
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
    ("google" + name, "google-" + name)
    for name in "calendar contacts docs drive sheets slides workspace".split()
)
NORMALIZE = str.maketrans(
    " _ABCDEFGHIJKLMNOPQRSTUVWXYZ", "--abcdefghijklmnopqrstuvwxyz"
)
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
    if not isinstance(name, str) or len(name) > 128 or not name.isascii():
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


class Conflict(dict):
    """A record whose rows disagreed. Later rows must not restore what was cleared."""


def has_evidence(record):
    return (
        record["enabled"] is not None
        or record["reachable"] is not None
        or record["callable"] is not None
        or record["auth"] != "unknown"
        or record["tools"] is not None
    )


def merge(known, record):
    if not record or not record["id"]:
        return 1
    key = record["id"]
    if key not in known:
        known[key] = record
    # A row without evidence has nothing to add or clear.
    elif known[key] != record and has_evidence(record):
        if has_evidence(known[key]):
            # Multiple scopes may disagree. Never mix positive evidence from
            # distinct installations to invent a single working connection.
            if not isinstance(known[key], Conflict):
                known[key] = Conflict(known[key])
            for field, value in record.items():
                if known[key][field] != value:
                    known[key][field] = "unknown" if field == "auth" else None
        elif not isinstance(known[key], Conflict):
            known[key] = record
    return 0


def finish(known, other):
    require(len(known) <= MAX_ITEMS)
    return dict(state="ok", items=[known[key] for key in sorted(known)], other=other)


def merge_rows(known, rows, project):
    other = 0
    for row in rows:
        require(isinstance(row, dict))
        other += merge(known, project(row))
        require(len(known) <= MAX_ITEMS)
    return other


def collect(rows, project):
    require(isinstance(rows, list) and len(rows) <= MAX_ROWS)
    known = {}
    return finish(known, merge_rows(known, rows, project))


def app(row):
    require(isinstance(row["id"], str))
    key = label(row["id"])
    name = key if row.get("runtimeName") == row["id"] else label(row.get("runtimeName"))
    if key is None and name is None:
        return None
    require(type(row["enabled"]) is bool and type(row["callable"]) is bool)
    require(row["enabled"] or not row["callable"])
    if name and key and key != name:
        return None
    return item(key or name, enabled=row["enabled"], callable=row["callable"])


def mcp(row):
    require(isinstance(row, dict) and isinstance(row["name"], str))
    key = label(row["name"])
    if key is None:
        return None
    tools_error = row.get("toolsError")
    require(tools_error is None or isinstance(tools_error, str))
    require(tools_error is not None or isinstance(row.get("tools"), dict))
    state = row.get("runtimeStatus")
    # OAuth or bearer-token presence alone does not attest to a valid login.
    auth = "signed_out" if row.get("authStatus") == "notLoggedIn" else "unknown"
    reachable = {"connected": True, "failed": False}.get(state) if isinstance(state, str) else None
    # The tool list may be cached, including while offline.
    tools = len(row["tools"]) if tools_error is None else None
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
    require(type(row.get("enabled")) is bool)
    return item(key, enabled=row["enabled"])


def claude_plugins(raw):
    def project(row):
        require(isinstance(row["id"], str))
        name = row["id"]
        separator = name.find("@", 0, 129)
        return plugin(name if separator < 0 else name[:separator], row)

    return collect(decode(raw), project)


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
        require(isinstance(row["name"], str))
        if row["installed"] is not True:
            require(label(row["name"]) is None)
            return None
        return plugin(row["name"], row)

    if len(markets) <= 1:
        return collect(markets[0]["plugins"] if markets else [], project)
    known, other = {}, 0
    for market in markets:
        other += merge_rows(known, market["plugins"], project)
    return finish(known, other)


def sdks(labels):
    return dict(state="ok", items=[item(name) for name in sorted(set(labels))], other=0)


def real_entry(path, kind):
    try:
        info = os.stat(path, follow_symlinks=False)
        return kind(info.st_mode) and not (
            getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
        )
    except (FileNotFoundError, NotADirectoryError):
        return False


def real_directory(path):
    return real_entry(path, stat.S_ISDIR)


def real_file(path):
    return real_entry(path, stat.S_ISREG)


def python_sdks():
    # -I and -E ignore Python's variables, but site still reads this one.
    if sys.flags.ignore_environment:
        os.environ.pop("PYTHONUSERBASE", None)
        # Without -S, site has already cached the paths it read from it.
        site.USER_BASE = site.USER_SITE = None
    # -S skips site initialization. Resolve the interpreter's own standard
    # locations without adding them to sys.path, processing .pth or importing SDKs.
    roots = {
        Path(root)
        for root in (
            sysconfig.get_path("purelib"),
            sysconfig.get_path("platlib"),
            site.getusersitepackages(),
            *(site.getsitepackages() or ()),
        )
        if root and absolute_entry(root)
    }

    prefixes = {name.split("_")[0] for name in PYTHON}
    width = max(map(len, prefixes))
    extra = {"claude": "sdk", "google": "genai"}
    # Only a version or an SDK's own second word can follow the first word.
    following = (*"0123456789", *{name.split("_")[1] for name in PYTHON if "_" in name})

    found = set()
    markers = set()
    # A linked parent, like a venv's lib64, can name one folder twice.
    for root in {
        root if WINDOWS else os.path.realpath(root): root
        for root in roots
        if (real_directory(root) if WINDOWS else not os.path.islink(root))
    }.values():
        try:
            entries = os.scandir(root)
        except (FileNotFoundError, NotADirectoryError):
            continue
        with entries, suppress(FileNotFoundError, NotADirectoryError):
            for entry in entries:
                if entry.name[-10:].lower() != ".dist-info":
                    continue
                head = entry.name[:width].lower()
                first = head.split("-", 1)[0].split("_", 1)[0].split(".", 1)[0]
                if first not in prefixes:
                    continue
                lower = entry.name.lower()
                # A marker already found elsewhere cannot add another SDK label.
                if lower in markers:
                    continue
                # A shared first word, as in google_cloud_*, is not enough to rewrite a name.
                if first in extra and extra[first] not in lower:
                    continue
                if not lower[len(first):].lstrip("-_.").startswith(following):
                    continue
                name, _, version = re.sub(r"-(?=[0-9])", "\0", lower[:-10], count=1).partition("\0")
                name = "_".join(filter(None, name.replace("-", "_").replace(".", "_").split("_")))
                with suppress(FileNotFoundError, NotADirectoryError):
                    if (
                        name in PYTHON
                        and PYTHON[name] not in found
                        and "0" <= version[:1] <= "9"
                        and (
                            real_directory(entry.path)
                            if WINDOWS
                            else entry.is_dir(follow_symlinks=False)
                        )
                    ):
                        found.add(PYTHON[name])
                        markers.add(lower)
                        # A first word with no SDK left to find needs no more parsing.
                        prefixes = {
                            name.split("_")[0] for name in PYTHON if PYTHON[name] not in found
                        }

    return sdks(found)


def absolute_entry(entry):
    return os.path.isabs(entry) and (
        os.path is not ntpath or bool(os.path.splitdrive(entry)[0])
    )


def search_path():
    path = os.environ.get("PATH")
    entries = dict.fromkeys(path.split(os.pathsep)) if path is not None else ()
    filtered = os.pathsep.join(filter(absolute_entry, entries)) or os.pathsep.join(
        filter(absolute_entry, dict.fromkeys(os.defpath.split(os.pathsep)))
    )
    require(filtered)
    return filtered


def executable(name, path=None):
    if path is None:
        path = search_path()
    if not path:
        return None
    if WINDOWS:
        path = next(filter(None, (
            shutil.which(os.path.join(directory, name + ".exe"), path=path)
            for directory in dict.fromkeys(path.split(os.pathsep)) if absolute_entry(directory)
        )), None)
    else:
        path = shutil.which(name, path=path)
    if path and absolute_entry(path):
        if WINDOWS:
            path = os.path.realpath(path)
            if not path.lower().endswith(".exe"):
                return None
        return path
    return None


def node_sdks(path=None):
    binary = executable("node", path)
    if not binary:
        return source("missing")
    # Never run npm, evaluate package.json or crawl a project tree.
    # Ordered, so the spelling of the binary as found wins over its resolved one.
    roots = dict.fromkeys(Path(path).parent for path in (os.path.realpath(binary), binary))
    if WINDOWS:
        appdata = os.environ.get("APPDATA")
        if appdata and absolute_entry(appdata):
            appdata = Path(appdata)
            if real_directory(appdata):
                roots[appdata / "npm"] = None
    prefix = "node_modules" if WINDOWS else "lib/node_modules"
    dirs = dict.fromkeys((root if WINDOWS else root.parent) / prefix for root in roots)
    scope_directory = lru_cache(maxsize=None)(real_directory)

    # A linked parent can name one folder twice.
    modules = {
        directory if WINDOWS else os.path.realpath(directory): directory
        for directory in dirs
        if real_directory(directory.parent) and real_directory(directory)
    }.values()

    return sdks(
        label
        for package, label in NODE.items()
        # One folder is enough to report a package.
        if any(
            ("/" not in package or scope_directory((directory / package).parent))
            and real_directory(directory / package)
            and real_file(directory / package / "package.json")
            for directory in modules
        )
    )


def server(child, found):
    budget, index = LIMIT, 0

    def send(method, **extra):
        child.stdin.write(json.dumps(dict(method=method, **extra)).encode() + b"\n")
        child.stdin.flush()

    def request(method, params):
        nonlocal budget, index
        index += 1
        send(method, id=index, params=params)
        # The output budget and the deadline bound this, however many notifications come first.
        while True:
            raw = child.stdout.readline(budget + 1)
            budget -= len(raw)
            require(budget >= 0 and raw.endswith(b"\n"))
            frame = decode(raw)
            require(isinstance(frame, dict))
            if "id" not in frame and isinstance(frame.get("method"), str):
                require("result" not in frame and "error" not in frame)
                continue
            require(type(frame.get("id")) is int and frame["id"] == index)
            require("method" not in frame)
            if "error" in frame:
                require("result" not in frame and isinstance(frame["error"], dict))
                code = frame["error"].get("code")
                require(type(code) is int)
                raise Unsupported() if code == -32601 else MethodFailed()
            if not isinstance(frame.get("result"), dict):
                raise MethodFailed()
            return frame["result"]

    request("initialize", {"clientInfo": dict(name="spool", title="Spool", version="1")})
    send("initialized")
    # Request only installed snapshots. The marketplace listing command can
    # scan remote catalogs even without its option to display available entries.
    for key, method, params, project in (
        ("codex_apps", "app/installed", {"forceRefresh": False}, lambda r: collect(r["apps"], app)),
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
        # One bad row fails the whole listing, so check before asking for more.
        other += merge_rows(known, page["data"], mcp)
        cursor = page["nextCursor"]
        if cursor is None:
            found["codex_mcp"] = finish(known, other)
            return
        require(
            isinstance(cursor, str)
            and 0 < len(cursor) <= 4096
            and cursor.isascii()
            and cursor.isprintable()
            and " " not in cursor
            and cursor not in seen
        )
        seen.add(cursor)
        params["cursor"] = cursor
    raise ValueError()


def run_cli(command, cwd, env, deadline, found=None):
    if time.monotonic() >= deadline:
        raise FutureTimeout()
    with launching:
        # An interrupted inventory's threads go on, but must start nothing more.
        if any(entry is deadline for entry in stopped) or time.monotonic() >= deadline:
            raise FutureTimeout()
        child = subprocess.Popen(
            command,
            cwd=cwd,
            env=env,
            start_new_session=not WINDOWS,
            stdin=subprocess.PIPE if found is not None else subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
        )

        def kill():
            with suppress(OSError):
                if not WINDOWS:
                    os.killpg(child.pid, signal.SIGKILL)
                else:
                    child.kill()

        try:
            exited = background(child.wait)
        except BaseException:
            # At the thread limit nothing would watch this CLI or its helpers, so stop them here.
            with child:
                kill()
            raise
        running[kill] = deadline

    def read():
        # The reader closes the pipes. Closing from another thread can hang
        # behind an inherited descriptor even when the direct child exits.
        with child.stdout:
            if found is not None:
                with child.stdin:
                    return server(child, found)
            raw = child.stdout.read(LIMIT + 1)
            require(len(raw) <= LIMIT and exited.result(timeout=1) == 0)
            return raw

    try:
        job = background(read)
    except BaseException:
        # Without a reader, leaving the block closes the pipes.
        with child:
            kill()
        running.pop(kill, None)
        raise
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
        running.pop(kill, None)
        exited.result(timeout=1)
        wait([job], timeout=0.25)


def scan(cli, binary, keys, deadline, path=None):
    rpc = cli == "codex"
    found, fallback = {}, "failed"
    try:
        # Background services may start without HOME; use the account's own.
        home = os.environ.get("HOME")
        if home is None:
            with suppress(OSError):
                home = os.path.expanduser("~")
        if not home or not absolute_entry(home):
            if WINDOWS:
                home = os.environ.get("USERPROFILE")
            else:
                import pwd

                home = pwd.getpwuid(os.getuid()).pw_dir
        require(home and absolute_entry(home))
        # Relative or empty entries resolve against the scratch directory below.
        env = {"HOME": home, "PATH": path if path is not None else search_path()}
        if WINDOWS:
            systemroot = os.environ.get("SYSTEMROOT")
            require(systemroot and absolute_entry(systemroot))
            profile = os.environ.get("USERPROFILE")
            if not profile or not absolute_entry(profile):
                profile = home
            env.update(USERPROFILE=profile, SYSTEMROOT=systemroot)
        # A relative temp setting would put scratch, and so the CLI, inside the current project.
        temps = list(filter(None, map(os.environ.get, ("TMPDIR", "TEMP", "TMP"))))
        shared = os.path.join(env["SYSTEMROOT"], "Temp") if WINDOWS else "/tmp"
        fallbacks = list(dict.fromkeys([home, *filter(absolute_entry, temps), shared]))
        places = [None, *fallbacks]
        if any(not absolute_entry(temp) and os.path.isdir(temp) for temp in temps):
            places = fallbacks
        # With no usable temp directory, Python's default is the current one.
        with suppress(OSError):
            project = os.path.realpath(".")
            # A folder inside the project is only the last resort.
            fallbacks.sort(
                key=lambda place: Path(project) in Path(os.path.realpath(place), "scratch").parents
            )
            # A CLI can also read settings from any folder above its scratch directory.
            if os.path.realpath(tempfile.gettempdir()) == project or any(
                os.path.isdir(temp) and Path(project) in Path(os.path.realpath(temp)).parents
                for temp in temps
            ):
                places = fallbacks
        for place in places:
            with suppress(OSError):
                scratch = tempfile.TemporaryDirectory(prefix="spool-integrations-", dir=place)
                break
        else:
            raise OSError()
        try:
            cwd = scratch.name
            # Scratch files must not land in the shared system temp directory.
            env.update(TMPDIR=cwd, TEMP=cwd, TMP=cwd)
            # Older CLIs can mistake an unknown subcommand for a prompt.
            help_text = run_cli([binary, "--help"], cwd, env, deadline)
            command = rb"app-server" if rpc else rb"(plugin(?:\|plugins)?|plugins)"
            # Commands sit at their section's shallowest indent; wrapped text is deeper.
            for section in re.split(rb"(?m)^(?=\S)", help_text):
                indent = min(re.findall(rb"(?m)^([ \t]+)\S", section), key=len, default=None)
                match = indent and re.search(rb"(?m)^" + indent + command + rb"(?=\s|$)", section)
                if match:
                    break
            if not match:
                raise Unsupported()
            if rpc:
                run_cli([binary, "app-server"], cwd, env, deadline, found)
            else:
                spelling = "plugins" if match.group(1) == b"plugins" else "plugin"
                cmd = [binary, spelling, "list"]
                try:
                    raw = run_cli([*cmd, "--json"], cwd, env, deadline)
                except (OSError, FutureTimeout):
                    raise
                except Exception:
                    # Only a failure needs the option list, to tell a CLI without
                    # --json from a broken one. Each start of the CLI is the slow step.
                    help_text = run_cli([*cmd, "--help"], cwd, env, deadline)
                    if not re.search(
                        rb"(?m)^[ \t]+(?:-[a-zA-Z],[ \t]+)?--json(?:[ \t,]|\r?$)", help_text
                    ):
                        raise Unsupported()
                    raise
                found[keys[0]] = claude_plugins(raw)
        finally:
            with suppress(OSError):
                scratch.cleanup()
    except FutureTimeout:
        fallback = "timed_out"
    except Unsupported:
        fallback = "unsupported"
    except FileNotFoundError:
        if not os.path.exists(binary):
            fallback = "missing"
    except Exception:
        # Never send a provider's error, stderr or paths across this boundary.
        pass
    return {key: found[key] if key in found else source(fallback) for key in keys}


def inventory(refresh):
    deadline = time.monotonic() + (LIVE_TIMEOUT if refresh else LOCAL_TIMEOUT)
    try:
        return gather(refresh, deadline)
    except BaseException:
        # A CLI has its own session, so neither Ctrl-C nor our own exit stops it.
        # The lock waits for a launch under way.
        with launching:
            stopped.append(deadline)
            for kill, owner in list(running.items()):
                if owner is deadline:
                    kill()
        raise


def gather(refresh, deadline):
    try:
        path = search_path()
    except ValueError:
        path = None
    sources = {}
    jobs = {
        ("python_sdks",): background(lambda: {"python_sdks": python_sdks()}),
    }
    if path is not None:
        jobs[("node_sdks",)] = background(lambda: {"node_sdks": node_sdks(path)})
    else:
        sources["node_sdks"] = source("failed")
    for cli, keys in (
        ("codex", ("codex_apps", "codex_plugins", "codex_mcp")),
        ("claude", ("claude_plugins",)),
    ):
        try:
            # An unusable search path fails each CLI without being checked again.
            require(path is not None)
            binary = executable(cli, path)
        except Exception:
            sources.update({key: source("failed") for key in keys})
            continue
        if refresh and binary:
            jobs[keys] = background(scan, cli, binary, keys, deadline, path)
        else:
            sources.update({key: source("offline" if binary else "missing") for key in keys})

    wait(jobs.values(), timeout=max(0, deadline - time.monotonic()) + 2)
    for keys, job in jobs.items():
        try:
            sources.update(job.result(timeout=0))
        except Exception as error:
            state = "timed_out" if isinstance(error, FutureTimeout) else "failed"
            sources.update({key: source(state) for key in keys})
    return dict(version=1, observed_at=int(time.time()), refresh=refresh, sources=sources)


def complain(message):
    # print(file=None) writes to stdout, which carries only the report.
    if sys.stderr is not None:
        try:
            print(message, file=sys.stderr, flush=True)
        except (OSError, ValueError):
            # The exit status still tells the caller. Closing stops a retry at exit.
            with suppress(OSError):
                sys.stderr.close()


def main(args):
    if args not in ([], ["--refresh"]):
        complain("Unknown arguments. Run integrations.py with no arguments or with --refresh.")
        return 2
    interrupted = "Integration inventory interrupted. Run the same command again to get a report."
    try:
        report = json.dumps(inventory(bool(args)), separators=(",", ":"), sort_keys=True)
    except KeyboardInterrupt:
        complain(interrupted)
        return 130
    except Exception as error:
        hint = (
            "Run the same command without --refresh to check local SDKs only."
            if args
            else "Check directory permissions and PATH, then run integrations.py again."
        )
        complain(f"Integration inventory unavailable ({type(error).__name__}). {hint}")
        return 1
    try:
        # A closed stdout is None, and print then drops the report without an error.
        if sys.stdout is None:
            raise OSError()
        # A buffered write can fail as late as exit, so flush while it can be reported.
        print(report, flush=True)
    except (KeyboardInterrupt, OSError, ValueError) as error:
        # Closing drops the unsent text, so exit does not try to write it again.
        with suppress(OSError, AttributeError):
            sys.stdout.close()
        if isinstance(error, KeyboardInterrupt):
            complain(interrupted)
            return 130
        complain(
            "Integration inventory was not written. Check the output pipe or disk, "
            f"then run integrations.py{' --refresh' if args else ''} again."
        )
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
