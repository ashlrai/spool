#!/usr/bin/env python3
"""Convert one explicitly selected project note to a private team import packet.

No accounts, network requests, directory traversal, model calls or team edits.
See docs/team.md for the supported export subset and review steps.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import struct
import sys
import unicodedata
import zipfile
import zlib


SOURCES = ("chatgpt", "claude-memory", "grok-bot", "instinct", "markdown", "text", "project")
PROJECT = ("AGENTS.md", "CLAUDE.md", "GEMINI.md", "GROK.md", "SPOOL.md", "CONTRIBUTING.md")
ARCHIVE_LIMIT = 32 * 1024 * 1024
JSON_LIMIT = 16 * 1024 * 1024
JSON_DEPTH = 128
TEXT_LIMIT = 256 * 1024
NOTE_LIMIT = 4096
TOPIC = re.compile(r"[a-z0-9][a-z0-9_-]{0,31}")
KEY = re.compile(r"[A-Za-z0-9][A-Za-z0-9_-]{0,63}")
REFERENCE = re.compile(r"[A-Za-z0-9][A-Za-z0-9_-]{0,127}")
JSON_TOKEN = re.compile(rb'(?:"[^"\\]*(?:\\.[^"\\]*)*"|[^"\[\]{}]+(?![^"\[\]{}]))*(?:([\[{])|([\]}]))', re.DOTALL)
# Joined emoji and Persian need the first two, and a soft hyphen says where a word may break.
JOINERS = re.compile("[\u200c\u200d\u00ad\u180b-\u180d\u180f\ufe00-\ufe0f\U000e0100-\U000e01ef]")
# What is no letter counts as a word of one.
WORD = re.compile(r"[A-Z]?[a-z]+|[A-Z]+|.")
# Conservative guard for common accidentally pasted secrets. Never print
# a match or offer to bypass the guard. A human must still inspect the note.
SENSITIVE = re.compile(
    r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----"
    r"|(?:\b|_)(?:sk-(?:ant-|proj-)?|github_pat_|gh[pousr]_|[sr]k_(?:live|test)_|whsec_|xox[abcdprs]-|xapp-|AIza|AKIA|ASIA|gl(?:pat|rt|dt|ft|ptt|cbt)-|xai-|hf_)[a-z0-9_-]{10,}"
    r"|\b(?:bot)?[0-9]{8,10}:[a-z0-9_-]{35}(?![a-z0-9_-])"
    r"|\bbearer\s+[a-z0-9._~+/-]{6,}|\bbasic\s+[a-z0-9+/]{16,}={0,2}"
    r"|\beyJ[a-z0-9_-]{6,}\.[a-z0-9_-]{5,}\.[a-z0-9_-]{5,}"
    r"|//[^\s/]*:[^\s/]+@"
    r"|(?:authorization|set.cookie|cookie|password|passwd|pass[ _-]?(?:phrase|code)|credentials?|private[ _-]?key|"
    r"api[ _-]?key|access[ _-]?key(?:[ _-]?id)?|secret(?:[ _-]?key)?|token|session[ _-]?id|"
    r"signing[ _-]?key|client[ _-]?secret|recovery[ _-]?codes?|seed[ _-]?phrase)"
    r"""[\s"'*_\x60]*(?:[:=]|\bis\b)"""
    r"|(?:^|\s)ssh-(?:rsa|ed25519)\s+[a-z0-9+/]+"
    r"|\b[0-9a-f]{32,}\b",
    re.IGNORECASE,
)
SPEAKER = re.compile(
    r"^(?P<marks>(?:[ \t>]|(?:[-+*]|[0-9]{1,9}[.)])[ \t])*)(?P<heading>#{1,6}[ \t]+)?[*_]{0,3}"
    r"(?P<name>user|assistant|system|developer|human|tool|"
    r"chatgpt|claude(?:[ \t]+code)?|codex|devin|gemini|grok|instinct|you(?=[ \t]+said))"
    r"(?:[ \t]+said)?"
    r"(?:[*_]{1,3})?(?:[ \t]*:|(?(heading)(?:[ \t]+#+)?)[ \t]*$)", re.IGNORECASE | re.MULTILINE,
)
PEOPLE = {"human", "user", "you"}
# Roles that neither ask nor answer.
OTHERS = {"developer", "system", "tool"}


class Refused(Exception):
    """Static error codes only. Third-party source bytes must stay private."""


def require(ok, reason="unsupported_format"):
    if not ok:
        raise Refused(reason)


def only(items, missing, reason):
    require(items, missing)
    require(len(items) == 1, reason)
    return items[0]


def encode(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def decode(raw):
    depth, pos = 0, 0
    while True:
        match = JSON_TOKEN.match(raw, pos)
        if match is None:
            break
        if match.lastindex == 1:
            depth += 1
            require(depth <= JSON_DEPTH, "unsupported_format")
        elif depth:
            depth -= 1
        pos = match.end()

    def unique(items):
        result = dict(items)
        require(len(result) == len(items), "duplicate_fields")
        return result

    try:
        return json.loads(raw.decode("utf-8-sig"), object_pairs_hook=unique,
                          parse_constant=lambda _: require(False))
    except (UnicodeDecodeError, ValueError):
        raise Refused("unsupported_format")


def high_entropy(value):
    return len(value) >= 36 and re.search(r"[0-9]", value) is not None and len(set(value)) >= 16


def path_like(value):
    """Whether it has slashes and consists of words, a number only at the end of one. In a key
    small letters, capitals and digits take turns, so nearly all of its words are too short."""
    if "/" not in value:
        return False
    odd = [piece for piece in re.split("[/_-]", value)
           if any(len(word) < 3 for word in WORD.findall(piece.rstrip("0123456789")))]
    # A path has a few such as `db` and `e2e`. More of them could be the groups of a code.
    return max(map(len, odd), default=0) <= 5 and len("".join(odd)) * 4 <= len(value)


def several_turns(text):
    """Whether it has more than one turn of a chat. Lists, quotes and headings also say who does what,
    so two names are no chat there before one comes back or a person and an agent both speak."""
    names, plain = set(), 0
    for line in SPEAKER.finditer(text):
        name = " ".join(line["name"].lower().split())
        plain += not (line["heading"] or line["marks"].strip())
        if name in names or plain == 2:
            return True
        names.add(name)
        if names & PEOPLE and names - PEOPLE - OTHERS:
            return True
    return False


def safe_text(text):
    # Every character needs at least one byte, so refuse a long note before scanning it.
    require(len(text) <= NOTE_LIMIT, "select_shorter_note")
    size = len(text)
    ascii_only = True
    joined = False
    seen = {}
    # Skip printable ASCII and allowed whitespace.
    for run in re.finditer(r"[^\t\n\r\x20-\x7e]+", text):
        ascii_only = False
        if not joined:
            joined = JOINERS.search(run[0]) is not None
        for c in run[0]:
            extra = seen.get(c)
            if extra is None:
                require(unicodedata.category(c) not in ("Cc", "Cf", "Cs", "Co") or JOINERS.match(c),
                        "control_characters")
                code = ord(c)
                require(not (0xfdd0 <= code <= 0xfdef or (code & 0xffff) in (0xfffe, 0xffff)),
                        "control_characters")
                extra = 1 if code < 2048 else 2 if code < 65536 else 3
                seen[c] = extra
            size += extra
    unjoined = JOINERS.sub("", text) if joined else text
    require(unjoined.strip(), "select_nonempty_note")
    require(size <= NOTE_LIMIT, "select_shorter_note")
    normalized = text if ascii_only else unicodedata.normalize("NFKC", text)
    require(not SENSITIVE.search(normalized), "sensitive_content")
    if len(unjoined) != len(text):
        # Nobody sees them, so they must not hide a key either.
        normalized = JOINERS.sub("", normalized)
        require(not SENSITIVE.search(normalized), "sensitive_content")
    # A second speaker can only match after a newline.
    if "\n" in normalized:
        require(not several_turns(normalized), "select_one_note")
    for match in re.finditer(r"[A-Za-z0-9+/_=-]{36,}", normalized):
        value = match[0]
        # Splitting cannot add length, digits or distinct characters.
        if high_entropy(value):
            require(path_like(value) and not any(map(high_entropy, value.split("/"))), "sensitive_content")


def resolve_exact(path, reason):
    try:
        require(path.is_absolute() and path.resolve(strict=True) == path, reason)
    except (OSError, RuntimeError, ValueError):
        raise Refused(reason)


def source_file(path, limit, member=None):
    resolve_exact(path, "source_path")
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, "not_regular")
    require(0 < info.st_size <= (ARCHIVE_LIMIT if member else limit), "source_size")
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0) | getattr(os, "O_BINARY", 0)
    with os.fdopen(os.open(path, flags), "rb") as stream:
        current = os.fstat(stream.fileno())
        # On Windows, path stat can expose creation time as ctime while
        # descriptor stat exposes change time. Compare creation time at
        # open, then use the descriptor's own metadata for the read check.
        stamp = "st_birthtime_ns" if os.name == "nt" else "st_ctime_ns"
        require(os.path.samestat(info, current) and stat.S_ISREG(current.st_mode)
                and current.st_nlink == 1 and info.st_size == current.st_size
                and info.st_mtime_ns == current.st_mtime_ns
                and getattr(info, stamp, info.st_ctime_ns) == getattr(current, stamp, current.st_ctime_ns),
                "source_changed")
        raw = archive_member(stream, member, limit) if member else stream.read(current.st_size + 1)
        after = os.fstat(stream.fileno())
    require((member or len(raw) == current.st_size) and current.st_size == after.st_size
            and current.st_mtime_ns == after.st_mtime_ns and current.st_ctime_ns == after.st_ctime_ns, "source_changed")
    return raw


def read_up_to(stream, limit):
    chunks = []
    while limit > 0:
        chunk = stream.read(limit)
        if not chunk:
            break
        chunks.append(chunk)
        limit -= len(chunk)
    return b"".join(chunks)


def archive_entries(stream):
    size = stream.seek(0, os.SEEK_END)
    width = min(size, 65535 + 22)
    base = stream.seek(size - width)
    tail = read_up_to(stream, width)
    entries = None
    end = len(tail)
    while end:
        pos = tail.rfind(b"PK\x05\x06", 0, end)
        if pos < 0:
            break
        if pos + 22 <= len(tail):
            directory, offset, comment = struct.unpack_from("<IIH", tail, pos + 12)
            if offset + directory == base + pos:
                # zipfile accepts truncated comments and ignores trailing bytes.
                require(pos + 22 + comment == len(tail))
                # The current disk and the disk where the directory starts must both be zero.
                require(tail[pos + 4:pos + 8] == b"\x00" * 4)
                disk_entries, entries = struct.unpack_from("<HH", tail, pos + 8)
                require(disk_entries == entries)
                if offset >= base:
                    require(tail.count(b"PK\x01\x02", offset - base, pos) <= 4096, "archive_size")
                    return entries
                start, span = offset, base - offset
                break
        end = pos
    require(entries is not None)
    seen, carry = 0, b""
    stream.seek(start)
    while span:
        chunk = stream.read(min(1024 * 1024, span))
        if not chunk:
            break
        span -= len(chunk)
        data = carry + chunk
        if not span:
            # A directory signature can straddle the last chunk and the saved tail.
            data += tail[:pos]
        seen += data.count(b"PK\x01\x02")
        require(seen <= 4096, "archive_size")
        carry = data[-3:]
    return entries


def archive_member(stream, name, limit):
    # Read one regular member in memory. Never unpack, open a nested ZIP,
    # follow a link or interpret member names as local paths.
    # Cap directory entries before constructing Python ZipInfo objects.
    expected = archive_entries(stream)
    with zipfile.ZipFile(stream) as archive:
        members = archive.infolist()
        require(len(members) == expected, "unsupported_format")
        matches = [entry for entry in members if entry.filename == name]
        item = only(matches, "member_not_found_check_full_path_in_zip", "duplicate_member_path_use_zip_with_one_match")
        require(item.volume == 0)
        require(item.orig_filename == name and not item.is_dir()
                and stat.S_IFMT(item.external_attr >> 16) in (0, stat.S_IFREG)
                and not (item.external_attr & 0x10)
                and not item.flag_bits & 0x2061 and item.compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED),
                "unsupported_member")
        require(0 < item.file_size <= limit and 0 < item.compress_size <= ARCHIVE_LIMIT, "source_size")
        # zipfile trims stored data to file_size before checking its CRC.
        require(item.compress_type != zipfile.ZIP_STORED or item.compress_size == item.file_size)
        with archive.open(item) as stream:
            data = read_up_to(stream, item.file_size + 1)
        require(len(data) == item.file_size, "source_size")
        return data


def read_source(args):
    path = Path(args.input)
    limit = JSON_LIMIT if args.source == "chatgpt" else TEXT_LIMIT
    archive = path.suffix.lower() == ".zip"
    if archive:
        require(args.source in ("chatgpt", "claude-memory"), "unsupported_archive")
        require(args.member, "select_one_member")
        require(len(args.member) <= 512, "invalid_member")
        parts = args.member.split("/")
        require(all(p not in ("", ".", "..") for p in parts)
                and "\\" not in args.member and ":" not in args.member and args.member.isprintable(), "invalid_member")
        name = parts[-1]
    else:
        require(args.member is None, "non_zip_input_omit_member")
        name = path.name
    if args.source == "chatgpt":
        require(re.fullmatch(r"conversations(?:[-_]?[0-9]+)?\.json", name), "conversation_file")
    elif args.source == "project":
        require(name in PROJECT, "project_file")
    else:
        allowed = {"markdown": (".md",), "text": (".txt",)}.get(args.source, (".md", ".txt"))
        require(Path(name).suffix.lower() in allowed, "text_file")
    if not archive:
        return source_file(path, limit)
    try:
        return source_file(path, limit, args.member)
    # zipfile raises ValueError for undecodable names and NotImplementedError for newer ZIP versions.
    except (zipfile.BadZipFile, zlib.error, ValueError, NotImplementedError):
        raise Refused("unsupported_format")


def chatgpt(raw, args):
    # Support the exported conversation mapping, never HTML, archived
    # assistant state, tool payloads, hidden branches or session stores.
    rows = decode(raw)
    require(isinstance(rows, list) and 0 < len(rows) <= 8192)
    matches = []
    for r in rows:
        require(isinstance(r, dict))
        if args.conversation in (r.get("id"), r.get("conversation_id")):
            matches.append(r)
    row = only(matches, "conversation_not_found_check_id_and_file", "duplicate_conversation_id_use_file_with_one_match")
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
        try:
            node = nodes[current]
        except KeyError:
            raise Refused("invalid_branch") from None
        seen.add(current)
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
    matches = []
    end, depth = None, 0
    fence = None
    for i, line in enumerate(lines):
        require("<!--" not in line, "unsupported_format")
        # Headings and fences allow at most three leading spaces.
        if not line.startswith((" ", "#", "=", "-", "`", "~")):
            continue
        if line.startswith("    "):
            continue
        stripped = line.lstrip(" ") if line.startswith(" ") else line
        marker = re.match(r"^ {0,3}(`{3,}|~{3,})(.*)$", line) if stripped.startswith(fence or ("```", "~~~")) else None
        if marker:
            mark = marker[1]
            if fence is None:
                # Backticks closed on the same line are inline code, not a fence.
                if mark[0] == "~" or "`" not in marker[2]:
                    fence = mark
            elif not marker[2].strip(" \t"):
                fence = None
            continue
        if fence is not None:
            continue
        if stripped.startswith("#"):
            # Outside the section, look only for the title and its duplicates.
            if not depth and title not in stripped:
                continue
            match = re.fullmatch(r" {0,3}(#{1,6})(?:[ \t]+(.*))?", line)
            if match:
                # Closing marks after a space are not part of the title.
                label = (match[2] or "").strip(" \t")
                if label.endswith("#"):
                    label = re.sub(r"(?:^|[ \t])#+$", "", label).rstrip(" \t")
                if label == title:
                    matches.append(i)
                    depth = len(match[1])
                elif len(match[1]) <= depth:
                    end, depth = i, 0
        elif depth and stripped.startswith(("=", "-")) and stripped[-1] in "=- \t":
            # An underlined heading also ends a section, but has no selectable title.
            underline = re.fullmatch(r" {0,3}(=+|-+)[ \t]*", line)
            text = r" {0,3}(?!#{1,6}(?:[ \t]|$)|>|(?:[-+*]|[0-9]{1,9}[.)])(?:[ \t]|$)|[-=]+[ \t]*$|([*_-])(?:[ \t]*\1){2,}[ \t]*$|`{3,}[^`]*$|~{3})[^ \t]"
            if underline and (depth >= 2 or underline[1][0] == "=") and re.match(text, lines[i - 1]):
                first = i - 1
                while first and re.match(text, lines[first - 1]):
                    first -= 1
                end, depth = first, 0
    start = only(matches, "select_one_heading", "duplicate_heading_use_lines")
    return lines[start:end]


class InvalidLines(Refused):
    def __init__(self, hint):
        super().__init__("invalid_lines")
        self.hint = hint


def line_bounds(spec):
    bounds = re.fullmatch(r"([1-9][0-9]{0,5})-([1-9][0-9]{0,5})", spec)
    if not bounds:
        raise InvalidLines("Use --lines START-END, such as --lines 1-2. Line numbers start at 1.")
    start, end = int(bounds[1]), int(bounds[2])
    if start > end:
        raise InvalidLines("Put the earlier line first. Use --lines 2-2 to select only line 2.")
    return start, end


def check_selection(args):
    if args.source == "chatgpt":
        require(all(v and REFERENCE.fullmatch(v) for v in (args.conversation, args.message)),
                "select_conversation_and_message")
        require(args.project is None or REFERENCE.fullmatch(args.project), "invalid_project_use_exact_chatgpt_project_id")
    else:
        for flag in ("conversation", "project", "message"):
            require(getattr(args, flag) is None, f"remove_{flag}_flag_for_non_chatgpt_source")
    if args.lines is not None:
        line_bounds(args.lines)
    elif args.heading is not None:
        require(0 < len(args.heading) <= 128 and args.heading.isprintable(), "invalid_heading_use_nonempty_printable_title_up_to_128")


def selected_text(args, raw):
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
    if "\r" in text or "\u2028" in text or "\u2029" in text:
        text = re.sub("\r\n?|[\u2028\u2029]", "\n", text)
    # Only a line or heading selector needs each line.
    if args.lines is not None:
        start, end = line_bounds(args.lines)
        # Stop splitting once the selected range ends.
        lines = text.split("\n", end)
        # A final newline ends the last line; it does not start another one.
        if end > len(lines) - (not lines[-1]):
            raise InvalidLines("Keep --lines within the text. A final newline adds no extra line.")
        text = "\n".join(lines[start - 1:end])
    elif args.heading is not None:
        text = "\n".join(section(text.split("\n"), args.heading))
    note = text.strip(" \t\n")
    safe_text(note)
    return source, note


def check_output(path):
    require(path.suffix == ".json" and "\x00" not in path.name
            and all(piece.lower() not in (".spool", ".git") for piece in path.parts), "output_path")
    resolve_exact(path.parent, "output_path")
    require(path.parent.is_dir(), "output_path")


def write_packet(path, packet):
    check_output(path)
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0)
    try:
        fd = os.open(path, flags, 0o600)
    except FileExistsError:
        raise Refused("output_exists_choose_new_path")
    try:
        with os.fdopen(fd, "wb") as target:
            target.write(encode(packet) + b"\n")
            target.flush()
            os.fsync(target.fileno())
        if os.name != "nt":
            directory = os.open(path.parent, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
    except BaseException:
        try:
            os.unlink(path)
        except OSError:
            pass
        raise


def convert(args):
    require(TOPIC.fullmatch(args.topic), "invalid_topic_use_lowercase_slug_up_to_32")
    require(KEY.fullmatch(args.author), "invalid_author_use_existing_team_id")
    if not re.fullmatch(r"[a-f0-9]{32}", args.topic):
        safe_text(args.topic)
    # Spool can assign a 32-hex-character opaque alias to an observed
    # member or a worker whose resource name cannot be a team member ID.
    if not re.fullmatch(r"(?:gb|w)-[a-f0-9]{32}", args.author):
        safe_text(args.author)
    if args.out is not None:
        require(args.expect is not None, "review_required_preview_without_out")
        require(re.fullmatch(r"[a-f0-9]{64}", args.expect), "invalid_expect_use_preview_sha256")
        out = Path(args.out)
        check_output(out)
        # An existing packet can never be replaced, so do not read the source again.
        require(not os.path.lexists(out), "output_exists_choose_new_path")
    else:
        require(args.expect is None, "expect_requires_out")
    check_selection(args)
    raw = read_source(args)
    source, text = selected_text(args, raw)
    # The contributor supplies a stable public topic. Re-importing a changed
    # note uses the native team's pool- and revision-bound edit review.
    key = f"ctx-{source}-{args.topic}"
    if args.source == "chatgpt":
        # Preserve distinction between messages under the same topic
        # without publishing an account, project or conversation ID.
        key += "-" + digest(encode([args.project, args.conversation, args.message]))[:8]
    note = dict(id=key, author=args.author, source=source, text=text)
    packet = dict(version=1, agents=[], memories=[note])
    selection = {k: getattr(args, k) for k in ("source", "member", "conversation", "project",
                                               "message", "heading", "lines")}
    checksum = digest(encode(["spool-context-v1", digest(raw), selection, packet]))
    encoded = text.encode()
    result = dict(version=1, status="preview", preview_sha256=checksum,
                  memories=[dict(id=key, source=source, author=args.author, bytes=len(encoded),
                                 sha256=digest(encoded))])
    if args.expect is not None:
        require(args.expect == checksum, "changed_since_preview_review_again")
        write_packet(out, packet)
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
        # Keep redirected output limited to the JSON response.
        if isinstance(exc, InvalidLines) and sys.stdout.isatty() and sys.stderr and sys.stderr.isatty():
            print(exc.hint, file=sys.stderr)
        return 2
    print(encode(result).decode())
    return 0


if __name__ == "__main__":
    sys.exit(main())
