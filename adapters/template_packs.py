#!/usr/bin/env python3
"""Check a shared pack of mission templates before using it.

    python3 -B template_packs.py PACK
    python3 -B template_packs.py PACK --install DIR --expect SHA256

A pack is a folder with pack.json, a manifest that gives its name, version,
author and license and lists its template missions with the check files each
one uses. Without --install the pack is only shown: what it claims, every
command its missions would run, every file they could write, and the sha256 of
the whole pack.

--install copies the pack into a new folder, and only the pack that was shown:
the hash is read again, so a changed file, a wrong hash or a folder that is
already there is refused, and so are links and paths outside the pack. No
command in the pack ever runs.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sys


class Refused(Exception):
    """A static reason only; the pack's own words stay in it."""


def require(ok, reason):
    if not ok:
        raise Refused(reason)


def encode(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))


def strings(value):
    return isinstance(value, list) and all(isinstance(word, str) and word for word in value)


def inside(root, base, name):
    """A path the pack names, resolved. It has to stay in the pack."""
    require(isinstance(name, str) and name and "\x00" not in name, "path_invalid")
    path = Path(name)
    candidate = path.resolve() if path.is_absolute() else (base / path).resolve()
    require(root == candidate or root in candidate.parents, "path_outside_pack")
    return candidate


def entries(root):
    """Every regular file in the pack. A link or a stranger is refused, and
    followlinks=False keeps the walk itself from leaving the pack.

    What Git keeps beside them differs from clone to clone and is no part of it."""
    found = []
    for here, dirs, names in os.walk(root):
        if Path(here) == root:
            dirs[:], names = ([name for name in all_ if name != ".git"] for all_ in (dirs, names))
        for name in dirs:
            require(not os.path.islink(os.path.join(here, name)), "link_in_pack")
        for name in names:
            path = os.path.join(here, name)
            require(not os.path.islink(path), "link_in_pack")
            require(os.path.isfile(path), "special_file_in_pack")
            found.append(Path(here, name).relative_to(root))
    return sorted(found)


def pack_sha256(root, names):
    hasher = hashlib.sha256()
    for name in names:
        data = (root / name).read_bytes()
        hasher.update(name.as_posix().encode() + b"\n")
        hasher.update(str(len(data)).encode() + b"\n" + data)
    return hasher.hexdigest()


def manifest(root):
    path = root / "pack.json"
    require(path.is_file() and not path.is_symlink(), "manifest_missing")
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (ValueError, UnicodeDecodeError):
        raise Refused("manifest_invalid")
    require(isinstance(data, dict), "manifest_invalid")
    for key in ("name", "version", "author"):
        require(isinstance(data.get(key), str) and data[key].strip(), "manifest_invalid")
    require(isinstance(data.get("license"), str) and data["license"].strip(), "license_missing")
    require(isinstance(data.get("missions"), list), "manifest_invalid")
    return data


def mission(root, entry):
    """One manifest entry: its mission file and check files, all inside the
    pack, then the commands and writable paths the mission asks for."""
    ident = entry.get("id") if isinstance(entry, dict) else None
    require(isinstance(entry, dict) and (ident is None or isinstance(ident, str))
            and isinstance(entry.get("mission"), str) and strings(entry.get("checks", [])),
            "manifest_invalid")
    path = inside(root, root, entry["mission"])
    require(path.is_file(), "file_missing")
    for name in entry.get("checks", []):
        require(inside(root, root, name).is_file(), "file_missing")
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (ValueError, UnicodeDecodeError):
        raise Refused("mission_invalid")
    require(isinstance(data, dict), "mission_invalid")
    base = inside(root, path.parent, data.get("root", "."))
    commands = []
    verify = data.get("verify", [])
    require(strings(verify), "mission_invalid")
    if verify:
        commands.append(verify)
    guards = data.get("guards", [])
    require(isinstance(guards, list), "mission_invalid")
    for guard in guards:
        require(isinstance(guard, dict) and strings(guard.get("verify")), "mission_invalid")
        commands.append(guard["verify"])
    writable = []
    for key in ("files", "writable", "verify_files"):
        values = data.get(key, [])
        require(strings(values), "mission_invalid")
        for name in values:
            place = inside(root, base, name)
            if key == "writable":
                writable.append(place.relative_to(root).as_posix())
    return dict(id=ident, file=path.relative_to(root).as_posix(),
                commands=commands, writable=writable)


def review(pack):
    """What the pack asks for and what it is made of. Nothing in it runs."""
    root = Path(pack)
    require(root.is_dir() and not root.is_symlink(), "pack_missing")
    root = root.resolve()
    names = entries(root)
    data = manifest(root)
    missions = []
    for entry in data["missions"]:
        item = mission(root, entry)
        row = dict(file=item["file"], commands=item["commands"], writable=item["writable"])
        if item["id"] is not None:
            row["id"] = item["id"]
        missions.append(row)
    return dict(version=1, status="reviewed",
                pack={key: data[key] for key in ("name", "version", "author", "license")},
                sha256=pack_sha256(root, names), file_count=len(names), missions=missions,
                commands=[command for item in missions for command in item["commands"]],
                writable=sorted({name for item in missions for name in item["writable"]}))


def run(args):
    if args.install is None:
        require(args.expect is None, "expect_needs_install")
    else:
        require(args.expect is not None, "expect_required")
        require(re.fullmatch(r"[0-9a-f]{64}", args.expect) is not None, "expect_invalid")
    report = review(args.pack)
    if args.install is not None:
        require(report["sha256"] == args.expect, "hash_mismatch")
        require(not os.path.lexists(args.install), "destination_exists")
        root = Path(args.pack).resolve()
        # Nobody was shown what `entries` leaves out, so it is not copied either.
        shutil.copytree(root, args.install,
                        ignore=lambda here, _: [".git"] if Path(here) == root else [])
        report = dict(report, status="installed", installed=str(Path(args.install)))
    return report


class Parser(argparse.ArgumentParser):
    def error(self, _):
        raise Refused("arguments_check_help")


def parse(argv):
    parser = Parser(prog="template_packs.py", allow_abbrev=False, description=__doc__)
    parser.add_argument("pack", help="Folder holding pack.json")
    parser.add_argument("--install", help="New folder to copy the checked pack into")
    parser.add_argument("--expect", help="The sha256 that showing the pack printed")
    return parser.parse_args(argv)


def main(argv=None):
    try:
        result = run(parse(sys.argv[1:] if argv is None else argv))
    except Exception as exc:
        reason = str(exc) if isinstance(exc, Refused) else "pack_unreadable"
        print(encode(dict(version=1, status="error", reason=reason)))
        return 2
    print(encode(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
