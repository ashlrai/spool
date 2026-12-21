"""Find minimal FIFO placement counterexamples using only short JSON arrays."""

import argparse
from itertools import product
import json
from pathlib import Path
import shutil
import sys


# The only capacity shared by two writers is one group (alias) or one
# rolling window (shared). A common one-hour group expiry precedes any reset.
# Values: writer mask, mutually exclusive writers, widths of later allowlists.
CASES = {
    "overlap": (7, 0, (2, 2)),
    "alias": (15, 1 | 8, (1, 2)),
    "shared": (15, 1 | 4, (2, 2)),
    "chain": (15, 0, (2, 2, 2)),
}
RULES = {
    "overlap": "Both later jobs must each allow exactly two writers.",
    "alias": "A and D share one account. The second job allows one writer. "
    "The last allows two different writers excluding the second job's writer.",
    "shared": "A and C have separate accounts but share a 2-hour window of one unit. "
    "Both later jobs allow two writers each and have exactly one writer in common.",
    "chain": "The three later jobs each allow two writers. Use three distinct pairs.",
}
HINTS = {
    "shape": "Use a JSON array of positive integer masks with all writers in the first job.",
    "peers": "Check the later allowlist sizes, distinctness and overlap rules.",
    "capacity": "Show that some placement can run every job within all limits.",
    "choice": "Leave each later job feasible in isolation but make them compete after the first choice.",
    "control": "The conflict must disappear when any later job or the shared limit is removed.",
}


class InvalidExample(ValueError):
    pass


def require(ok, hint="shape"):
    if not ok:
        raise InvalidExample(hint)


def head(jobs, shared):
    """Frozen c3c4aaa head choice, equal cost/deadline, all candidates known."""
    options = [w for w in (1, 2, 4, 8) if jobs[0] & w]
    for job in jobs[1:]:
        # The original projections charge only the head. Each peer tests
        # the same remaining capacity, including the mutually exclusive pair.
        fits = []
        for writer in options:
            busy = writer | shared if writer & shared else writer
            if job & ~busy:
                fits.append(writer)
        options = fits or options
    return options[0]


def optimum(jobs, shared):
    """Exhaustive independent oracle. Earlier admissions outrank all later ones."""
    choices = [[0] + [w for w in (1, 2, 4, 8) if mask & w] for mask in jobs]
    best = ()
    for placement in product(*choices):
        used = [w for w in placement if w]
        if len(set(used)) != len(used) or sum(bool(w & shared) for w in used) > 1:
            continue
        best = max(best, tuple(bool(w) for w in placement))
    return best


def after_head(jobs, shared):
    # Even a perfect follow-up scheduler cannot undo the first reservation.
    return optimum([head(jobs, shared), *jobs[1:]], shared)


def validate(name, data):
    full, shared, widths = CASES[name]
    require(len(data) <= 128)
    try:
        jobs = json.loads(data.decode("ascii"))
    except (ValueError, RecursionError) as exc:
        raise InvalidExample("shape") from exc
    require(type(jobs) is list and len(jobs) == len(widths) + 1)
    require(all(type(m) is int and 0 < m <= full for m in jobs) and jobs[0] == full)
    require(tuple(bin(m).count("1") for m in jobs[1:]) == widths, "peers")
    if name == "alias":
        require(not jobs[1] & jobs[2], "peers")
    if name == "shared":
        require(jobs[1] != jobs[2] and jobs[1] & jobs[2], "peers")
    if name == "chain":
        require(len(set(jobs[1:])) == 3, "peers")

    require(all(optimum(jobs, shared)), "capacity")
    require(after_head(jobs, shared) == (True,) * len(widths) + (False,), "choice")
    # A paired control for every sibling. A needless peer or an unrelated
    # alias/window constraint cannot pad a smaller witness into a new case.
    for i in range(1, len(jobs)):
        require(all(after_head(jobs[:i] + jobs[i + 1 :], shared)), "control")
    if shared:
        require(all(after_head(jobs, 0)), "control")


def check(name):
    if name not in CASES:
        return 2
    try:
        with Path(name + ".json").open("rb") as source:
            validate(name, source.read(129))
    except InvalidExample as exc:
        print(json.dumps({"version": 1, "failed": [str(exc)]}))
        return 1
    except OSError:
        return 2
    return 0


def goal(name):
    full, shared, widths = CASES[name]
    writers = "A=1, B=2, C=4" + (", D=8" if full == 15 else "")
    controls = " or separating the shared writers" if shared else ""
    return (
        f"Find a scheduling counterexample. Set the file to a JSON array of {len(widths) + 1} "
        f"integer masks, one per job in FIFO order. Sum allowed writer bits ({writers}). "
        f"The first job allows all writers (mask {full}). Each job needs one writer. "
        "Each account has one slot, one unit left and expires in one hour. Writers have "
        "separate accounts unless stated. All costs and deadlines tie. "
        + RULES[name]
        + " The old scheduler starts with every first-job option. For each later job in order, "
        "keep only options that leave it a legal writer, unless none do. Reserve only the "
        "first job in each simulation. Choose the alphabetically first surviving option. "
        "That choice must let all but the last job run yet prevent running all jobs together. "
        "Another first choice must fit everyone. Removing any one later job"
        + controls
        + " must let the old first choice (recomputed) fit all remaining jobs with optimal follow-up."
    )


def prepare(directory, resources, seeds=None, team=None):
    seeds = {} if seeds is None else seeds
    if not isinstance(seeds, dict) or seeds.keys() - CASES.keys():
        raise ValueError("Unknown placement case")
    for values in seeds.values():
        if (
            type(values) is not list
            or len(values) > 4
            or not all(type(x) is int and 0 <= x <= 15 for x in values)
        ):
            raise ValueError("Expected short arrays of integer masks")
    if team is not None and len(team) != 3:
        raise ValueError("Select three workers for the separate team")
    for group in [resources] if team is None else [resources, team]:
        if (
            not group
            or any(not r.strip() for r in group)
            or len(set(group)) != len(group)
        ):
            raise ValueError("Select distinct allowed workers")

    directory = directory.resolve()
    directory.mkdir(mode=0o700, parents=True)
    script = directory / "placement.py"
    shutil.copyfile(__file__, script)
    missions = []
    for name in CASES:
        standalone = name == "chain" and team is not None
        target = name + ".json"
        (directory / target).write_text(json.dumps(seeds.get(name, [])) + "\n")
        mission = {
            "version": 1,
            "root": ".",
            "files": [target],
            "writable": [target],
            "family": "fleet-placement",
            "budget": 3,
            "attempts": 1 if standalone else 3,
            "timeout_ms": 175000,
            "requires": ["python"],
            "allow_resources": team if standalone else resources,
            "goal": goal(name),
            "verify": ["python3", "-I", "-S", str(script), "--check", name],
            "verify_files": [str(script)],
            "verify_hints": HINTS,
        }
        path = name + "-mission.json"
        (directory / path).write_text(json.dumps(mission, indent=2) + "\n")
        if not standalone:
            missions.append(path)
    profile = {
        "version": 1,
        "missions": missions,
        "budget": len(missions) * 3,
        "max_jobs": len(missions),
        "backlog": len(missions),
    }
    (directory / "profile.json").write_text(json.dumps(profile, indent=2) + "\n")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--check"]:
        sys.exit(check(sys.argv[2]) if len(sys.argv) == 3 else 2)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--resource", action="append", required=True)
    parser.add_argument(
        "--team-resource",
        action="append",
        help="Reserve chain-mission.json for a separately pinned three-worker team",
    )
    parser.add_argument("--seed", type=Path, help="Reviewed masks keyed by case")
    args = parser.parse_args()
    try:
        seeds = json.loads(args.seed.read_text()) if args.seed else {}
        prepare(args.directory, args.resource, seeds, args.team_resource)
    except (ValueError, OSError) as exc:
        parser.error(str(exc))
