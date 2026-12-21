"""Turn missing regression cases into data-only jobs. Trust the contract, never the proposal."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import runpy
import subprocess
import sys


HINTS = {
    "format": "Submit a single JSON array of 1 to 16 nonnegative integers below 2147483648.",
    "target": "Recheck the requested boundary and its control. The example must distinguish both.",
}
SCRIPT = Path(__file__).resolve()


def require(ok, message="invalid corpus configuration"):
    if not ok:
        raise ValueError(message)


def encode(value):
    return (json.dumps(value, indent=2, sort_keys=True, allow_nan=False) + "\n").encode()


def valid(case):
    return (type(case) is list and 1 <= len(case) <= 16
            and all(type(x) is int and 0 <= x < 2**31 for x in case))


def proposal(raw):
    try:
        case = json.loads(raw.decode("ascii")) if len(raw) <= 256 else None
    except (ValueError, RecursionError):
        return None
    return case if valid(case) else None


class Contract:
    """Only operator-supplied modules are loaded. Proposed arrays never supply module paths."""

    def __init__(self, path):
        self.path = Path(path).resolve(strict=True)
        suite = runpy.run_path(str(self.path))
        self.family = suite["FAMILY"]
        self.targets = suite["TARGETS"]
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
        require(valid(case), "expected a bounded integer array")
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
            raw = source.read(257)
        case = proposal(raw)
        if case is not None and name in self.inspect(case):
            return 0
        hint = "target" if case is not None else "format"
        print(json.dumps({"version": 1, "failed": [hint]}))
        return 1


def layout(contract, resources, cases, units=3, backlog=3):
    require(isinstance(resources, list) and resources and len(set(resources)) == len(resources))
    require(all(re.fullmatch(r"[a-zA-Z0-9_-]{1,96}", key) for key in resources))
    require(type(units) is int and 1 <= units <= 1000)
    require(type(backlog) is int and 1 <= backlog <= 64)
    seeds = contract.examples(cases)
    files = {}
    missions = []
    for name, goal in sorted(contract.targets.items()):
        target = f"case-{name}.json"
        # Every worker sees just its own seed (or the empty placeholder).
        files[target] = (json.dumps(seeds.get(name, [])) + "\n").encode("ascii")
        mission = f"mission-{name}.json"
        missions.append(mission)
        files[mission] = encode(dict(
            version=1, family=contract.family, root=".", files=[target], writable=[target],
            budget=units, attempts=min(3, units), timeout_ms=180000,
            allow_resources=resources,
            goal=f"Replace {target} with one JSON array of integers. No other text. " + goal,
            verify=["python3", "-I", "-S", str(SCRIPT), "check", str(contract.path), name],
            verify_files=list(map(str, contract.pins)),
            verify_hints=dict(HINTS, target=contract.retry.get(name, HINTS["target"])),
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
        pins={str(path): hashlib.sha256(path.read_bytes()).hexdigest() for path in contract.pins},
    ))
    return files, set(seeds)


def prepare(root, contract, resources, cases, units=3, backlog=3):
    files, covered = layout(contract, resources, cases, units, backlog)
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


def collect(root, contract, queue, *, settled=False):
    # Reconstruct the exact executable profile before asking Spool to
    # preview it. A changed dependency needs a new reviewed run.
    config = json.loads((root / "inputs.json").read_bytes())
    cases = config["cases"]
    files, before = layout(contract, config["resources"], cases,
                           config["units"], config["backlog"])

    def unchanged():
        for name, data in files.items():
            p = root / name
            require(not p.is_symlink() and p.read_bytes() == data, "prepared inputs changed")
        for path, digest in config["pins"].items():
            require(hashlib.sha256(Path(path).read_bytes()).hexdigest() == digest, "pin changed")

    unchanged()
    scan = queue("discover", str(root / "profile.json"), "--plan")
    names = sorted(contract.targets)
    require(scan["status"] == "plan" and len(scan["items"]) == len(names), "incomplete scan")
    if settled:
        count = len(names) - len(before)
        require(scan["jobs"] == count and scan["granted_units"] == count * config["units"],
                "missing original grants")
        status = queue("status")
        require(not status["unreadable"], "unreadable queue")
        confirmed = {j["id"]: j["status"] for j in status["jobs"] if j["pending"] is False}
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
            require(item["status"] in ("failed", "verified")
                    and confirmed.get(job) == item["status"], "unsettled job")
        if item["status"] != "verified":
            continue
        exported = queue("patch", job, "--json")
        key = f"case-{name}.json"
        require(exported["version"] == 1 and exported["id"] == job
                and set(exported["edits"]) == {key}, "unexpected export")
        case = proposal(exported["edits"][key].encode())
        require(case is not None and name in contract.inspect(case), "unconfirmed example")
        if case not in results:
            results.append(case)
    after = contract.coverage(results)
    unchanged()
    require(before <= after, "lost prior coverage")
    return dict(summary(contract, after), receipts=rows, added=len(results) - len(cases)), results


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    for name in ("prepare", "collect", "recover", "audit", "check"):
        cmd = modes.add_parser(name)
        cmd.add_argument("contract", type=Path, help="trusted local Python contract")
        if name in ("prepare", "collect", "recover"):
            cmd.add_argument("directory", type=Path)
        if name == "check":
            cmd.add_argument("name")
        elif name in ("collect", "recover"):
            cmd.add_argument("--pool", required=True, type=Path)
            cmd.add_argument("--id", required=True)
            cmd.add_argument("--spool", default="spool")
            if name == "collect":
                cmd.add_argument("--out", type=Path, required=True)
                cmd.add_argument("--partial", action="store_true")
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
    if args.mode in ("collect", "recover"):
        def queue(command, *options):
            more = ["--id", args.id] if command == "discover" else []
            data = subprocess.check_output(
                [args.spool, "--pool", args.pool, "queue", command, *options, *more],
                stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=120,
            )
            return json.loads(data)

        root = args.directory.resolve(strict=True)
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
