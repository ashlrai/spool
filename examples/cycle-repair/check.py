"""Match the historical fix as data. Never compile or interpret a proposal."""

import hashlib
import json
import re
from pathlib import Path
import sys

EXPECTED = "51f4bdd259af20b2a78ef0be152b9bd18a1f7b6044596f01ff2c3e67b129f083"


SIGNATURES = {
    "unchanged": b'    let mut status = "already_passing";\n',
    "earned": (
        b'        if record.status == "verified" {\n            status = "verified";\n        }\n'
    ),
    "failure": (
        b'        if record.status == "failed" {\n'
        b'            status = "failed";\n'
        b"            break;\n"
        b"        }\n"
    ),
}


def swapped(fixed):
    # Distinct equalities on a single status cannot both match. Nothing
    # between these two blocks observes or modifies the accumulator.
    a, b = SIGNATURES["earned"], SIGNATURES["failure"]
    if fixed.count(a + b) != 1:
        raise ValueError("unexpected historical fixture")
    return fixed.replace(a + b, b + a)


def main():
    if sys.argv[1:] not in ([], ["--either-order"]):
        return 2
    try:
        fixed = Path(__file__).with_name("fixed.txt").read_bytes()
        candidate = Path("src/lab.rs").read_bytes()
    except OSError:
        return 2
    if hashlib.sha256(fixed).hexdigest() != EXPECTED:
        return 2
    if candidate == fixed or (sys.argv[1:] and candidate == swapped(fixed)):
        return 0

    # These signatures select helpful test cases. Only the complete byte
    # comparison above can accept the candidate.
    failed = [key for key, signature in SIGNATURES.items() if signature not in candidate]
    seen = re.findall(rb'record\.status\s*==\s*"([^"]*)"', candidate)
    if any(status not in (b"already_passing", b"verified", b"failed") for status in seen):
        failed.append("status-domain")
    if candidate.count(b"let mut ") > fixed.count(b"let mut "):
        failed.append("extra-state")
    if candidate == swapped(fixed):
        failed.append("order")
    print(json.dumps({"version": 1, "failed": failed[:4] or ["scope"]}))
    return 1


if __name__ == "__main__":
    sys.exit(main())
