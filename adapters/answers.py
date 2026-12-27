#!/usr/bin/env python3
"""Read what a persistent agent answered in Messages on this Mac.

Standard input names each talk by its address and the second it began. Only a talk
between two with one of these addresses is read, only what the other side wrote, and
only since then. The database is opened for reading alone, so nothing beside it is
made or changed either. An address never leaves this program: a talk is named by its
place in the list.
"""
import errno
import json
import os
from pathlib import Path
import sqlite3
import sys
from urllib.parse import quote

# Messages counts from the first second of 2001.
EPOCH = 978_307_200
MOST = 100
LONG = 4000
QUERY = """
SELECT m.guid, m.text, m.attributedBody,
       CASE WHEN m.date > 100000000000 THEN m.date / 1000000000 ELSE m.date END + ? AS at
  FROM chat c
  JOIN chat_message_join j ON j.chat_id = c.ROWID
  JOIN message m ON m.ROWID = j.message_id
 WHERE c.style = 45 AND lower(c.chat_identifier) = lower(?)
   AND m.is_from_me = 0 AND coalesce(m.item_type, 0) = 0
   AND coalesce(m.associated_message_type, 0) = 0 AND at >= ?
 ORDER BY CASE WHEN m.date > 100000000000 THEN m.date ELSE m.date * 1000000000 END DESC,
          m.ROWID DESC LIMIT ?
"""


def body(blob):
    """The plain text of a message that newer systems keep only with its looks.

    It is an archive of an attributed string, and its first string is the text: the
    class, a few bytes, `+`, the length and the letters.
    """
    start = blob.find(b"NSString")
    at = blob.find(b"\x84\x01+", start + 8, start + 20) if start >= 0 else -1
    if at < 0:
        return ""
    at += 3
    size, wide = blob[at:at + 1], {b"\x81": 2, b"\x82": 4}
    at += 1
    if size in wide:
        size, at = blob[at:at + wide[size]], at + wide[size]
    size = int.from_bytes(size, "little")
    text = blob[at:at + size]
    return text.decode("utf-8", "replace") if len(text) == size else ""


def connect(path):
    """Open it so that not even a lock file appears beside it."""
    # What was written last may still be in the log beside it. That needs the index of
    # the log, which is there as long as the log is.
    log = Path(str(path) + "-wal")
    waits = log.exists() and log.stat().st_size > 0
    how = "mode=ro&readonly_shm=1" if waits else "mode=ro&immutable=1"
    db = sqlite3.connect("file:" + quote(str(path)) + "?" + how, uri=True, timeout=5)
    db.execute("PRAGMA query_only = 1")
    return db


def read(path, talks):
    try:
        with open(path, "rb"):
            pass
    except OSError as error:
        closed = error.errno in (errno.EPERM, errno.EACCES)
        return {"state": "closed" if closed else "missing", "lines": []}
    lines = []
    db = connect(path)
    try:
        for place, talk in enumerate(talks):
            rows = db.execute(QUERY, (EPOCH, talk["address"], talk["since"], MOST)).fetchall()
            for guid, text, blob, at in reversed(rows):
                # One with only a picture has a letter that stands for it.
                text = (text or body(blob or b"")).replace("\ufffc", "").strip()
                if text:
                    lines.append({"talk": place, "guid": guid, "at": at, "text": text[:LONG]})
    finally:
        db.close()
    return {"state": "open", "lines": lines}


def main():
    path = Path(os.path.expanduser("~")) / "Library/Messages/chat.db"
    try:
        out = read(path, json.load(sys.stdin)["talks"])
    except (sqlite3.Error, OSError, ValueError, KeyError) as error:
        # Its words could hold a path, so only its kind is told.
        out = {"state": "failed", "why": type(error).__name__, "lines": []}
    json.dump(out, sys.stdout)


if __name__ == "__main__":
    main()
