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
TIMEOUT_MESSAGE = (
    "Devin did not answer within 20 seconds; check the connection and try again"
)
DETACHED_PROCESS = getattr(subprocess, "DETACHED_PROCESS", 0x00000008)
NAME = re.compile(r"(?!.*\.\.)[a-z0-9][a-z0-9._-]{0,126}")
CONTROL = re.compile(r"[\x1b\x9b\x9d\x90\x98\x9e\x9f]")
DROP_WHITESPACE = str.maketrans("", "", "\t\r\n")
STATUS_LINE = re.compile(
    r"(?:\A|(?<=[\r\n]))[ \t✓✔]*(?:plan\b|(?:status:[ \t✓✔]*)?(?:signed|logged) in)[^\r\n]*",
    re.I,
)
SIGN_IN = re.compile(
    r"[ \t✓✔]*(?:status:[ \t✓✔]*)?(?:signed|logged) in(?:[ \t]+as[ \t]+[^ \t]|[ \t]*$)"
)
PRICE = {"Free": "free", "Low cost": "low", "Med cost": "medium", "High cost": "high"}
TIER_TEXT = {cost: sys.intern(cost) for cost in PRICE}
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


def confirmed_sign_in(head, line):
    if head.startswith("status:"):
        head = head[7:].lstrip(" \t✓✔")
    if head.startswith(("signed in", "logged in")):
        rest = head[9:]
        if not rest.strip(" \t"):
            return True
        if rest[0] in " \t":
            tail = rest.lstrip(" \t")
            if tail.startswith("as"):
                after = tail[2:]
                if after and after[0] in " \t" and after.strip(" \t"):
                    return True
    return bool(SIGN_IN.match(line.casefold()))


def parse_plan(text):
    plain = text
    if CONTROL.search(text):
        plain = re.sub(
            r"(?:\x1b\[|\x9b)[0-?]*[ -/]*[@-~]|(?:\x1b\]|\x9d)[^\x07\x1b\x9c]*(?:\x07|\x1b\\|\x9c|((?=\x1b)|$))|(?:\x1b[P^X_]|[\x90\x98\x9e\x9f])[^\x1b\x9c]*(?:\x1b\\|\x9c|((?=\x1b)|$))|\x1b[ -/]*[0-~]",
            # An unfinished string or a move to another line may hide sign-out evidence, so it must not just vanish.
            lambda m: "\x00" if m.lastindex or m[0] in ("\x1bD", "\x1bE", "\x1bM") or m[0].startswith(("\x1b[", "\x9b")) and m[0][-1] in "EF" or "\n" in m[0] or "\r" in m[0] else " " if m[0] == "\x1b8" or m[0].startswith(("\x1b[", "\x9b")) and m[0][-1] in "ABCDGHIZ`adefu" else "",  # These move the cursor.
            text,
        )
    if not plain.isascii() and not plain.translate(DROP_WHITESPACE).isprintable():
        return "unknown"
    # A cached plan name can remain in an expired or signed-out status.
    # Count malformed and duplicate Plan lines as conflicting evidence too.
    plan, positive = None, False
    for line in re.finditer(STATUS_LINE, plain):
        line = line[0]
        head = line.lstrip(" \t✓✔").casefold()
        if not head.startswith("plan"):
            if not confirmed_sign_in(head, line):
                return "unknown"
            positive = True
            continue
        match = re.match(r"[ \t✓✔]*plan:(.*)", line, re.I)
        found = match and match[1].strip().lower()
        if plan is not None or found not in PLANS:
            return "unknown"
        plan = found
    if plan is None or not positive:
        return "unknown"
    if re.search(
        r"\b(?:(?:not|(?:is|are)n['’]t|no[ \t\r\n]+longer)[ \t\r\n]+(?:currently[ \t\r\n]+)?(?:authenticated|(?:signed|logged)[- \t\r\n]+in)|unauthenticated|unauthorized|"
        r"(?:authenticated|(?:signed|logged)[- \t\r\n]+in)[ \t\r\n]*:[ \t\r\n]*(?:no|false|0)|"
        r"(?:signed|logged)[- \t\r\n]+out|(?:(?:failed|unable)[ \t\r\n]+to|could(?:[ \t\r\n]+not|n['’]t)|can(?:not|['’]t))[ \t\r\n]+(?:authenticate|(?:sign|log)[- \t\r\n]+in|login)|please[ \t\r\n]+(?:(?:sign|log)[- \t\r\n]+in|login)|(?:(?:sign|log)[- \t\r\n]+in|login|authentication)(?:[ \t\r\n]*:[ \t\r\n]*|[ \t\r\n]+)(?:is[ \t\r\n]+)?required|(?:authentication|login|(?:sign|log)[- \t\r\n]+in|(?:signed|logged)[- \t\r\n]+in)(?:[ \t\r\n]*:[ \t\r\n]*|[ \t\r\n]+)(?:(?:has|was)[ \t\r\n]+)?(?:fail(?:ed|ure)|unsuccessful|denied|error)|expired|revoked)\b|[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]",
        str.replace(plain, "_", " ").replace("-", " "),  # An error code such as token_expired or login-required is evidence too.
        re.I,
    ):
        return "unknown"
    return plan


def included(plan, uid, tier):
    # Paid priority and ultrafast variants can share the same family.
    # Require the plan, literal UID and the CLI's *current* cost tier.
    return plan in INCLUDED_PLANS and tier == "free" and uid.startswith("swe-") and bool(SWE.fullmatch(uid))


class Projection(dict):
    pass


def project(raw, plan):
    def field(obj, key, kind):
        value = obj.get(key) if isinstance(obj, dict) else None
        require(isinstance(value, kind))
        return value

    def project_object(pairs):
        obj = unique_pairs(pairs, lambda: require(False))
        kept = {key: obj[key] for key in ("families", "slug", "variants", "model_uid", "cost_tier") if key in obj}
        # The same few tiers repeat for every model, so keep one copy of each.
        # Any other text is dropped here, so it never enters the process-wide intern table.
        if "cost_tier" in kept:
            cost = kept["cost_tier"]
            kept["cost_tier"] = TIER_TEXT.get(cost) if isinstance(cost, str) else None
        return kept

    families = field(
        json.loads(
            raw,
            object_pairs_hook=project_object,
            parse_constant=lambda _: require(False),
        ),
        "families",
        list,
    )
    require(0 < len(families) <= 256)
    rows, seen, ids, hidden = [], set(), set(), 0
    free = {}
    latest = {}
    for f in families:
        name, models = field(f, "slug", str), field(f, "variants", list)
        require(len(models) <= 8192 and name not in seen)
        seen.add(name)
        visible = len(name) <= 127 and NAME.fullmatch(name)
        tiers = {}
        for item in models:
            uid = field(item, "model_uid", str)
            if len(uid) <= 127 and NAME.fullmatch(uid):
                # Even a hidden family must not mask a conflicting paid variant.
                require(uid not in ids and len(ids) < 8192)
                ids.add(uid)
                if visible:
                    price = PRICE.get(item.get("cost_tier"), "unknown")
                    tiers.setdefault(price, []).append(uid)
                    if price == "free":
                        free[uid] = name
                        match = SWE.fullmatch(uid) if uid.startswith("swe-") else None
                        if match:
                            key = (int(match[1]), int(match[2] or 0))
                            suffix = match[3]
                            best = latest.get(suffix)
                            if best is None or key > best[0]:
                                latest[suffix] = (key, uid)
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
    report._latest = latest
    return report


def preview_uid(uid):
    # Moving aliases and special SWE variants do not belong in this opt-in.
    return bool(
        len(uid) <= 127
        and NAME.fullmatch(uid)
        and not (uid.startswith("swe") and (len(uid) == 3 or uid[3] in "._-"))
        and not (
            ("default" in uid or "auto" in uid or "latest" in uid)
            and re.search(
                r"(?:^|[._-])(?:default|auto|latest)(?:[._-](?:low|medium|high|xhigh|max))?$", uid
            )
        )
    )


def eligible(report, uid, preview):
    free = getattr(report, "_free", None)
    family = free.get(uid) if free is not None else None
    if free is not None and family is None:
        return False
    if preview is None:
        if not included(report["plan"], uid, "free"):
            return False
    elif uid != preview or report["plan"] not in INCLUDED_PLANS or not preview_uid(uid):
        return False
    if free is not None:
        if preview is None:
            return True
        cached = getattr(report, "_swe_families", None)
        if cached is None:
            cached = report._swe_families = {}
        forbidden = cached.get(family)
        if forbidden is None:
            forbidden = cached[family] = bool(re.match(r"swe(?:$|[._-])", family))
        return not forbidden
    family = None
    for entry in report["families"]:
        for tier, names in entry["tiers"].items():
            if not isinstance(names, list):
                return False
            matches = names.count(uid)
            if matches:
                if (
                    matches != 1
                    or tier != "free"
                    or family is not None
                    or (preview is not None and re.match(r"swe(?:$|[._-])", entry["id"]))
                ):
                    return False
                family = entry["id"]
    return family is not None


def inventory(included_only=False):
    def env_path(*names):
        for name in names:
            value = os.getenv(name)
            if value and Path(value).is_absolute():
                if "\x00" in value:
                    raise MissingEnvironment(
                        f"{name} contains a NUL character; set {name} to a valid absolute path and try again"
                    )
                return value
        raise MissingEnvironment(
            f"{names[0]} must be set to an absolute path; set {names[0]} and try again"
        )

    home = env_path("USERPROFILE", "HOME") if os.name == "nt" else env_path("HOME")
    entries = os.getenv("PATH", os.defpath).split(os.pathsep)
    env = {"HOME": home, "LC_ALL": "en_US.UTF-8", "NO_COLOR": "1"}
    if os.name == "nt":
        env.update(USERPROFILE=home, SYSTEMROOT=env_path("SYSTEMROOT"))
    else:
        if os.pathsep not in home:
            entries.append(str(Path(home) / ".local/bin"))
        entries.extend(("/opt/homebrew/bin", "/usr/local/bin"))
    entries = [
        entry for entry in dict.fromkeys(entries)
        if entry and "\x00" not in entry and Path(entry).is_absolute()
    ]
    env["PATH"] = path = os.pathsep.join(entries)
    # Absolute candidates prevent Windows which() from searching the current directory.
    if os.name == "nt":
        binary = next(
            (found for entry in entries
             if (found := shutil.which(os.path.join(entry, "devin.exe"), path=path))),
            None,
        )
    else:
        binary = shutil.which("devin", path=path) if path else None
    if not binary:
        raise MissingCLI("Devin CLI not found; install it or add its absolute directory to PATH and try again")
    if not ("\x00" not in binary and Path(binary).is_absolute() and (os.name != "nt" or binary.lower().endswith(".exe"))):
        raise MissingCLI(
            "Devin CLI lookup returned an unsupported path; "
            "install the Devin CLI at an absolute path (an .exe on Windows) and try again"
        )
    detached = (
        {"creationflags": DETACHED_PROCESS}
        if os.name == "nt"
        else {"start_new_session": True}
    )
    deadline = time.monotonic() + 20

    def stored(step, *args, errors=OSError, **options):
        try:
            return step(*args, **options)
        except errors:
            raise FailedCommand(
                "Could not create temporary storage for Devin output; "
                "check the temporary directory and free disk space and try again"
            ) from None

    scratch = stored(tempfile.TemporaryDirectory, prefix="spool-devin-")

    class Storage:
        def __init__(self, storage):
            self.storage = storage

        def __enter__(self):
            return stored(self.storage.__enter__, errors=(OSError, ValueError))

        def __exit__(self, *exc):
            try:
                return stored(self.storage.__exit__, *exc, errors=(OSError, ValueError))
            except FailedCommand:
                # A failed cleanup must not replace the error that is already on its way out.
                if exc[0] is None:
                    raise
                return False

    with Storage(scratch) as tmp:

        def call(*args, stderr=False):
            def failed(what):
                return FailedCommand(f"`devin {' '.join(args[:2])}` {what}")

            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(TIMEOUT_MESSAGE)
            with Storage(stored(tempfile.TemporaryFile, dir=tmp)) as f:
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
                except (subprocess.TimeoutExpired, TimeoutError):
                    raise TimeoutError(TIMEOUT_MESSAGE) from None
                except PermissionError:
                    raise FailedCommand(
                        "Permission denied when starting the Devin CLI; "
                        "check its file permissions, allow execution and try again"
                    ) from None
                except OSError:
                    raise FailedCommand(
                        "Could not start the Devin CLI; "
                        "check that it is installed and executable and try again"
                    ) from None
                if time.monotonic() >= deadline:
                    raise TimeoutError(TIMEOUT_MESSAGE)
                # An old version can end its help with an error. That is no reason to stop.
                if result.returncode < 0:
                    raise failed(
                        f"was stopped by signal {-result.returncode}; "
                        "check why the Devin CLI was stopped and try again"
                    )
                if result.returncode and args != ("--help",):
                    # Never send anyone back to a command that just failed or did not confirm the sign-in.
                    step = "login` to sign in" if args[:2] == ("auth", "status") or plan == "unknown" else "status` to check sign-in"
                    raise failed(
                        f"failed with exit status {result.returncode}; "
                        f"run `devin auth {step}, check the connection and try again"
                    )
                try:
                    size = f.seek(0, 2)
                    f.seek(0)
                    # Ask only for what was written: a read of LIMIT would reserve all of it, even for a few bytes.
                    raw = bytearray()
                    while len(raw) < size <= LIMIT and (chunk := f.read(size - len(raw))):
                        raw += chunk
                    # Output that is short or still growing is as unusable as a failed read.
                    if len(raw) < size <= LIMIT or f.seek(0, 2) != size:
                        raise OSError
                except (OSError, ValueError):
                    raise FailedCommand(
                        "Could not read temporary storage for Devin output; "
                        "check the temporary directory and free disk space and try again"
                    ) from None
                if not 0 < size <= LIMIT:
                    reason = "produced too much output" if size else "produced no output"
                    raise failed(f"{reason}; check the Devin CLI installation and try again")
                return raw.decode("utf-8-sig", "replace" if stderr else "strict")

        modern = re.search(
            r"(?<![\w-])--process-model(?![\w-])", call("--help", stderr=True)
        ) is not None
        mode = ["--process-model", "in-process"] if modern else []
        plan = parse_plan(call("auth", "status", *mode, stderr=True))
        # No catalog can make another plan eligible, so do not fetch one.
        require(
            not included_only or plan in INCLUDED_PLANS,
            "Devin could not confirm an included plan; "
            "run `devin auth login`, sign in with a Pro, Max, or Team plan and try again"
            if plan == "unknown"
            else f"Devin reports the {plan} plan, which is not an included plan; "
            "run `devin auth login`, sign in with a Pro, Max, or Team plan and try again",
        )
        try:
            report = project(call("models", "list", "--format", "json", *mode), plan)
            if time.monotonic() >= deadline:
                raise TimeoutError(TIMEOUT_MESSAGE)
            return report, modern
        except FailedCommand:
            raise
        except (ValueError, RecursionError):
            pass
        # Raised outside the handler: a parser error keeps the whole raw catalog.
        raise UnusableCatalog(
            "Devin returned an unusable model catalog and could not confirm the sign-in; "
            "run `devin auth login` and try again, then update the Devin CLI if it still fails"
            if plan == "unknown"
            else "Devin returned an unusable model catalog; "
            "update the Devin CLI and try again"
        )


def newest(report, name):
    """The newest model of a family that Devin lists as free. A name without a version is one, such as swe-high."""
    if not SWE_FAMILY.fullmatch(name):
        return name
    suffix = name[3:]
    latest = getattr(report, "_latest", None)
    if latest is not None:
        best = latest.get(suffix)
        return best[1] if best else name
    free = (uid for family in report["families"] for uid in family["tiers"].get("free", []))
    candidates = (uid for uid in free if uid.startswith("swe-") and (not suffix or uid.endswith(suffix)))
    # The version ends right before the suffix. Without a digit there, the model is of another family.
    candidates = (uid for uid in candidates if uid[len(uid) - len(suffix) - 1].isdigit())
    same = (m for m in map(SWE.fullmatch, candidates) if m and m[3] == suffix)
    best = max(same, key=lambda m: (int(m[1]), int(m[2] or 0)), default=None)
    return best[0] if best else name


def permit(uid, preview=None):
    """The model that may be used now, and how this version of the CLI is started."""
    alias = False
    if preview is None:
        alias = not SWE.fullmatch(uid)
        require(
            not alias or SWE_FAMILY.fullmatch(uid),
            "Devin included model name is unsupported; "
            "use a versioned SWE model such as swe-2-1-high or a family such as swe-high",
        )
    else:
        require(
            uid == preview and preview_uid(uid),
            "Devin preview selection is unsupported; "
            "use the same exact non-SWE model ID for the model and preview, without a moving alias",
        )
    report, modern = inventory(included_only=True)
    if alias:
        uid = newest(report, uid)
    require(
        eligible(report, uid, preview),
        "Devin did not list the selected model as eligible for free use; "
        "run python3 -I -S devin_inventory.py and select an eligible free model",
    )
    return uid, modern


if __name__ == "__main__":
    if sys.argv[1:]:
        sys.exit("Devin inventory takes no arguments; run python3 -I -S devin_inventory.py")
    try:
        report = inventory()[0]
        try:
            print(json.dumps(report, separators=(",", ":")))
            sys.stdout.flush()
        except ValueError:
            raise OSError from None
    except (TimeoutError, subprocess.TimeoutExpired):
        sys.exit(TIMEOUT_MESSAGE)
    except KeyboardInterrupt:
        sys.exit("Devin inventory was interrupted; run python3 -I -S devin_inventory.py again")
    except (MissingCLI, MissingEnvironment, UnusableCatalog, FailedCommand) as err:
        sys.exit(str(err))
    except OSError:
        sys.exit(
            "Devin inventory could not write its report; "
            "check the output destination and try again"
        )
    except Exception:
        sys.exit(
            "Devin inventory failed unexpectedly; "
            "run python3 -I -S devin_inventory.py again"
        )
