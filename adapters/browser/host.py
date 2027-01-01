"""One bounded Chrome native message. No network, model calls or raw logging."""

from datetime import datetime
import json
import os
from pathlib import Path
import re
import runpy
import struct
import subprocess
import sys
import time
from zoneinfo import ZoneInfo

ROOT = Path(__file__).resolve().parent
MAX_FRAME = 32 * 1024


def require(ok):
    if not ok:
        raise ValueError()


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs))
    return result


def receive(stream):
    (size,) = struct.unpack("=I", stream.read(4))
    require(0 < size <= MAX_FRAME)
    frame = stream.read(size)
    require(len(frame) == size)
    data = json.loads(frame.decode("utf-8"), object_pairs_hook=unique)
    require(
        isinstance(data, dict)
        and set(data).difference({"offer"}) == {"version", "source", "observed_at", "rows"}
        and ("offer" not in data or data.get("source") == "claude")
    )
    require(type(data["version"]) is int and data["version"] == 1)
    require(type(data["observed_at"]) is int)
    require(0 <= int(time.time()) - data["observed_at"] <= 30)
    return data


def reading(data, profile, zone):
    source, rows, at = data["source"], data["rows"], data["observed_at"]
    windows = profile["windows"]
    width = {"anthropic": 5, "openai": 4, "claude": 3, "grok": 3}[source]
    require(isinstance(rows, list) and 1 <= len(rows) <= 32)
    for row in rows:
        require(isinstance(row, list) and len(row) == width)
        # Claude names no end for a limit that nobody has used yet.
        filled = row[:2] if source == "claude" else row
        require(all(isinstance(v, str) and len(v) <= 256 and v.isprintable() for v in row))
        require(all(filled))
    if source in ("claude", "grok"):
        seen = [row[0] for row in rows]
        require(len(set(seen)) == len(seen) and set(seen) <= set(windows))
        # A card that is gone from Claude's page takes only its own limit with it.
        require(len(seen) == len(windows) or "This week" in seen)
        windows = {label: windows[label] for label in seen}
        # Claude's page names no zone. It shows the time of this computer.
        there = datetime.fromtimestamp(at, ZoneInfo(zone)).replace(tzinfo=None)
        require(source == "grok" or there == datetime.fromtimestamp(at))
    else:
        # The rendered organization check happens in the isolated reader.
        # Neither account labels nor destination IDs come from the message.
        account = profile["account"]
        require(
            isinstance(account, str)
            and 0 < len(account) <= 128
            and account.isprintable()
            and account == " ".join(account.split())
        )
        require(set(windows) == {"credit"})
        require((profile["grant"] is not None) == (source == "anthropic"))
        require(len(json.dumps(rows, ensure_ascii=False, separators=(",", ":")).encode()) <= 8192)
    normalize = runpy.run_path(str(ROOT / "dashboard.py"))["normalize"]
    result = normalize(
        source,
        rows,
        ZoneInfo(zone),
        at,
        [f"{k}={v}" for k, v in windows.items()],
        profile["grant"],
        profile.get("account"),
    )
    require(set(result["windows"]) == set(windows.values()))
    return result


def observe(config, sample, how):
    out = subprocess.run(
        [config["binary"], "observe", "--pool", config["pool"],
         "--pool-sha256", config["pool_sha256"], how],
        input=json.dumps(sample).encode("utf-8"),
        env={},
        cwd=ROOT,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        timeout=5,
    )
    return out.returncode == 0


def serve():
    # Chrome supplies its origin as the first argument to the registered
    # launcher. No path, account or window name comes from the message.
    require(len(sys.argv) == 3)
    expected, actual = sys.argv[1:]
    require(
        re.fullmatch(r"chrome-extension://[a-p]{32}/", expected) and actual == expected
    )
    config = json.loads((ROOT / "binding.json").read_text(encoding="utf-8"), object_pairs_hook=unique)
    data = receive(sys.stdin.buffer)
    profile = config["profile"]["sources"][data["source"]]
    use_offers = data["source"] == "claude" and profile.get("offers") is True
    require(use_offers or "offer" not in data)
    if not profile["windows"]:
        require(use_offers and data["rows"] == [])
        return capture(config, data)
    accepted, given = False, {}
    try:
        sample = reading(data, profile, config["profile"]["timezone"])
        given = sample["windows"]
        accepted = observe(config, sample, "--withdraw-on-conflict")
    except (KeyError, ValueError, TypeError, OverflowError):
        pass
    # A recognized source with no reliable current reading withdraws
    # authority for only its own windows, including on a zero-grant page.
    gone = [window for window in profile["windows"].values() if window not in given]
    if gone:
        observe(config, {"version": 1, "observed_at": data["observed_at"], "windows": gone}, "--unavailable")
    if use_offers and accepted:
        return capture(config, data)
    return accepted


def capture(config, data):
    panel = data["offer"]
    require(isinstance(panel, dict) and "timezone" not in panel)
    normalize = runpy.run_path(str(ROOT / "offers.py"))["parse"]
    packet = normalize(dict(panel, timezone=config["profile"]["timezone"]), data["observed_at"])
    # The host never sends an action, an executable, or a redemption flag.
    packet["duet"] = {}  # only mapped meters may enter the ledger above
    result = subprocess.run(
        [config["binary"], "offers", "--capture", "--pool", config["pool"],
         "--pool-sha256", config["pool_sha256"]],
        input=json.dumps(packet).encode("utf-8"), env={}, cwd=ROOT,
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=4,
    )
    return result.returncode == 0


if __name__ == "__main__":
    os.umask(0o077)
    try:
        status = serve()
    except Exception:
        status = False
    reply = json.dumps({"ok": status}).encode("ascii")
    sys.stdout.buffer.write(struct.pack("=I", len(reply)) + reply)
