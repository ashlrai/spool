#!/usr/bin/env python3
"""Read Devin CLI account capabilities and model cost tiers, never prompts.

    python3 -I -S devin_inventory.py
    python3 -I -S devin_inventory.py --channels
    python3 -I -S devin_inventory.py --channels --devin-preview UID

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
NAME = re.compile(r"(?!.*\.\.)[a-z0-9][a-z0-9._-]{0,126}")
PRICE = {"Free": "free", "Low cost": "low", "Med cost": "medium", "High cost": "high"}
PLANS = {"max", "pro", "free", "teams", "team", "enterprise", "trial"}
INCLUDED_PLANS = {"max", "pro", "team", "teams"}
SWE = re.compile(r"swe-(\d{1,3})(?:-(\d{1,3}))?(-flash)?(?:-(low|medium|high|xhigh|max))?")


class PlanError(ValueError):
    """The plan cannot include a model. The message holds no raw CLI output."""


class CliError(ValueError):
    """The Devin CLI cannot be found. The message holds no raw CLI output."""


def require(ok):
    if not ok:
        raise ValueError("Devin inventory unavailable")


def unique(pairs):
    return unique_pairs(pairs, lambda: require(False))


def parse_plan(text):
    plain = re.sub(r"\x1b\[[0-?]*[ -/]*[@-~]", "", text)
    lines = plain.splitlines()
    # A cached plan name can remain in an expired or signed-out status.
    # Count malformed and duplicate Plan lines as conflicting evidence too.
    plans = [
        line.strip()[5:].strip().lower()
        for line in lines
        if re.match(r"\s*plan\s*:", line, re.I)
    ]
    positive = any(
        re.match(r"[ \t✓✔]*(?:status:[ \t]*)?(?:signed|logged) in\b", line, re.I)
        for line in lines
    )
    negative = re.search(
        r"\b(?:not (?:currently )?(?:authenticated|(?:signed|logged) in)|unauthenticated|"
        r"(?:signed|logged) out|(?:authentication|login) failed|expired)\b",
        plain,
        re.I,
    )
    if len(plans) != 1 or plans[0] not in PLANS or not positive or negative:
        return "unknown"
    return plans[0]


def included(plan, uid, tier):
    # Paid priority and ultrafast variants can share the same family.
    # Require the plan, literal UID and the CLI's *current* cost tier.
    return plan in INCLUDED_PLANS and tier == "free" and bool(SWE.fullmatch(uid))


def project(raw, plan):
    data = json.loads(raw, object_pairs_hook=unique)
    require(isinstance(data, dict) and "families" in data)
    families = data["families"]
    require(isinstance(families, list) and 0 < len(families) <= 256)
    rows, seen, ids, hidden = [], set(), set(), 0
    for f in families:
        require(isinstance(f, dict) and "slug" in f and "variants" in f)
        name, models = f["slug"], f["variants"]
        require(isinstance(models, list) and len(models) <= 8192)
        require(isinstance(name, str))
        visible = NAME.fullmatch(name)
        require(name not in seen)
        seen.add(name)
        tiers = {}
        for item in models:
            require(isinstance(item, dict) and "model_uid" in item)
            uid = item["model_uid"]
            require(isinstance(uid, str))
            if not NAME.fullmatch(uid):
                hidden += 1
                continue
            # Even a hidden family must not mask a conflicting paid variant.
            require(uid not in ids and len(ids) < 8192)
            ids.add(uid)
            if not visible:
                hidden += 1
                continue
            cost = item.get("cost_tier")
            price = PRICE.get(cost, "unknown") if isinstance(cost, str) else "unknown"
            tiers.setdefault(price, []).append(uid)
        if tiers:
            rows.append({"id": name, "tiers": tiers})
    require(rows and hidden <= 8192)
    return dict(version=1, observed_at=int(time.time()), plan=plan, families=rows, other=hidden)


def preview_uid(uid):
    # Moving aliases and special SWE variants do not belong in this opt-in.
    return bool(
        NAME.fullmatch(uid)
        and not re.match(r"swe(?:$|[._-])", uid)
        and not re.search(
            r"(?:^|[._-])(?:default|auto|latest)(?:-(?:low|medium|high|xhigh|max))?$", uid
        )
    )


def eligible(report, uid, preview):
    matches = [
        (family["id"], tier)
        for family in report["families"]
        for tier, names in family["tiers"].items()
        if uid in names
    ]
    if len(matches) != 1 or matches[0][1] != "free":
        return False
    if preview is None:
        return included(report["plan"], uid, "free")
    return (
        uid == preview
        and preview_uid(uid)
        and report["plan"] in INCLUDED_PLANS
        and not re.match(r"swe(?:$|[._-])", matches[0][0])
    )


def channels(data, preview=None):
    if preview is not None:
        require(eligible(data, preview, preview))
        return dict(
            version=1,
            observed_at=data["observed_at"],
            models=[{"id": preview, "channels": ["preview"]}],
        )
    best = {}
    for family in data["families"]:
        for uid in family["tiers"].get("free", []):
            if not included(data["plan"], uid, "free"):
                continue
            major, minor, flash, level = SWE.fullmatch(uid).groups()
            channel = ("flash-" if flash else "swe-") + (level or "default")
            value = (int(major), int(minor or 0), uid)
            best[channel] = max(best.get(channel, value), value)
    require(best)
    return dict(
        version=1,
        observed_at=data["observed_at"],
        models=[{"id": v[2], "channels": [k]} for k, v in sorted(best.items())],
    )


def inventory(included_only=False):
    home = os.getenv("HOME") or os.getenv("USERPROFILE")
    require(home and Path(home).is_absolute())
    entries = [
        entry
        for entry in os.getenv("PATH", os.defpath).split(os.pathsep)
        if entry and Path(entry).is_absolute()
    ]
    if os.name != "nt":
        entries = [str(Path(home) / ".local/bin"), "/opt/homebrew/bin", "/usr/local/bin", *entries]
    path = os.pathsep.join(entries)
    env = {"HOME": home, "PATH": path, "LC_ALL": "en_US.UTF-8", "NO_COLOR": "1"}
    if os.name == "nt":
        env.update(USERPROFILE=home, SYSTEMROOT=os.environ["SYSTEMROOT"])
    name = "devin.exe" if os.name == "nt" else "devin"
    binary = shutil.which(name, path=path)
    if not (binary and Path(binary).is_absolute()):
        raise CliError(
            "Devin CLI was not found on PATH; install the Devin CLI or add its directory "
            "to PATH, then try again"
        )
    if os.name == "nt":
        require(binary.lower().endswith(".exe"))
    deadline = time.monotonic() + 20
    with tempfile.TemporaryDirectory(prefix="spool-devin-") as tmp:

        def call(*args, stderr=False):
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("Devin inventory deadline exceeded")
            with tempfile.TemporaryFile(dir=tmp) as f:
                result = subprocess.run(
                    [binary, *args],
                    cwd=tmp,
                    env=env,
                    stdin=subprocess.DEVNULL,
                    stdout=f,
                    stderr=subprocess.STDOUT if stderr else subprocess.DEVNULL,
                    timeout=remaining,
                )
                require(result.returncode == 0)
                f.seek(0)
                raw = f.read(LIMIT + 1)
                require(0 < len(raw) <= LIMIT)
                return raw.decode("utf-8")

        modern = "--process-model" in call("--help")
        mode = ["--process-model", "in-process"] if modern else []
        plan = parse_plan(call("auth", "status", *mode, stderr=True))
        # No catalog can make another plan eligible, so do not fetch one.
        if included_only and plan not in INCLUDED_PLANS:
            raise PlanError(
                f"Devin plan is {plan}, not one of {', '.join(sorted(INCLUDED_PLANS))}; "
                "run devin auth status, sign in with one of those plans and try again"
            )
        report = project(call("models", "list", "--format", "json", *mode), plan)
        return report, modern


def newest(report, name):
    """The newest model of a family that Devin lists as free. A name without a version is one, such as swe-high."""
    free = (uid for family in report["families"] for uid in family["tiers"].get("free", []))
    swe = filter(None, map(SWE.fullmatch, free))
    same = [m for m in swe if re.sub(r"(-\d{1,3}){1,2}", "", m[0], count=1) == name]
    return max(same, key=lambda m: (int(m[1]), int(m[2] or 0)))[0] if same else name


def permit(uid, preview=None):
    """The model that may be used now, and how this version of the CLI is started."""
    report, modern = inventory(included_only=True)
    uid = newest(report, uid)
    require(eligible(report, uid, preview))
    return uid, modern


if __name__ == "__main__":
    try:
        args = sys.argv[1:]
        preview = None
        if len(args) == 3 and args[:2] == ["--channels", "--devin-preview"]:
            preview = args[2]
            if not preview_uid(preview):
                sys.exit(
                    "Devin preview must be one exact model id, not an SWE, default, auto, or latest alias; "
                    "run devin_inventory.py with no flags to list model ids by cost tier"
                )
        else:
            require(args in ([], ["--channels"]))
        report, _ = inventory(included_only=bool(args))
        print(json.dumps(channels(report, preview) if args else report, separators=(",", ":")))
    except (TimeoutError, subprocess.TimeoutExpired):
        sys.exit("Devin did not answer within 20 seconds; check the connection and try again")
    except (CliError, PlanError) as error:
        sys.exit(str(error))
    except Exception:
        sys.exit("Devin inventory unavailable")
