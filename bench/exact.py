"""Check the canonical small repair as data. Never execute a model proposal."""

from pathlib import Path
import sys

try:
    candidate = Path("solution.py").read_bytes()
    reference = Path(sys.argv[1]).read_bytes()
except (OSError, IndexError):
    raise SystemExit(2)

raise SystemExit(0 if candidate.rstrip(b"\n") == reference.rstrip(b"\n") else 1)
