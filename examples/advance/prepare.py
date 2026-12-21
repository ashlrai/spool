"""Prepare two dependent offline repairs and an initially green check."""

import json
import shutil
import sys
from pathlib import Path

SOURCE = """def fits(costs, limit):
    return sum(costs) < limit


def remaining(limit, used):
    return max(0, limit + used)
"""


def prepare(root):
    root.mkdir(parents=True)
    worker = root / "worker.py"
    shutil.copyfile(Path(__file__).resolve().parents[2] / "bench/worker.py", worker)
    (root / "solution.py").write_text(SOURCE, encoding="utf-8")

    def write(name, data):
        (root / name).write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")

    resource = dict(group="cpu", units=1, context_bytes=32768, probe=True,
                    command=["python3", "-I", "-S", str(worker), "quick"])
    write("pool.json", dict(version=1, default="quick", resources=dict(quick=resource),
          actions=dict(quick=dict(writer="quick")),
          groups=dict(cpu=dict(slots=1, limit=10, billing="local"))))
    missions = []
    # Compare exact approved variants. Never import or execute a proposed edit.
    variants = [SOURCE, SOURCE.replace(" < ", " <= ")]
    variants.extend([text.replace(" + ", " - ") for text in variants])
    for name, goal, accepted in [
        ("boundary", "Accept costs totaling at most the limit.", variants[1::2]),
        ("balance", "Return the remaining capacity.", variants[2:]),
        ("shape", "Preserve the signatures, formatting and clamping.", variants),
    ]:
        command = "import sys; sys.exit(0 if open('solution.py', 'rb').read() in " + repr(
            [text.encode() for text in accepted]) + " else 1)"
        missions.append(name + ".json")
        write(missions[-1], dict(version=1, family=name, goal=goal,
              root=".", files=["solution.py"], writable=["solution.py"],
              verify=["python3", "-I", "-S", "-c", command],
              budget=2, timeout_ms=5000))
    write("plan.json", dict(version=1, missions=missions, budget=2))


if __name__ == "__main__":
    prepare(Path(sys.argv[1]).resolve())
