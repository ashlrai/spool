#!/usr/bin/env python3
"""Convert one explicitly selected project note to a private team import packet.

No accounts, network requests, directory traversal, model calls or team edits.
See docs/team.md for the supported export subset and review steps.
"""

import argparse
import errno
import hashlib
import json
import math
import os
from pathlib import Path
import re
import stat
import sys
import unicodedata
import zipfile
import zlib


SOURCES = ("chatgpt", "claude-memory", "grok-bot", "instinct", "markdown", "text", "project")
PROJECT = ("AGENTS.md", "CLAUDE.md", "GEMINI.md", "GROK.md", "SPOOL.md", "CONTRIBUTING.md")
ARCHIVE_LIMIT = 32 * 1024 * 1024
JSON_LIMIT = 16 * 1024 * 1024
JSON_DEPTH = 128
JSON_INTEGER_DIGITS = 4300
TEXT_LIMIT = 256 * 1024
NOTE_LIMIT = 4096
TOPIC = re.compile(r"[a-z0-9][a-z0-9_-]{0,31}")
KEY = re.compile(r"[A-Za-z0-9][A-Za-z0-9_-]{0,63}")
REFERENCE = re.compile(r"[A-Za-z0-9][A-Za-z0-9_-]{0,127}")
JSON_TOKEN = re.compile(rb'"[^"\\]*(?:\\.[^"\\]*)*"(?:[^"\[\]{}]*"[^"\\]*(?:\\.[^"\\]*)*"){0,64}', re.DOTALL)
JSON_BRACKETS = bytes.maketrans(b"{}", b"[]")
JSON_OTHER = bytes(set(range(256)).difference(b"[]{}"))
ASCII_CONTROL = re.compile(r"[^\t\n\r -~]")
# Conservative guard for common accidentally pasted secrets. Never print
# a match or offer to bypass the guard. A human must still inspect the note.
SENSITIVE = re.compile(
    r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----"
    r"|(?<![a-z0-9])(?:sk-(?:ant-|proj-)?|github_pat_|gh[pousr]_|[sr]k_(?:live|test)_|whsec_|xox[abcdprs]-|xapp-|AIza|AKIA|ASIA|gl(?:pat|rt|dt|ft|ptt|cbt)-|xai-|hf_|npm_|pypi-|gocspx-|do[opr]_v1_)[a-z0-9_-]{10,}"
    r"|(?<![a-z0-9])ya29\.[a-z0-9_-]{10,}"
    r"|(?<![a-z0-9])[0-9]{8,10}:[a-z0-9_-]{35}(?!_*[a-z0-9-])"
    r"|(?<![a-z0-9])bearer\s+[a-z0-9._~+/-]{6,}|(?<![a-z0-9])basic\s+[a-z0-9+/]{16,}={0,2}"
    r"|(?<![a-z0-9])eyJ[a-z0-9_-]{6,}\.[a-z0-9_-]{5,}\.[a-z0-9_-]{5,}"
    r"|(?:[a-z][a-z0-9+.-]{0,20}:)?//[^\s/@]+@"
    r"|[?&](?:amp;)?sig="
    r"|(?:^|\n|:)[ \t]*_auth[ \t]*=[ \t]*[a-z0-9+/]{4,}"
    r"|;[ \t]*pwd[ \t]*="
    r"|<password(?:\s[^>]*)?>"
    r"|(?<![a-z0-9])(?:machine\s+\S+|default)\s+login\s+\S+\s+password\s+\S"
    r"|(?:<(?P<tag>[^<>]*?))?"
    r"(?P<label>authorization|set.cookie|cookie|password|passwd|passphrase|credentials?|private[ _-]?key|"
    r"api[ _-]?key|(?:access|account)[ _-]?key(?:_id)?|secret(?:[ _-]?key)?|token|session[ _-]?id|"
    r"signing[ _-]?key|client[ _-]?secret|recovery[ _-]?codes?|seed[ _-]?phrase)"
    r"""(?:[\s"'*_\x60\\\]]*(?:[:=]|\bis\b)|(?P<end>_*)(?:\s[^<>]*)?>(?:[^<]+|\s*<!\[CDATA\[[\s\S]+?\]\]>\s*)</(?P=tag)(?P=label)(?P=end)(?![\w.:-]))"""
    r"|(?:^|\s)ssh-(?:rsa|ed25519)\s+[a-z0-9+/]+"
    r"|(?<![a-z0-9])[0-9a-f]{32,}(?![a-z0-9])",
    re.IGNORECASE,
)
SPEAKER = re.compile(
    r"^[ \t]*(?:>[ \t]*)*(?:[-+*][ \t]+|[0-9]{1,9}[.)][ \t]+)?"
    r"(?:#{1,6}[ \t]+)?(?:[*_]{1,3})?"
    r"(?:user|assistant|system|developer|human|tool|chatgpt|claude|gemini|grok|instinct|you(?=(?:[*_]{1,3})?[ \t]+said))"
    r"(?:[*_]{1,3})?(?:[ \t]+said)?"
    r"(?:[*_]{1,3})?(?:[ \t]*:|[ \t]+#+[ \t]*$|[ \t]*$)", re.IGNORECASE | re.MULTILINE,
)


class Refused(Exception):
    """Static error codes only. Third-party source bytes must stay private."""


def require(ok, reason="unsupported_format"):
    if not ok:
        raise Refused(reason)


def only(items, reason):
    require(len(items) == 1, reason)
    return items[0]


def encode(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def decode(raw, keep=None, message=None):
    brackets = JSON_TOKEN.sub(b"", raw).translate(JSON_BRACKETS, JSON_OTHER)
    # Each pass removes the innermost level everywhere, so passes grow with depth, not size.
    for _ in range(JSON_DEPTH):
        if b"[]" not in brackets:
            break
        brackets = brackets.replace(b"[]", b"")
    # What is left is nested too deeply or never closed.
    require(b"[" not in brackets)

    # Marked hidden, so message metadata of this shape can never pass as visible.
    other = {"is_hidden": True}

    def unique(items):
        result = dict(items)
        require(len(result) == len(items), "duplicate_fields")
        # Only the chosen conversation is read. All others share one placeholder once parsed.
        if (keep is not None and "mapping" in result and isinstance(result.get("current_node"), str)
                and keep not in (result.get("id"), result.get("conversation_id"))):
            return other
        # The branch check needs only the id and parent of a node that was not chosen.
        if message is not None and "parent" in result and result.get("id") != message:
            result.pop("message", None)
        return result

    def finite(value):
        number = float(value)
        require(math.isfinite(number))
        return number

    def integer(value):
        require(len(value.lstrip("-")) <= JSON_INTEGER_DIGITS)
        return int(value)

    try:
        return json.loads(raw.decode("utf-8-sig"), object_pairs_hook=unique,
                          parse_float=finite, parse_int=integer,
                          parse_constant=lambda _: require(False))
    except (UnicodeDecodeError, ValueError):
        raise Refused("unsupported_format")


def safe_text(text):
    # Every character needs at least one byte, so refuse a long note before scanning it.
    require(len(text) <= NOTE_LIMIT, "select_shorter_note")
    ascii_only = text.isascii()
    if not text.isprintable():
        if ascii_only:
            require(not ASCII_CONTROL.search(text), "control_characters")
        elif not text.translate({9: None, 10: None, 13: None}).isprintable():
            for c in dict.fromkeys(text):
                if c not in "\t\n\r" and not " " <= c <= "~":
                    require(unicodedata.category(c) not in ("Cc", "Cf", "Cs", "Zl", "Zp"), "control_characters")
    require(text.strip(), "select_nonempty_note")
    encoded = None if ascii_only else text.encode()
    require(ascii_only or len(encoded) <= NOTE_LIMIT, "select_shorter_note")
    normalized = text if ascii_only else unicodedata.normalize("NFKC", text)
    require(not SENSITIVE.search(normalized), "sensitive_content")
    speakers = SPEAKER.finditer(normalized)
    require(next(speakers, None) is None or next(speakers, None) is None, "select_one_note")
    for match in re.finditer(r"[A-Za-z0-9+/_=-]{36,}", normalized):
        value = match[0]
        if re.search(r"[0-9]", value):
            seen = set()
            for c in value:
                if c not in seen:
                    seen.add(c)
                    require(len(seen) < 16, "sensitive_content")
    return encoded


def resolve_exact(path, reason):
    hint = reason + "_use_absolute_path_without_links"
    require(path.is_absolute(), hint)
    try:
        require(path.resolve(strict=True) == path, hint)
    except FileNotFoundError:
        raise Refused("source_path_missing_select_existing_file" if reason == "source_path"
                      else "output_folder_missing_choose_existing_folder")
    except PermissionError:
        raise Refused(("source_not_readable" if reason == "source_path" else "output_not_writable")
                      + "_check_permissions")
    except (OSError, ValueError, RuntimeError):
        raise Refused(reason)


def open_source(path, limit):
    resolve_exact(path, "source_path")
    try:
        info = path.lstat()
    except FileNotFoundError:
        raise Refused("source_changed")
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1,
            "not_regular_select_regular_file_without_hard_links")
    require(info.st_size > 0, "select_nonempty_note")
    require(info.st_size <= limit, "source_size_select_smaller_file")
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0) | getattr(os, "O_BINARY", 0)
    try:
        fd = os.open(path, flags)
    except FileNotFoundError:
        raise Refused("source_changed")
    except PermissionError:
        raise Refused("source_not_readable_check_permissions")
    except OSError as exc:
        if exc.errno in (errno.ELOOP, errno.ENOTDIR, getattr(errno, "EMLINK", None)):
            raise Refused("source_changed")
        raise
    try:
        stream = os.fdopen(fd, "rb")
    except BaseException:
        os.close(fd)
        raise
    return stream, info


def source_file(path, limit, member=None):
    stream, info = open_source(path, ARCHIVE_LIMIT if member else limit)
    with stream:
        current = os.fstat(stream.fileno())
        # On Windows, path stat can expose creation time as ctime while
        # descriptor stat exposes change time. Compare creation time at
        # open, then use the descriptor's own metadata for the read check.
        stamp = "st_birthtime_ns" if os.name == "nt" else "st_ctime_ns"
        require(os.path.samestat(info, current) and current.st_nlink == 1
                and info.st_size == current.st_size and info.st_mtime_ns == current.st_mtime_ns
                and getattr(info, stamp, info.st_ctime_ns) == getattr(current, stamp, current.st_ctime_ns),
                "source_changed")
        raw = archive_member(stream, member, limit) if member else stream.read(limit + 1)
        after = os.fstat(stream.fileno())
    require((member or len(raw) == current.st_size) and current.st_size == after.st_size
            and after.st_nlink == 1 and current.st_mtime_ns == after.st_mtime_ns
            and current.st_ctime_ns == after.st_ctime_ns, "source_changed")
    return raw


def archive_entries(stream):
    stream.seek(0, os.SEEK_END)
    size = stream.tell()

    def count(start, span):
        seen, carry = 0, b""
        stream.seek(start)
        while span:
            chunk = stream.read(min(65536, span))
            if not chunk:
                break
            span -= len(chunk)
            data = carry + chunk
            seen += data.count(b"PK\x01\x02")
            require(seen <= 4096, "archive_size")
            carry = data[-3:]

    if size >= 22:
        stream.seek(size - 22)
        tail = stream.read(22)
        if (tail.startswith(b"PK\x05\x06")
                and not int.from_bytes(tail[20:22], "little")):
            directory = int.from_bytes(tail[12:16], "little")
            offset = int.from_bytes(tail[16:20], "little")
            # zipfile follows a ZIP64 record instead of these fields.
            stream.seek(max(0, size - 42))
            if offset + directory == size - 22 and stream.read(4) != b"PK\x06\x07":
                entries = int.from_bytes(tail[10:12], "little")
                require(entries <= 4096, "archive_size")
                # An entry takes at least 46 bytes, so a shorter directory cannot exceed the cap.
                if directory >= 4097 * 46:
                    count(offset, directory)
                return entries
    width = min(size, 65536 + 22)
    base = size - width
    stream.seek(base)
    tail = stream.read(width)
    if b"PK\x05\x06" not in tail:
        # zipfile looks no further for an end record, so it refuses this file.
        return None
    start, span = 0, size
    entries = None
    # zipfile uses the last end record even if its comment does not fit, so trust no earlier one.
    pos = tail.rfind(b"PK\x05\x06")
    directory = int.from_bytes(tail[pos + 12:pos + 16], "little")
    offset = int.from_bytes(tail[pos + 16:pos + 20], "little")
    comment = int.from_bytes(tail[pos + 20:pos + 22], "little")
    zip64 = pos < 20 or tail.startswith(b"PK\x06\x07", pos - 20)
    # Trust a ZIP64 record only right before its locator, where every zipfile version reads it.
    record = pos - 76
    if pos + 22 + comment == len(tail) and (not zip64 or (
            record >= 0 and tail.startswith(b"PK\x06\x06", record)
            and int.from_bytes(tail[pos - 12:pos - 4], "little") == base + record)):
        finish = base + pos
        if zip64:
            finish = base + record
            directory = int.from_bytes(tail[record + 40:record + 48], "little")
        start = max(0, finish - directory)
        span = finish - start
        if not zip64 and offset + directory == finish:
            entries = int.from_bytes(tail[pos + 10:pos + 12], "little")
            require(entries <= 4096, "archive_size")
        if span < 4097 * 46:
            return entries
    count(start, span)
    return entries


def archive_member(stream, name, limit):
    # Read one regular member in memory. Never unpack, open a nested ZIP,
    # follow a link or interpret member names as local paths.
    # Cap directory entries before constructing Python ZipInfo objects.
    expected = archive_entries(stream)
    with zipfile.ZipFile(stream) as archive:
        members = archive.infolist()
        require(expected is None or len(members) == expected, "unsupported_format")
        matches = (entry for entry in members if entry.filename == name)
        item = next(matches, None)
        require(item is not None and next(matches, None) is None, "select_one_member")
        require(item.orig_filename == name and not item.is_dir()
                and stat.S_IFMT(item.external_attr >> 16) in (0, stat.S_IFREG)
                and not (item.external_attr & 0x10)
                and not item.flag_bits & 1 and item.compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED),
                "unsupported_member_select_regular_unencrypted_stored_or_deflated_file")
        require(item.file_size > 0, "select_nonempty_note")
        require(item.file_size <= limit, "source_size_select_smaller_file")
        require(0 < item.compress_size <= ARCHIVE_LIMIT, "source_size")
        # Bytes missing from the archive can place a member before the start of the file.
        require(item.header_offset >= 0)
        with archive.open(item) as stream:
            data = stream.read(limit + 1)
        require(len(data) == item.file_size, "source_size")
        return data


def read_source(args):
    path = Path(args.input)
    limit = JSON_LIMIT if args.source == "chatgpt" else TEXT_LIMIT
    member = args.member
    if path.suffix.lower() == ".zip":
        require(args.source in ("chatgpt", "claude-memory"), "unsupported_archive")
        require(member, "member_required_use_member_with_exact_zip_path")
        require(len(member) <= 512 and all(p not in ("", ".", "..") for p in member.split("/"))
                and "\\" not in member and ":" not in member and member.isprintable(), "invalid_member")
        name = member.split("/")[-1]
    else:
        require(member is None, "member_requires_zip_input_or_remove_member")
        name = path.name
    if args.source == "chatgpt":
        require(re.fullmatch(r"conversations(?:[-_]?[0-9]+)?\.json", name),
                "conversation_file_select_conversations_json_or_numbered_conversations_json")
    elif args.source == "project":
        require(name in PROJECT, "project_file_select_" + "_or_".join(Path(p).stem for p in PROJECT) + "_md")
    else:
        allowed = {"markdown": (".md",), "text": (".txt",)}.get(args.source, (".md", ".txt"))
        require(Path(name).suffix.lower() in allowed,
                "text_file_select_" + "_or_".join(end[1:] for end in allowed) + "_file")
    try:
        return source_file(path, limit, member)
    # zipfile raises ValueError, not BadZipFile, for a member name it cannot decode.
    except (zipfile.BadZipFile, zlib.error, ValueError, EOFError, NotImplementedError):
        raise Refused("unsupported_format")


def chatgpt(raw, args):
    # Support the exported conversation mapping, never HTML, archived
    # assistant state, tool payloads, hidden branches or session stores.
    rows = decode(raw, args.conversation, args.message)
    require(isinstance(rows, list) and 0 < len(rows) <= 8192)
    matches = []
    for row in rows:
        require(isinstance(row, dict))
        if len(matches) < 2 and args.conversation in (row.get("id"), row.get("conversation_id")):
            # Two matches prove ambiguity; still validate every remaining row.
            matches.append(row)
    row = only(matches, "select_one_conversation")
    require(all(row.get(key) in (None, args.conversation) for key in ("id", "conversation_id")),
            "ambiguous_conversation")
    project = row.get("project_id")
    gizmo = row.get("gizmo_id")
    if isinstance(gizmo, str) and gizmo.startswith("g-p-"):
        require(project in (None, gizmo), "project_mismatch")
        project = gizmo
    require(project == args.project, "project_mismatch")
    nodes = row.get("mapping")
    require(isinstance(nodes, dict) and 0 < len(nodes) <= 16384 and "current_node" in row)
    seen, selected = set(), None
    current = row["current_node"]
    while current is not None:
        require(isinstance(current, str) and current not in seen, "invalid_branch")
        seen.add(current)
        try:
            node = nodes[current]
        except KeyError:
            raise Refused("invalid_branch")
        require(isinstance(node, dict) and node.get("id") == current and "parent" in node)
        if current == args.message:
            selected = node.get("message")
        current = node["parent"]
    require(isinstance(selected, dict) and selected.get("id") == args.message, "select_active_message")
    author = selected.get("author")
    role = author.get("role") if isinstance(author, dict) else None
    meta = selected.get("metadata", {})
    require(role in ("user", "assistant") and selected.get("recipient") == "all"
            and selected.get("status") == "finished_successfully" and selected.get("channel") in (None, "final")
            and isinstance(meta, dict)
            and all(data.get(flag, False) is False for data in (selected, meta)
                    for flag in ("is_visually_hidden_from_conversation", "is_hidden", "is_redacted",
                                 "is_user_system_message"))
            and all(not data.get(field) for data in (selected, meta)
                    for field in ("attachments", "tool_calls")), "visible_text_only")
    content = selected.get("content")
    pieces = content.get("parts") if isinstance(content, dict) else None
    require(isinstance(content, dict) and content.get("content_type") == "text" and isinstance(pieces, list)
            and 1 <= len(pieces) <= 64 and all(isinstance(p, str) for p in pieces), "visible_text_only")
    return "chatgpt-" + role, "\n".join(pieces)


def section(lines, title):
    start = depth = end = None
    fence, inset = None, 0
    known = top = 0
    # An equals-sign line that did not end the section is plain text.
    text = (r" {0,3}(?!(?:\*[ \t]*){3,}$|(?:_[ \t]*){3,}$|(?:-[ \t]*){3,}$"
            r"|#{1,6}(?:[ \t]|$)|>|[-+*][ \t]|[0-9]{1,9}[.)][ \t]|-+[ \t]*$|`{3}|~{3})[^ \t]")
    # Only the first line of a heading is limited to three spaces of indentation.
    wrap = r"[ \t]*" + text
    item = r" {0,3}(?:>|[-+*][ \t]|[0-9]{1,9}[.)][ \t])" + text
    for i, line in enumerate(lines):
        require("<!--" not in line, "unsupported_format")
        if "<" in line:
            require(not re.search(r"<(?:script|pre|style|textarea)(?:\s|/?>|$)", line, re.IGNORECASE),
                    "unsupported_format")
        stripped = line.lstrip(" ")
        # A line left of its list item ends that item and the fence inside it.
        if fence is not None and inset:
            wide = line.expandtabs(4) if "\t" in line else line
            if wide.strip(" ") and len(wide) - len(wide.lstrip(" ")) < inset:
                fence = None
        marker = None
        if stripped.startswith(("```", "~~~")):
            if len(line) - len(stripped) <= (3 if fence is None else inset + 3):
                marker = re.match(r"(`{3,}|~{3,})(.*)$", stripped)
        elif fence is None and ("```" in stripped or "~~~" in stripped):
            marker = re.match(r" {0,3}(?:[-+*]|[0-9]{1,9}[.)]) {1,4}(`{3,}|~{3,})(.*)$", line)
        if marker:
            mark = marker[1]
            if fence is None:
                # Backticks closed on the same line are inline code, not a fence.
                if mark[0] == "~" or "`" not in marker[2]:
                    fence, inset = mark, marker.start(1)
            elif mark.startswith(fence) and not marker[2].strip(" \t"):
                fence = None
            continue
        if fence is not None:
            continue
        # A fence mark inside a raw XML block is no fence and could hide the next heading.
        require(not stripped.startswith(("<?", "<!")), "unsupported_format")
        if stripped.startswith("#"):
            match = re.fullmatch(r" {0,3}(#{1,6})(?:[ \t]+(.*))?", line)
            if match:
                # Closing marks after a space are not part of the title.
                label = (match[2] or "").strip(" \t")
                if label.endswith("#"):
                    label = re.sub(r"(?:^|[ \t])#+$", "", label).rstrip(" \t")
                level = len(match[1])
                if start is not None and end is None and level <= depth:
                    end = i
                if (label or None) == title:
                    require(start is None, "select_one_heading")
                    start, depth = i, level
        elif (i and start is not None and end is None and stripped.startswith(("=", "-"))
              and (1 if stripped[0] == "=" else 2) <= depth):
            # An underlined heading also ends a section, but has no selectable title.
            underline = len(line) - len(stripped) <= 3 and not stripped.rstrip(" \t").strip(stripped[0])
            if underline and re.match(wrap, lines[i - 1]):
                first = i - 1
                while first and lines[first - 1] and re.match(wrap, lines[first - 1]):
                    first -= 1
                    # An earlier walk already found where this text starts.
                    if first == known:
                        first = top
                known, top = i - 1, first
                # Text that continues a list item or quote is no heading, so the line is a divider.
                if not lines[first - 1] or not re.match(item, lines[first - 1]):
                    # Indented code before the text is not part of the heading.
                    end = next((n for n in range(first, i) if re.match(text, lines[n])), None)
    require(start is not None, "select_one_heading")
    return lines[start:len(lines) if end is None else end]


def line_bounds(spec):
    bounds = re.fullmatch(r"([1-9][0-9]{0,5})-([1-9][0-9]{0,5})", spec)
    require(bounds, "invalid_lines_use_start_hyphen_end_with_line_numbers_from_1")
    start, end = int(bounds[1]), int(bounds[2])
    require(start <= end, "invalid_lines_start_after_end_choose_start_before_end")
    return start, end


def check_selection(args):
    if args.source == "chatgpt":
        require(all(isinstance(v, str) and REFERENCE.fullmatch(v) for v in (args.conversation, args.message)),
                "select_conversation_and_message")
        require(args.project is None or REFERENCE.fullmatch(args.project), "project_mismatch")
    else:
        require(args.conversation is None and args.project is None and args.message is None, "invalid_selection")
    if args.lines is not None:
        return line_bounds(args.lines)
    elif args.heading is not None:
        require(0 < len(args.heading) <= 128 and args.heading.isprintable(), "invalid_heading")


def selected_text(args, raw, bounds=None):
    if args.source == "chatgpt":
        source, text = chatgpt(raw, args)
    else:
        source = args.source
        if source == "project":
            source += "-" + Path(args.input).stem.lower()
        try:
            text = raw.decode("utf-8-sig")
        except UnicodeDecodeError:
            raise Refused("unsupported_format")
    if "\r" in text:
        text = text.replace("\r\n", "\n").replace("\r", "\n")
    # Only a line or heading selector needs each line.
    if args.lines is not None:
        start, end = bounds if bounds is not None else line_bounds(args.lines)
        # Stop splitting once the selected range ends.
        lines = text.split("\n", end)
        # A final newline ends the last line; it does not start another one.
        require(end <= len(lines) - (not lines[-1]), "invalid_lines_end_beyond_file_end_select_existing_lines")
        text = "\n".join(lines[start - 1:end])
    elif args.heading is not None:
        text = "\n".join(section(text.split("\n"), args.heading))
    note = text.strip(" \t\r\n")
    encoded = safe_text(note)
    return source, note, encoded


def check_output(path):
    require(path.suffix == ".json" and "\x00" not in path.name
            and all(piece.lower() not in (".spool", ".git") for piece in path.parts),
            "output_path_use_json_file_name_outside_spool_and_git_folders")
    resolve_exact(path.parent, "output_path")
    require(path.parent.is_dir(), "output_path")


def write_packet(path, packet):
    check_output(path)
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0)
    try:
        fd = os.open(path, flags, 0o600)
    except FileExistsError:
        raise Refused("output_exists_choose_new_path")
    except PermissionError:
        raise Refused("output_not_writable_check_permissions")
    except OSError as exc:
        require(exc.errno != errno.EROFS, "output_read_only_choose_writable_folder")
        require(exc.errno != errno.ENAMETOOLONG, "output_path_too_long_use_shorter_file_name")
        if exc.errno in (errno.ENOSPC, getattr(errno, "EDQUOT", errno.ENOSPC)):
            raise Refused("output_full_free_space_and_retry")
        raise
    target = None
    try:
        target = os.fdopen(fd, "wb")
        with target:
            view = memoryview(packet + b"\n")
            while view:
                count = target.write(view)
                if not count:
                    raise OSError("incomplete packet write")
                view = view[count:]
            target.flush()
            os.fsync(target.fileno())
    except BaseException as exc:
        if target is None:
            os.close(fd)
        try:
            os.unlink(path)
        except OSError:
            pass
        if isinstance(exc, OSError) and exc.errno in (errno.ENOSPC, getattr(errno, "EDQUOT", errno.ENOSPC)):
            raise Refused("output_full_free_space_and_retry")
        raise


def convert(args):
    require(TOPIC.fullmatch(args.topic),
            "invalid_topic_use_1_to_32_lowercase_letters_digits_hyphens_or_underscores_starting_with_letter_or_digit")
    require(KEY.fullmatch(args.author),
            "invalid_author_use_1_to_64_letters_digits_hyphens_or_underscores_starting_with_letter_or_digit")
    if not re.fullmatch(r"[a-f0-9]{32}", args.topic):
        safe_text(args.topic)
    # Spool can assign a 32-hex-character opaque alias to an observed
    # member or a worker whose resource name cannot be a team member ID.
    if not re.fullmatch(r"(?:gb|w)-[a-f0-9]{32}", args.author):
        safe_text(args.author)
    if args.out is not None:
        require(args.expect is not None, "review_required_preview_without_out")
        check_output(Path(args.out))
        # An existing packet can never be replaced, so do not read the source again.
        require(not os.path.lexists(args.out), "output_exists_choose_new_path")
    else:
        require(args.expect is None, "expect_requires_output_add_out_with_new_json_path")
    bounds = check_selection(args)
    raw = read_source(args)
    source, text, encoded = selected_text(args, raw, bounds)
    # The contributor supplies a stable public topic. Re-importing a changed
    # note uses the native team's pool- and revision-bound edit review.
    key = f"ctx-{source}-{args.topic}"
    if args.source == "chatgpt":
        # Preserve distinction between messages under the same topic
        # without publishing an account, project or conversation ID.
        key += "-" + digest(encode([args.project, args.conversation, args.message]))[:8]
    packet = dict(version=1, agents=[], memories=[dict(id=key, author=args.author, source=source, text=text)])
    selection = {k: getattr(args, k) for k in ("source", "member", "conversation", "project",
                                               "message", "heading", "lines")}
    packet_raw = encode(packet)
    checksum = digest(encode(["spool-context-v1", digest(raw), selection, None])[:-5]
                      + packet_raw + b"]")
    if encoded is None:
        encoded = text.encode()
    result = dict(version=1, status="preview", preview_sha256=checksum,
                  memories=[dict(id=key, source=source, author=args.author, bytes=len(encoded),
                                 sha256=digest(encoded))])
    if args.expect is not None:
        require(args.expect == checksum, "changed_since_preview_review_again")
        write_packet(Path(args.out), packet_raw)
        result["status"] = "written"
    return result


class Parser(argparse.ArgumentParser):
    def error(self, _):
        raise Refused("arguments_check_help")


def parse(argv):
    parser = Parser(prog="context_import.py", allow_abbrev=False, description=__doc__)
    parser.add_argument("--source", choices=SOURCES, required=True)
    parser.add_argument("--input", required=True, help="Absolute path to one regular file")
    parser.add_argument("--topic", required=True, help="Public note slug, up to 32 lowercase ID characters")
    parser.add_argument("--author", default="operator", help="Existing team contributor ID")
    parser.add_argument("--member", help="Exact member in a selected export ZIP")
    parser.add_argument("--conversation", help="Exact ChatGPT conversation ID")
    parser.add_argument("--project", help="Exact ChatGPT project ID when present")
    parser.add_argument("--message", help="One active ChatGPT message ID")
    selector = parser.add_mutually_exclusive_group()
    selector.add_argument("--heading", help="One exact Markdown heading without its leading # marks")
    selector.add_argument("--lines", help="Inclusive line range, such as 3-9")
    parser.add_argument("--expect", help="Reviewed preview SHA-256")
    parser.add_argument("--out", help="Absolute path for a new JSON team packet")
    return parser.parse_args(argv)


def main():
    try:
        result = convert(parse(sys.argv[1:]))
    except Exception as exc:
        reason = str(exc) if isinstance(exc, Refused) else "source_or_output_unavailable"
        print(encode(dict(version=1, status="error", reason=reason)).decode())
        return 2
    print(encode(result).decode())
    return 0


if __name__ == "__main__":
    sys.exit(main())
