"""Make an isolated local Spool mission in a new directory."""

import argparse
import json
from pathlib import Path
import shutil
import sys

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("directory", type=Path)
folder = parser.parse_args().directory
try:
    folder.mkdir(mode=0o700)
except FileExistsError:
    parser.error("Choose a new directory. The previous run was left alone.")

source = Path(__file__).resolve().parent
shutil.copyfile(source / "mapping.json", folder / "mapping.json")
python = [sys.executable, "-I", "-B", "-S"]
pool = {
    "version": 1,
    "groups": {"cpu": {"billing": "local", "slots": 1, "limit": 1}},
    "resources": {"script": {
        "group": "cpu", "units": 1, "context_bytes": 32768,
        "command": python + [str(source / "writer.py")],
    }},
    "actions": {"repair": {"writer": "script"}},
    "default": "repair",
}
mission = {
    "version": 1,
    "family": "pos-stock",
    "goal": "Count each sale or return once, even when its delivery is retried.",
    "root": ".",
    "files": ["mapping.json"],
    "writable": ["mapping.json"],
    "verify": python + [str(source / "replay.py")],
    "verify_files": [str(source / "replay.py"), str(source / "deliveries.csv")],
    "budget": 1, "attempts": 1, "timeout_ms": 15000,
}
for name, data in (("pool", pool), ("mission", mission)):
    (folder / (name + ".json")).write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
