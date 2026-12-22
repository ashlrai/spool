"""Turn missing regression cases into data-only jobs. Trust the contract, never the proposal."""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile
import time


HINTS = {
    "format": "Submit a single JSON array of 1 to 16 nonnegative integers below 2147483648.",
    "target": "Recheck the requested boundary and its control. The example must distinguish both.",
}
SCRIPT = Path(__file__).resolve()
LIMITS = {"integers": 256, "notes": 4096}
NOTE_HINT = "Submit one JSON array of 1 to 16 nonempty printable ASCII strings, each at most 100 characters."


def require(ok, message="invalid corpus configuration"):
    if not ok:
        raise ValueError(message)


def encode(value):
    return (json.dumps(value, indent=2, sort_keys=True, allow_nan=False) + "\n").encode()


def valid(case, form="integers"):
    if form == "notes":
        return (type(case) is list and 1 <= len(case) <= 16
                and all(type(x) is str and 1 <= len(x) <= 100 and x.isascii()
                        and x.isprintable() and x.strip() == x for x in case))
    require(form == "integers")
    return (type(case) is list and 1 <= len(case) <= 16
            and all(type(x) is int and 0 <= x < 2**31 for x in case))


def proposal(raw, form="integers"):
    try:
        case = json.loads(raw.decode("ascii")) if len(raw) <= LIMITS[form] else None
    except (ValueError, RecursionError):
        return None
    return case if valid(case, form) else None


class Contract:
    """Only operator-supplied modules are loaded. Proposed arrays never supply module paths."""

    def __init__(self, path):
        self.path = Path(path).resolve(strict=True)
        suite = runpy.run_path(str(self.path))
        self.family = suite["FAMILY"]
        self.targets = suite["TARGETS"]
        self.form = suite.get("FORMAT", "integers")
        require(self.form in LIMITS, "unsupported proposal format")
        self.retry = suite.get("RETRY", {})
        self.evaluate = suite["evaluate"]
        self.pins = [SCRIPT, self.path, *(Path(p).resolve(strict=True) for p in suite.get("PINS", []))]
        require(re.fullmatch(r"[A-Za-z0-9_-]{1,96}", self.family))
        require(isinstance(self.targets, dict) and 1 <= len(self.targets) <= 32)
        require(type(self.retry) is dict and self.retry.keys() <= self.targets.keys())
        for hint in self.retry.values():
            require(isinstance(hint, str) and hint.strip() and hint.isprintable()
                    and len(hint.encode()) <= 448, "invalid retry hint")
        for name, goal in self.targets.items():
            require(re.fullmatch(r"[a-z][a-z0-9-]{0,63}", name))
            require(isinstance(goal, str) and goal.strip() and len(goal.encode()) < 64000)

    def inspect(self, case):
        # A broken checker or a disagreement with the real implementation
        # must stop this target, not ask a worker to hide the discrepancy.
        require(valid(case, self.form), "invalid proposal")
        found = self.evaluate(case.copy())
        require(type(found) is set and found <= self.targets.keys(), "unknown coverage label")
        require(found == self.evaluate(case.copy()), "inconsistent coverage")
        return found

    def examples(self, cases):
        require(type(cases) is list and len(cases) <= 4096, "invalid seed list")
        seen = {}
        distinct = set()
        for case in cases:
            hits = self.inspect(case)
            require(hits, "seed does not satisfy a current target")
            require(tuple(case) not in distinct, "duplicate seed")
            distinct.add(tuple(case))
            for name in hits:
                seen.setdefault(name, case)
        return seen

    def coverage(self, cases):
        return set(self.examples(cases))

    def check(self, name):
        require(name in self.targets)
        with Path(f"case-{name}.json").open("rb") as source:
            raw = source.read(LIMITS[self.form] + 1)
        case = proposal(raw, self.form)
        if case is not None and name in self.inspect(case):
            return 0
        hint = "target" if case is not None else "format"
        print(json.dumps({"version": 1, "failed": [hint]}))
        return 1


# These jobs may require operator attention. They have no path to an
# automatically funded retry, even if a sibling needs another writer.
ISOLATED = {"held", "abandoned", "cancelled", "already_passing"}
# These go on by themselves.
OPEN = {"queued", "running", "blocked", "paused", "uncertain"}


def layout(contract, resources, cases, units=3, backlog=3, *, exclude=()):
    require(isinstance(resources, list) and resources and len(set(resources)) == len(resources))
    require(all(re.fullmatch(r"[a-zA-Z0-9_-]{1,96}", key) for key in resources))
    require(type(units) is int and 1 <= units <= 1000)
    require(type(backlog) is int and 1 <= backlog <= 64)
    seeds = contract.examples(cases)
    require(len(set(exclude)) == len(exclude)
            and set(exclude) <= contract.targets.keys() - seeds.keys()
            and len(exclude) < len(contract.targets), "invalid excluded targets")
    files = {}
    missions = []
    for name, goal in sorted(contract.targets.items()):
        if name in exclude:
            continue
        target = f"case-{name}.json"
        # Every worker sees just its own seed (or the empty placeholder).
        files[target] = (json.dumps(seeds.get(name, [])) + "\n").encode("ascii")
        mission = f"mission-{name}.json"
        missions.append(mission)
        kind = "integers" if contract.form == "integers" else "strings"
        hints = dict(HINTS, target=contract.retry.get(name, HINTS["target"]))
        if contract.form == "notes":
            hints["format"] = NOTE_HINT
        files[mission] = encode(dict(
            version=1, family=contract.family, root=".", files=[target], writable=[target],
            budget=units, attempts=min(3, units), timeout_ms=180000,
            allow_resources=resources,
            goal=f"Replace {target} with one JSON array of {kind}. No other text. " + goal,
            verify=["python3", "-I", "-S", str(SCRIPT), "check", str(contract.path), name],
            verify_files=list(map(str, contract.pins)),
            verify_hints=hints,
        ))
    # A profile needs at least one grant, even for a fully covered preview.
    # The check still has to fail twice before discovery may submit a job.
    missing = max(1, len(missions) - len(seeds))
    files["profile.json"] = encode(dict(
        version=1, missions=missions, budget=units * missing,
        max_jobs=missing, backlog=backlog,
    ))
    files["inputs.json"] = encode(dict(
        resources=resources, cases=cases, units=units, backlog=backlog,
        **({"exclude": sorted(exclude)} if exclude else {}),
        pins={str(path): hashlib.sha256(path.read_bytes()).hexdigest() for path in contract.pins},
    ))
    return files, set(seeds)


def prepare(root, contract, resources, cases, units=3, backlog=3, *, exclude=()):
    files, covered = layout(contract, resources, cases, units, backlog, exclude=exclude)
    root.mkdir(mode=0o700, parents=True)
    # Publish the profile last. Concurrent readers cannot start an incomplete layout.
    for path in sorted(files, key=lambda p: p == "profile.json"):
        (root / path).write_bytes(files[path])
    return summary(contract, covered)


def summary(contract, covered):
    return dict(version=1, family=contract.family, targets=len(contract.targets),
                covered=sorted(covered), missing=sorted(contract.targets.keys() - covered))


def recover(root, contract, queue, resources, units=1, backlog=3):
    """Prepare another bounded pass only after all original jobs are settled."""
    report, cases = collect(root, contract, queue, settled=True)
    outcomes = report["receipts"]
    require(report["missing"], "no work remains")
    require(all(outcomes.get(name) == "failed" for name in report["missing"]))
    # Discovery identities include absolute paths. A fixed child plus exclusive
    # mkdir keeps a second caller from inventing a second set of payable jobs.
    destination = root / "recovery"
    result = prepare(destination, contract, resources, cases, units, backlog)
    result.update(prior=outcomes, budget=units * len(report["missing"]))
    return result


def collect(root, contract, queue, *, settled=False, isolate=False):
    # Reconstruct the exact executable profile before asking Spool to
    # preview it. A changed dependency needs a new reviewed run.
    config = json.loads((root / "inputs.json").read_bytes())
    cases = config["cases"]
    exclude = config.get("exclude", [])
    files, before = layout(contract, config["resources"], cases,
                           config["units"], config["backlog"], exclude=exclude)

    def unchanged():
        for name, data in files.items():
            p = root / name
            require(not p.is_symlink() and p.read_bytes() == data, "prepared inputs changed")
        for path, digest in config["pins"].items():
            require(hashlib.sha256(Path(path).read_bytes()).hexdigest() == digest, "pin changed")

    unchanged()
    scan = queue("discover", str(root / "profile.json"), "--plan")
    names = sorted(contract.targets.keys() - set(exclude))
    require(scan["status"] == "plan" and len(scan["items"]) == len(names), "incomplete scan")
    if settled:
        count = len(names) - len(before)
        require(scan["jobs"] == count and scan["granted_units"] == count * config["units"],
                "missing original grants")
        status = queue("status", "--all")
        require(not status["unreadable"], "unreadable queue")
        confirmed = {j["id"]: j for j in status["jobs"]}
    rows = {}
    results = list(cases)
    for index, (name, item) in enumerate(zip(names, scan["items"]), 1):
        require(item["target"] == index, "unexpected target order")
        if name in before:
            require(item["state"] == "clean", "changed seed verdict")
            continue
        if item["state"] == "finding" and not settled:
            rows[name] = "unsubmitted"
            continue
        require(item["state"] == "duplicate", "checker failed or inputs changed")
        job = item["job"]
        require(re.fullmatch(r"find-[0-9a-f]{64}", job))
        require(item["campaign"] == scan["id"], "receipt belongs to another campaign")
        rows[name] = item["status"]
        if settled:
            entry = confirmed.get(job)
            require(entry and entry["status"] == item["status"], "changed job")
            if isolate and item["status"] in ISOLATED:
                continue
            require(item["status"] in ("failed", "verified")
                    and entry["pending"] is False, "unsettled job")
        if item["status"] != "verified":
            continue
        exported = queue("patch", job, "--json")
        key = f"case-{name}.json"
        require(exported["version"] == 1 and exported["id"] == job
                and set(exported["edits"]) == {key}, "unexpected export")
        case = proposal(exported["edits"][key].encode(), contract.form)
        require(case is not None and name in contract.inspect(case), "unconfirmed example")
        if case not in results:
            results.append(case)
    after = contract.coverage(results)
    unchanged()
    require(before <= after, "lost prior coverage")
    return dict(summary(contract, after), receipts=rows, added=len(results) - len(cases)), results


def publish(path, data):
    """An identical receipt is safe on restart. Never replace a different one."""
    with tempfile.NamedTemporaryFile(dir=path.parent) as tmp:
        tmp.write(data)
        tmp.flush()
        os.fsync(tmp.fileno())
        try:
            os.link(tmp.name, path)
        except FileExistsError:
            require(not path.is_symlink() and path.read_bytes() == data, "changed receipt")


def drive(root, contract, invoke, args):
    """Follow one prepared campaign through at most one disjoint recovery pass."""
    require(re.fullmatch(r"[a-z0-9_-]{1,85}", args.id))
    require(0 <= args.wait_seconds <= 604800 and (args.submit or not args.wait_seconds))
    config = json.loads((root / "inputs.json").read_bytes())
    original, covered = layout(contract, config["resources"], config["cases"],
                               config["units"], config["backlog"])
    backup = args.backup or []
    if backup:
        require(set(backup).isdisjoint(config["resources"]), "use a different backup")
        layout(contract, backup, [], 1, config["backlog"])
    count = len(contract.targets) - len(covered)
    maximum = count * (config["units"] + int(bool(backup)))
    require(not args.submit or args.budget is not None and args.budget >= maximum,
            "insufficient authorization for both passes")
    pool = args.pool.resolve(strict=True)
    pool_bytes = pool.read_bytes()
    pool_hash = hashlib.sha256(pool_bytes).hexdigest()
    if backup:
        spec = json.loads(pool_bytes)
        for name in backup:
            resource = spec["resources"][name]
            require(resource["units"] == 1 and not resource.get("disabled")
                    and any(a["writer"] == name and not a.get("readers")
                            for a in spec["actions"].values()), "expected a one-unit solo backup")
    binding = encode(dict(version=1, root=str(root), id=args.id, backup=backup,
                          max_units=maximum, pool=str(pool), pool_sha256=pool_hash,
                          inputs_sha256=hashlib.sha256(original["inputs.json"]).hexdigest()))
    stamp = root / "drive.json"
    result_path = root / "verified.json"
    deadline = time.monotonic() + args.wait_seconds

    def unchanged():
        require(not stamp.is_symlink() and stamp.read_bytes() == binding, "changed drive")
        require(hashlib.sha256(pool.read_bytes()).hexdigest() == pool_hash, "changed pool")
        for filename, data in expected.items():
            path = stage / filename
            require(not path.is_symlink() and path.read_bytes() == data, "changed stage")
        for path, digest in config["pins"].items():
            require(hashlib.sha256(Path(path).read_bytes()).hexdigest() == digest, "changed pin")

    planned, last_mismatch = {}, {}

    def queue(command, *options):
        result = invoke(command, *options, campaign=campaign)
        if args.wait_seconds and command == "discover" and "--plan" in options:
            planned.clear()
            planned.update((row["job"], row.get("status")) for row in result["items"] if "job" in row)
        return result

    def progress(status):
        # A status change only wakes the full, pinned collection. It cannot
        # authorize a grant, verify an edit or settle a pending dispatch.
        own = {j["id"]: (j["status"], j["pending"]) for j in status["jobs"] if j["id"] in planned}
        busy = set()
        if "unsubmitted" in states:
            # A different campaign can release a backlog slot or a shared path.
            busy = {(j["id"], j["status"] in ("queued", "running")) for j in status["jobs"]
                    if j["status"] in ("queued", "running", "blocked", "paused")}
        return own, busy

    def finish(status):
        isolated = {k: v for k, v in {**prior, **report["receipts"]}.items() if v in ISOLATED}
        return dict(report, status=status, campaign=campaign, max_units=maximum,
                    prior=prior, isolated=isolated, authorized=args.submit)

    stage, expected, campaign, prior = root, original, args.id, {}
    bound = stamp.exists()
    if args.submit and not bound:
        require(not (root / "recovery").exists() and not result_path.exists())
    while True:
        if bound:
            unchanged()
        report, cases = collect(stage, contract, queue)
        if args.submit and not bound:
            # Bind only after a valid preview, before the first submission.
            publish(stamp, binding)
            bound = True
            unchanged()
        states = set(report["receipts"].values())
        if not args.submit and (stage != root or not bound or not (root / "recovery").exists()):
            return finish("preview")
        terminal = {"verified", "failed"} | ISOLATED
        require(states <= terminal | OPEN | {"unsubmitted"})
        if states <= terminal:
            # Only a failed job with no pending claim can get another grant.
            # Isolate the others, including their entire writable paths.
            report, cases = collect(stage, contract, queue, settled=True, isolate=True)
            unchanged()
            rows = report["receipts"]
            isolated = ISOLATED & (set(rows.values()) | set(prior.values()))
            if not report["missing"]:
                if isolated:
                    return finish("held")
                if args.submit:
                    publish(result_path, encode(cases))
                return finish("complete")
            failed = {name for name in report["missing"] if rows.get(name) == "failed"}
            if not backup or stage != root or not failed:
                return finish("held" if isolated else "exhausted")
            exclude = set(report["missing"]) - failed
            require(all(rows[k] in ISOLATED for k in exclude))
            prior = rows
            stage, campaign = root / "recovery", args.id + "-recovery"
            expected, _ = layout(contract, backup, cases, 1, config["backlog"], exclude=exclude)
            if not stage.exists():
                require(args.submit)
                # Publish a complete directory, or leave no visible campaign.
                with tempfile.TemporaryDirectory(dir=root) as tmp:
                    child = Path(tmp) / "stage"
                    prepare(child, contract, backup, cases, 1, config["backlog"], exclude=exclude)
                    child.rename(stage)
            require(not stage.is_symlink())
            continue
        if not args.submit:
            return finish("preview")
        status = queue("status", "--all")
        require(not status["unreadable"])
        if status["paused"] or status["stopping"]:
            return finish("paused")
        if args.wait_seconds and time.monotonic() >= deadline:
            return finish("waiting")
        if "unsubmitted" in states:
            unchanged()
            result = queue("discover", str(stage / "profile.json"))
            if result["status"] in ("paused", "stopping", "stopped", "check_error"):
                return finish(result["status"])
            if result["added"]:
                if not args.wait_seconds:
                    report, _ = collect(stage, contract, queue)
                    return finish("waiting")
                continue
        if not args.wait_seconds or time.monotonic() >= deadline:
            return finish("waiting")
        previous, busy = progress(status)
        recheck = min(deadline, time.monotonic() + 30)
        while True:
            left = recheck - time.monotonic()
            if left <= 0:
                break
            time.sleep(min(2, left))
            unchanged()
            status = queue("status", "--all")
            require(not status["unreadable"])
            if status["paused"] or status["stopping"]:
                return finish("paused")
            current, occupied = progress(status)
            # A job can finish between the plan and the first status read. The
            # status of one whose shift died always differs from its receipt.
            # A fresh plan tells which it is, and one is enough.
            mismatch = {job: state for job, (state, _) in current.items() if state != planned[job]}
            if current != previous or busy - occupied or (mismatch and mismatch != last_mismatch):
                last_mismatch = mismatch
                break
            if time.monotonic() >= deadline:
                return finish("waiting")


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    for name in ("prepare", "collect", "recover", "drive", "audit", "check"):
        cmd = modes.add_parser(name)
        cmd.add_argument("contract", type=Path, help="trusted local Python contract")
        if name in ("prepare", "collect", "recover", "drive"):
            cmd.add_argument("directory", type=Path)
        if name == "check":
            cmd.add_argument("name")
        elif name in ("collect", "recover", "drive"):
            cmd.add_argument("--pool", required=True, type=Path)
            cmd.add_argument("--id", required=True)
            cmd.add_argument("--spool", default="spool")
            if name == "collect":
                cmd.add_argument("--out", type=Path, required=True)
                cmd.add_argument("--partial", action="store_true")
            if name == "drive":
                cmd.add_argument("--backup", action="append", help="one extra unit per failed target")
                cmd.add_argument("--wait-seconds", type=int, default=0)
                cmd.add_argument("--budget", type=int, help="ceiling across both passes")
                cmd.add_argument("--submit", action="store_true", help="authorize queue submissions")
        else:
            cmd.add_argument("--seed", type=Path, required=name == "audit")
        if name in ("prepare", "recover"):
            cmd.add_argument("--resource", action="append", required=True)
            cmd.add_argument("--units", type=int, default=1 if name == "recover" else 3)
            cmd.add_argument("--backlog", type=int, default=3)
    args = parser.parse_args(argv)
    contract = Contract(args.contract)
    if args.mode == "check":
        return contract.check(args.name)
    if args.mode in ("collect", "recover", "drive"):
        def queue(command, *options, campaign=args.id):
            more = ["--id", campaign] if command == "discover" else []
            data = subprocess.check_output(
                [args.spool, "--pool", args.pool, "queue", command, *options, *more],
                stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=120,
            )
            return json.loads(data)

        root = args.directory.resolve(strict=True)
        if args.mode == "drive":
            fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY)
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                result = drive(root, contract, queue, args)
                print(json.dumps(result, sort_keys=True))
                return int(result["status"] not in ("preview", "complete"))
            finally:
                os.close(fd)
        if args.mode == "recover":
            result = recover(root, contract, queue, args.resource, args.units, args.backlog)
            print(json.dumps(result, sort_keys=True))
            return 0
        result, cases = collect(root, contract, queue)
        if not result["missing"] or (args.partial and result["added"]):
            with args.out.open("xb") as fp:
                fp.write(encode(cases))
            result["written"] = True
        else:
            result["written"] = False
    else:
        cases = json.loads(args.seed.read_bytes()) if args.seed else []
        if args.mode == "audit":
            result = summary(contract, contract.coverage(cases))
        else:
            result = prepare(args.directory, contract, args.resource, cases, args.units, args.backlog)
    print(json.dumps(result, sort_keys=True))
    return int(args.mode != "prepare" and bool(result["missing"]))


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except Exception:
        # Contract and CLI errors can contain private inputs. Keep them out
        # of worker feedback and distinguish them from rejected proposals.
        print("Corpus check could not run. Verify the contract, pins and paths.", file=sys.stderr)
        sys.exit(2)
