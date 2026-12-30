"""Read Devin CLI sessions. Only names, times and the project folder leave this file."""
import json
import os
import sqlite3
import sys
from pathlib import Path

LIMIT = 200


def stores(home):
    home = Path(home)
    data = Path(os.environ["XDG_DATA_HOME"]) if os.environ.get("XDG_DATA_HOME") else home / ".local/share"
    roots = [data / "devin", home / "Library/Application Support/devin"]
    if os.environ.get("APPDATA"):
        roots.append(Path(os.environ["APPDATA"]) / "devin")
    found = []
    for root in roots:
        for name in ("sessions.db", "cli_sessions.db"):
            path = root / "cli" / name
            if path.is_file() and not path.is_symlink():
                found.append(path)
    return found


def rows(path):
    try:
        db = sqlite3.connect(f"file:{path}?mode=ro", uri=True)
    except sqlite3.Error:
        return []
    try:
        cols = {row[1] for row in db.execute("PRAGMA table_info(sessions)")}
        if not {"id", "working_directory", "created_at", "last_activity_at"} <= cols:
            return []
        title = "title" if "title" in cols else "NULL"
        hidden = "hidden" if "hidden" in cols else "0"
        asked = (
            "SELECT id, working_directory, created_at, last_activity_at, "
            + title
            + " FROM sessions WHERE COALESCE("
            + hidden
            + ", 0) = 0 ORDER BY last_activity_at DESC LIMIT ?"
        )
        out = []
        for ident, cwd, since, seen, name in db.execute(asked, (LIMIT,)):
            if not isinstance(ident, str) or not ident or len(ident) > 128:
                continue
            if not isinstance(cwd, str) or not cwd:
                continue
            try:
                since, seen = int(since), int(seen)
            except (TypeError, ValueError):
                continue
            row = {"id": ident, "cwd": cwd, "since": since, "seen": seen}
            if isinstance(name, str) and name.strip():
                row["title"] = name.strip()[:200]
            out.append(row)
        return out
    except sqlite3.Error:
        return []
    finally:
        db.close()


def main():
    home = sys.argv[1] if len(sys.argv) > 1 else os.environ.get("HOME") or os.environ.get("USERPROFILE")
    if not home:
        print("[]")
        return
    seen, all_rows = set(), []
    for path in stores(home):
        for row in rows(path):
            if row["id"] in seen:
                continue
            seen.add(row["id"])
            all_rows.append(row)
    json.dump(all_rows, sys.stdout, separators=(",", ":"))


main()
