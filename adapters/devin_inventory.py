#!/usr/bin/env python3
"""Read Devin CLI account capabilities and model cost tiers, never prompts.

    python3 -I -S devin_inventory.py

Only the current, signed-in CLI is consulted. Team names, memberships, email
addresses, raw CLI output, and descriptions never enter the returned data.
"""

import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time


if not globals().get("READY"):
    import runpy

    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

LIMIT = 8 * 1024 * 1024
DETACHED_PROCESS = getattr(subprocess, "DETACHED_PROCESS", 0x00000008)
NAME = re.compile(r"(?!.*\.\.)[a-z0-9][a-z0-9._-]{0,126}")
PRICE = {"Free": "free", "Low cost": "low", "Med cost": "medium", "High cost": "high"}
PLANS = {"max", "pro", "free", "teams", "team", "enterprise", "trial"}
INCLUDED_PLANS = {"max", "pro", "team", "teams"}
SWE = re.compile(r"swe-([0-9]{1,3})(?:-([0-9]{1,3}))?((?:-flash)?(?:-(?:low|medium|high|xhigh|max))?)")
SWE_FAMILY = re.compile(r"swe(?:-flash)?(?:-(?:low|medium|high|xhigh|max))?")


class MissingCLI(ValueError):
    pass


class MissingEnvironment(ValueError):
    pass


class UnusableCatalog(ValueError):
    pass


class FailedCommand(ValueError):
    pass


def require(ok, message="Devin inventory unavailable"):
    if not ok:
        raise ValueError(message)


def unique(pairs):
    return unique_pairs(pairs, lambda: require(False))


def parse_plan(text):
    plain = re.sub(
        r"(?:\x1b\[|\x9b)[0-?]*[ -/]*[@-~]|(?:\x1b\]|\x9d)[^\x07\x1b\x9c]*(?:\x07|\x1b\\|\x9c|(?=\x1b)|$)|(?:\x1b[P^X_]|[\x90\x98\x9e\x9f])[^\x1b\x9c]*(?:\x1b\\|\x9c|(?=\x1b)|$)|\x1b[ -/]*[@-~]",
        "",
        text,
    )
    if not all(char.isprintable() or char in "\t\r\n" for char in plain):
        return "unknown"
    lines = re.split(r"\r\n?|\n", plain)
    # A cached plan name can remain in an expired or signed-out status.
    # Count malformed and duplicate Plan lines as conflicting evidence too.
    plan, positive, identity = None, False, None
    for line in lines:
        head = line.lstrip(" \t✓✔").casefold()
        if head.startswith("login"):
            if re.match(r"login[ \t]*:", head) and not re.fullmatch(
                r"login[ \t]*:[ \t]*(?:yes|true)[ \t]*", head, re.ASCII
            ):
                return "unknown"
            continue
        if head.startswith(("authenticated", "authentication")):
            if re.match(r"authenticat(?:ed|ion)[ \t]*:", head) and not re.fullmatch(
                r"authenticat(?:ed|ion)[ \t]*:[ \t]*(?:yes|true)[ \t]*", head, re.ASCII
            ):
                return "unknown"
            continue
        if not (
            head.startswith(("plan", "signed in", "logged in"))
            or (head.startswith("status:") and ("signed in" in head or "logged in" in head))
        ):
            continue
        match = re.match(
            r"([ \t✓✔]*plan[ \t]*:)|([ \t✓✔]*plan\b(?![ \t]*:))|"
            r"[ \t✓✔]*(?:status:[ \t✓✔]*)?(?:signed|logged) in\b(.*)",
            line,
            re.I,
        )
        if not match:
            continue
        if match[1]:
            found = line.lstrip(" \t✓✔")[5:].strip().lower()
            if plan is not None or found not in PLANS:
                return "unknown"
            plan = found
        elif match[2]:
            return "unknown"
        else:
            rest = match[3].strip()
            if not re.fullmatch(
                r"(?:as[ \t]+.+|:[ \t]*(?:yes|true))?", rest, re.I | re.ASCII
            ):
                return "unknown"
            positive = True
            if rest[:2].casefold() == "as":
                name = rest[2:].lstrip(" \t")
                if identity is not None and name != identity:
                    return "unknown"
                identity = name
    if plan is None or not positive:
        return "unknown"
    if re.search(
        r"\b(?:(?:not(?:[ \t\r\n]+currently)?|no[ \t\r\n]+longer)[ \t\r\n]+"
        r"(?:authenticated|(?:signed|logged)[ \t\r\n]+in)|unauthenticated|"
        r"(?:authenticated|(?:signed|logged)[ \t\r\n]+in)[ \t\r\n]*:[ \t\r\n]*(?:no|false)|"
        r"(?:signed|logged)[ \t\r\n]+out|(?:authentication|login)(?:[ \t\r\n]+failed|"
        r"[ \t\r\n]*:[ \t\r\n]*(?:failed|no|false))|expired)\b",
        plain,
        re.I,
    ):
        return "unknown"
    return plan


def included(plan, uid, tier):
    # Paid priority and ultrafast variants can share the same family.
    # Require the plan, literal UID and the CLI's *current* cost tier.
    return plan in INCLUDED_PLANS and tier == "free" and bool(SWE.fullmatch(uid))


class Projection(dict):
    pass


def project(raw, plan):
    def field(obj, key, kind):
        value = obj.get(key) if isinstance(obj, dict) else None
        require(isinstance(value, kind))
        return value

    keys = ("families", "slug", "variants", "model_uid", "cost_tier")

    def project_object(pairs):
        obj = unique(pairs)
        return {key: obj[key] for key in keys if key in obj}

    families = field(json.loads(raw, object_pairs_hook=project_object), "families", list)
    require(0 < len(families) <= 256)
    rows, seen, ids, hidden = [], set(), set(), 0
    free = {}
    for f in families:
        name, models = field(f, "slug", str), field(f, "variants", list)
        require(len(models) <= 8192 and name not in seen)
        seen.add(name)
        visible = NAME.fullmatch(name)
        tiers = {}
        for item in models:
            uid = field(item, "model_uid", str)
            if NAME.fullmatch(uid):
                # Even a hidden family must not mask a conflicting paid variant.
                require(uid not in ids and len(ids) < 8192)
                ids.add(uid)
                if visible:
                    cost = item.get("cost_tier")
                    price = PRICE.get(cost, "unknown") if isinstance(cost, str) else "unknown"
                    tiers.setdefault(price, []).append(uid)
                    if price == "free":
                        free[uid] = name
                    continue
            require(hidden < 8192)
            hidden += 1
        if tiers:
            rows.append({"id": name, "tiers": tiers})
    require(rows)
    report = Projection(
        version=1, observed_at=int(time.time()), plan=plan, families=rows, other=hidden
    )
    report._free = free
    return report


def preview_uid(uid):
    # Moving aliases and special SWE variants do not belong in this opt-in.
    return bool(
        NAME.fullmatch(uid)
        and not re.match(r"swe(?:$|[._-])", uid)
        and not re.search(
            r"(?:^|[._-])(?:default|auto|latest)(?:[._-](?:low|medium|high|xhigh|max))?$", uid
        )
    )


def eligible(report, uid, preview):
    if not isinstance(report, dict) or report.get("plan") not in INCLUDED_PLANS or not (
        SWE.fullmatch(uid) if preview is None else uid == preview and preview_uid(uid)
    ):
        return False
    free = getattr(report, "_free", None)
    if free is not None:
        family = free.get(uid)
    else:
        family = None
        families = report.get("families")
        if not isinstance(families, list):
            return False
        for entry in families:
            tiers = entry.get("tiers") if isinstance(entry, dict) else None
            if not isinstance(tiers, dict):
                return False
            for tier, names in tiers.items():
                if not isinstance(names, list):
                    return False
                for name in names:
                    if name == uid:
                        if tier != "free" or family is not None:
                            return False
                        family = entry.get("id")
                        if not isinstance(family, str) or not NAME.fullmatch(family):
                            return False
    return family is not None and (preview is None or not re.match(r"swe(?:$|[._-])", family))


def inventory(included_only=False):
    def env_path(*names):
        for name in names:
            value = os.getenv(name)
            if value and Path(value).is_absolute():
                return value
        raise MissingEnvironment(
            f"{names[0]} must be set to an absolute path; set {names[0]} and try again"
        )

    home = env_path("USERPROFILE", "HOME") if os.name == "nt" else env_path("HOME")
    entries = [
        entry
        for entry in dict.fromkeys(os.getenv("PATH", os.defpath).split(os.pathsep))
        if entry and Path(entry).is_absolute()
    ]
    env = {"HOME": home, "LC_ALL": "en_US.UTF-8", "NO_COLOR": "1"}
    if os.name == "nt":
        env.update(USERPROFILE=home, SYSTEMROOT=env_path("SYSTEMROOT"))
    else:
        if os.pathsep not in home:
            entries.append(str(Path(home) / ".local/bin"))
        entries.extend(("/opt/homebrew/bin", "/usr/local/bin"))
    entries = list(dict.fromkeys(entries))
    env["PATH"] = os.pathsep.join(entries)
    # On Windows which() searches the current directory for a bare name, so give it full paths.
    name = "devin.exe" if os.name == "nt" else "devin"
    found = (shutil.which(os.path.join(entry, name)) for entry in entries)
    binary = next(filter(None, found), None)
    if not binary:
        raise MissingCLI("Devin CLI not found; install it or add it to PATH and try again")
    require(Path(binary).is_absolute() and (os.name != "nt" or binary.lower().endswith(".exe")))
    detached = (
        {"creationflags": DETACHED_PROCESS}
        if os.name == "nt"
        else {"start_new_session": True}
    )

    def temporary(create, **options):
        try:
            return create(**options)
        except OSError as err:
            raise FailedCommand(
                "Could not create temporary storage for Devin output; "
                "check the temporary directory and free disk space and try again"
            ) from err

    deadline = time.monotonic() + 20

    def read(tmp):

        def call(*args, stderr=False):
            command = f"`devin {' '.join(args[:2])}`"
            with temporary(tempfile.TemporaryFile, dir=tmp) as f:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise TimeoutError("Devin inventory deadline exceeded")
                try:
                    result = subprocess.run(
                        [binary, *args],
                        cwd=tmp,
                        env=env,
                        stdin=subprocess.DEVNULL,
                        stdout=f,
                        stderr=subprocess.STDOUT if stderr else subprocess.DEVNULL,
                        timeout=remaining,
                        **detached
                    )
                except subprocess.TimeoutExpired as err:
                    raise TimeoutError("Devin inventory deadline exceeded") from err
                except TimeoutError:
                    raise
                except OSError as err:
                    raise FailedCommand(
                        "Could not start the Devin CLI; "
                        "check that it is installed and executable and try again"
                    ) from err
                if os.name == "posix" and result.returncode < 0:
                    raise FailedCommand(f"{command} was terminated by signal {-result.returncode}")
                # An old version can end its help with an error. That is no reason to stop.
                if result.returncode != 0 and args != ("--help",):
                    raise FailedCommand(
                        f"{command} failed with exit status {result.returncode}; "
                        "check the sign-in and connection and try again"
                    )

                def check_size(size):
                    if 0 < size <= LIMIT:
                        return
                    if stderr:
                        reason = "produced no output" if not size else "produced too much output"
                        raise FailedCommand(
                            f"{command} {reason}; "
                            "check the Devin CLI installation and try again"
                        )
                    require(False)

                # A child can append after the size check, so keep the read bounded.
                try:
                    check_size(f.seek(0, os.SEEK_END))
                    f.seek(0)
                    raw = f.read(LIMIT + 1)
                except TimeoutError:
                    raise
                except OSError as err:
                    raise FailedCommand(
                        f"Could not read output from {command}. "
                        "Check the temporary directory and try again"
                    ) from err
                check_size(len(raw))
                return raw

        modern = b"--process-model" in call("--help", stderr=True)
        mode = ["--process-model", "in-process"] if modern else []
        plan = parse_plan(
            call("auth", "status", *mode, stderr=True).decode("utf-8", "replace")
        )
        # No catalog can make another plan eligible, so do not fetch one.
        require(
            not included_only or plan in INCLUDED_PLANS,
            "Devin could not confirm an included plan; "
            "sign in with a Pro, Max, or Team plan and try again",
        )
        try:
            catalog = call("models", "list", "--format", "json", *mode).decode("utf-8")
            report = project(catalog, plan)
        except FailedCommand:
            raise
        except (ValueError, RecursionError) as err:
            raise UnusableCatalog(
                "Devin returned an unusable model catalog; "
                "update the Devin CLI and try again"
            ) from err
        return report, modern

    directory = temporary(tempfile.TemporaryDirectory, prefix="spool-devin-")
    try:
        return read(directory.name)
    finally:
        try:
            directory.cleanup()
        except OSError:
            # A file the CLI left open must not cost the answer already read.
            shutil.rmtree(directory.name, ignore_errors=True)


def newest(report, name):
    """The newest model of a family that Devin lists as free. A name without a version is one, such as swe-high."""
    if not SWE_FAMILY.fullmatch(name):
        return name
    suffix = name[3:]
    latest = getattr(report, "_latest", None)
    free = getattr(report, "_free", None)
    if latest is None and free is not None:
        latest = {}
        for uid in free:
            match = (
                SWE.fullmatch(uid)
                if uid.startswith("swe-") and len(uid) > 4 and uid[4] in "0123456789"
                else None
            )
            if match:
                key = (int(match[1]), int(match[2] or 0))
                if match[3] not in latest or key > latest[match[3]][0]:
                    latest[match[3]] = (key, uid)
        report._latest = latest
    if latest is not None:
        best = latest.get(suffix)
        return best[1] if best else name
    families = report.get("families") if isinstance(report, dict) else None
    if not isinstance(families, list):
        return name
    free = (uid for family in families for uid in family["tiers"].get("free", []))
    candidates = (
        uid
        for uid in free
        if uid.startswith("swe-")
        and uid.endswith(suffix)
        and uid[-len(suffix) - 1] in "0123456789"
    )
    swe = filter(None, map(SWE.fullmatch, candidates))
    same = (m for m in swe if m[3] == suffix)
    try:
        best = max(same, key=lambda m: (int(m[1]), int(m[2] or 0)), default=None)
    except (AttributeError, KeyError, TypeError):
        return name
    return best[0] if best else name


def permit(uid, preview=None):
    """The model that may be used now, and how this version of the CLI is started."""
    hint = "; run python3 -I -S devin_inventory.py to see available models"
    alias = False
    if preview is None:
        alias = not SWE.fullmatch(uid)
        require(
            not alias or SWE_FAMILY.fullmatch(uid),
            "Devin included mode requires an SWE model or family such as swe-high" + hint,
        )
    else:
        require(
            uid == preview and preview_uid(uid),
            "Devin preview mode requires an exact non-SWE model matching the preview option" + hint,
        )
    report, modern = inventory(included_only=True)
    if alias:
        uid = newest(report, uid)
    require(
        eligible(report, uid, preview),
        "Devin does not list this model as free on this account" + hint,
    )
    return uid, modern


if __name__ == "__main__":
    if sys.argv[1:]:
        sys.exit("Devin inventory takes no arguments; run python3 -I -S devin_inventory.py")
    try:
        print(json.dumps(inventory()[0], separators=(",", ":")))
    except (TimeoutError, subprocess.TimeoutExpired):
        sys.exit("Devin did not answer within 20 seconds; check the connection and try again")
    except (MissingCLI, MissingEnvironment, UnusableCatalog, FailedCommand) as err:
        sys.exit(str(err))
    except Exception:
        sys.exit("Devin inventory unavailable")
