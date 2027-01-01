"""Synthetic, offline provider exports. No import from an actual account."""

import io
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import tracemalloc
from types import SimpleNamespace
import unittest
from unittest import mock
import warnings
import zipfile

import context_import as converter


ENGINE = os.environ.get("SPOOL_BIN")
CONVERSATION = "PRIVATE_CONVERSATION"
PROJECT = "g-p-PRIVATE_PROJECT"
MESSAGE = "PRIVATE_MESSAGE"
ANS = "Only this decision should be selected."
SCOPE = ["--conversation", CONVERSATION, "--project", PROJECT, "--message", MESSAGE]


def node(key, parent, role, body):
    return {
        "id": key, "parent": parent, "children": [],
        "message": dict(id=key, author=dict(role=role), content=dict(content_type="text", parts=[body]),
                        metadata={}, recipient="all", status="finished_successfully"),
    }


def conversation():
    rows = [
        node("start", None, "system", "PRIVATE_SYSTEM"),
        node("question", "start", "user", "PRIVATE_QUESTION"),
        node("branch", "question", "assistant", "PRIVATE_OTHER"),
        node(MESSAGE, "question", "assistant", ANS),
    ]
    return {
        "id": CONVERSATION, "conversation_id": CONVERSATION, "gizmo_id": PROJECT,
        "title": "PRIVATE_TITLE", "mapping": {entry["id"]: entry for entry in rows},
        "current_node": MESSAGE,
    }


def archive(entries):
    stream = io.BytesIO()
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", UserWarning)
        with zipfile.ZipFile(stream, "w", zipfile.ZIP_DEFLATED) as target:
            for name, value in entries:
                target.writestr(name, value)
    return stream.getvalue()


class Import(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.output = self.root / "project-note.json"
        self.note = self.root / "note.md"
        self.note.write_text("# Summary\n" + ANS + "\n# Other\nPRIVATE_OTHER\n", encoding="utf-8")
        self.chat = self.root / "conversations-001.json"
        self.chat.write_bytes(converter.encode([conversation()]))
        self.env = {"SYSTEMROOT": os.environ["SYSTEMROOT"]} if os.name == "nt" else {}

    def args(self, source, path, *extra):
        return ["--source", source, "--input", str(path), "--topic", "weekly-plan", *extra]

    def run_adapter(self, args, ok=True):
        ret = subprocess.run([sys.executable, "-I", "-S", "-B", str(Path(converter.__file__).resolve()), *args],
                             cwd=self.root, env=self.env, capture_output=True, timeout=5)
        self.assertFalse(ret.stderr)
        self.assertNotIn(b"PRIVATE", ret.stdout)
        self.assertNotIn(ANS.encode(), ret.stdout)
        self.assertNotIn(str(self.root).encode(), ret.stdout)
        self.assertEqual(ret.returncode, 0 if ok else 2, ret.stdout)
        return json.loads(ret.stdout)

    def convert(self, *args):
        return converter.convert(converter.parse(args))

    def write(self, args):
        preview = self.run_adapter(args)
        self.assertEqual(preview["status"], "preview")
        self.assertFalse(self.output.exists())
        final = self.run_adapter([*args, "--expect", preview["preview_sha256"], "--out", str(self.output)])
        self.assertEqual(final, dict(preview, status="written"))
        packet = json.loads(self.output.read_bytes())
        self.assertEqual(packet["agents"], [])
        self.assertEqual(len(packet["memories"]), 1)
        self.assertNotIn(b"PRIVATE", self.output.read_bytes())
        if os.name != "nt":
            self.assertEqual(self.output.stat().st_mode & 0o777, 0o600)
        return packet["memories"][0]

    def test_chatgpt_only_explicit_visible_turn_and_provenance(self):
        row = self.write(self.args("chatgpt", self.chat, *SCOPE, "--author", "alice"))
        self.assertEqual(row["author"], "alice")
        self.assertEqual(row["source"], "chatgpt-assistant")
        self.assertTrue(row["id"].startswith("ctx-chatgpt-assistant-weekly-plan-"))
        self.assertEqual(row["text"], ANS)
        other = self.convert(*self.args("chatgpt", self.chat, *SCOPE[:-1], "question"))
        self.assertEqual(other["memories"][0]["source"], "chatgpt-user")
        self.assertNotIn("PRIVATE", str(other))

    def test_chatgpt_selection_visits_each_row_once(self):
        class Rows(list):
            visits = 0

            def __iter__(self):
                for row in super().__iter__():
                    self.visits += 1
                    yield row

        rows = Rows([conversation()] + [{"id": str(i)} for i in range(200)])
        args = converter.parse(self.args("chatgpt", self.chat, *SCOPE))
        with mock.patch.object(converter, "decode", return_value=rows):
            self.assertEqual(converter.chatgpt(b"", args), ("chatgpt-assistant", ANS))
            self.assertEqual(rows.visits, len(rows))
            rows.append(None)
            with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
                converter.chatgpt(b"", args)

    def test_chatgpt_active_branch_looks_up_each_node_once(self):
        class Nodes(dict):
            lookups = 0

            def __contains__(self, key):
                self.lookups += 1
                return super().__contains__(key)

            def __getitem__(self, key):
                self.lookups += 1
                return super().__getitem__(key)

        row = conversation()
        row["mapping"] = Nodes(row["mapping"])
        args = converter.parse(self.args("chatgpt", self.chat, *SCOPE))
        with mock.patch.object(converter, "decode", return_value=[row]):
            self.assertEqual(converter.chatgpt(b"", args), ("chatgpt-assistant", ANS))
            self.assertEqual(row["mapping"].lookups, 3)
            del row["mapping"]["start"]
            with self.assertRaisesRegex(converter.Refused, "invalid_branch"):
                converter.chatgpt(b"", args)

    def test_missing_conversation_says_to_check_id_and_file(self):
        other = self.root / "conversations-002.json"
        row = conversation()
        row["id"] = row["conversation_id"] = "PRIVATE_OTHER"
        other.write_bytes(converter.encode([row]))
        args = self.args("chatgpt", other, *SCOPE)
        reason = "conversation_not_found_check_id_and_file"
        with self.assertRaisesRegex(converter.Refused, reason):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)
        self.assertEqual(self.write(self.args("chatgpt", self.chat, *SCOPE))["text"], ANS)

    def test_duplicate_conversation_id_suggests_a_file_with_one_match(self):
        other = self.root / "conversations-002.json"
        row = conversation()
        other.write_bytes(converter.encode([row, dict(row, current_node="branch")]))
        args = self.args("chatgpt", other, *SCOPE)
        reason = "duplicate_conversation_id_use_file_with_one_match"
        with self.assertRaisesRegex(converter.Refused, reason):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)
        self.assertEqual(self.write(self.args("chatgpt", self.chat, *SCOPE))["text"], ANS)

    def test_chatgpt_ambiguous_or_incomplete_selection_is_never_guessed(self):
        for scope in ([], SCOPE[:2], SCOPE[:-1] + ["branch"], SCOPE[:-1] + ["start"],
                      SCOPE[:2] + SCOPE[-2:], ["--conversation", "other", *SCOPE[2:]],
                      ["--conversation", CONVERSATION, "--project", "other", *SCOPE[-2:]]):
            with self.subTest(scope=scope), self.assertRaises(converter.Refused):
                self.convert(*self.args("chatgpt", self.chat, *scope))
        row = conversation()
        for data in ([row, row], [dict(row, id="different")], [dict(row, current_node="missing")],
                     [dict(row, project_id="different")], {"chats": [row]}):
            self.chat.write_bytes(converter.encode(data))
            with self.assertRaises(converter.Refused):
                self.convert(*self.args("chatgpt", self.chat, *SCOPE))
        row["mapping"][MESSAGE]["parent"] = MESSAGE
        self.chat.write_bytes(converter.encode([row]))
        with self.assertRaises(converter.Refused):
            self.convert(*self.args("chatgpt", self.chat, *SCOPE))

    def test_rejects_invisible_tool_and_nontext_messages(self):
        for diff in (
            dict(author=dict(role="tool")), dict(metadata={"is_visually_hidden_from_conversation": True}),
            dict(metadata={"attachments": [{}]}), dict(channel="analysis"), dict(recipient="tool"),
            dict(content=dict(content_type="multimodal_text", parts=[ANS])),
            dict(content=dict(content_type="text", parts=[{"text": ANS}])),
            dict(status="in_progress"), dict(id="alien"),
        ):
            row = conversation()
            row["mapping"][MESSAGE]["message"].update(diff)
            self.chat.write_bytes(converter.encode([row]))
            with self.subTest(diff=diff), self.assertRaises(converter.Refused):
                self.convert(*self.args("chatgpt", self.chat, *SCOPE))

    def test_chatgpt_zip_reads_only_chosen_shard_without_extracting_it(self):
        bundle = self.root / "data.zip"
        bundle.write_bytes(archive([("history/conversations-001.json", self.chat.read_bytes()),
                                    ("index.html", "<script>PRIVATE_HTML</script>"),
                                    ("conversations-002.json", b"PRIVATE_OTHER")]))
        args = self.args("chatgpt", bundle, *SCOPE, "--member", "conversations-001.json")
        reason = "member_not_found_check_full_path_in_zip"
        with self.assertRaisesRegex(converter.Refused, reason):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)
        note = self.write(self.args("chatgpt", bundle, *SCOPE, "--member", "history/conversations-001.json"))
        self.assertEqual(note["text"], ANS)
        self.assertFalse((self.root / "history").exists())
        self.assertFalse((self.root / "index.html").exists())

    def test_duplicate_zip_path_requires_one_matching_entry(self):
        bundle = self.root / "export.zip"
        name = "Work/summary.md"
        args = self.args("claude-memory", bundle, "--member", name)
        bundle.write_bytes(archive([(name, "PRIVATE_OTHER"), (name, ANS)]))
        reason = "duplicate_member_path_use_zip_with_one_match"
        with self.assertRaisesRegex(converter.Refused, reason):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)
        bundle.write_bytes(archive([("Other/summary.md", "PRIVATE_OTHER"), (name, ANS)]))
        self.assertEqual(self.write(args)["text"], ANS)

    def test_large_archive_directory_reuses_the_tail(self):
        marker = b"PK\x01\x02"
        member = zipfile.ZipInfo("summary.md")
        member.comment = b"x" * 65535
        raw = archive([(member, ANS)])
        stream = io.BytesIO(raw)
        with mock.patch.object(stream, "read", wraps=stream.read) as read:
            self.assertEqual(converter.archive_entries(stream), 1)
        requested = sum(call.args[0] for call in read.call_args_list)
        self.assertEqual(requested, len(raw) - raw.index(marker))

        member.comment = (marker * 4096).ljust(65535, b"x")
        with self.assertRaisesRegex(converter.Refused, "archive_size"):
            converter.archive_entries(io.BytesIO(archive([(member, ANS)])))

    def test_archive_directory_prefix_is_read_once(self):
        entries = []
        for i in range(11):
            member = zipfile.ZipInfo(f"member-{i:02d}.md")
            member.comment = b"x" * 65535
            entries.append((member, b""))
        raw = archive(entries)
        stream = io.BytesIO(raw)
        with mock.patch.object(stream, "read", wraps=stream.read) as read:
            self.assertEqual(converter.archive_entries(stream), 11)
        width = min(len(raw), 65535 + 22)
        start = raw.index(b"PK\x01\x02")
        self.assertEqual([call.args[0] for call in read.call_args_list],
                         [width, len(raw) - width - start])

    def test_archive_member_read_skips_unselected_file_data(self):
        class Counted:
            def __init__(self, stream):
                self.stream = stream
                self.bytes = 0

            def read(self, size=-1):
                data = self.stream.read(size)
                self.bytes += len(data)
                return data

            def __getattr__(self, name):
                return getattr(self.stream, name)

            def __enter__(self):
                self.stream.__enter__()
                return self

            def __exit__(self, *exc):
                return self.stream.__exit__(*exc)

        padding = zipfile.ZipInfo("padding.bin")
        padding.compress_type = zipfile.ZIP_STORED
        bundle = self.root / "large-export.zip"
        stream = io.BytesIO()
        with zipfile.ZipFile(stream, "w", zipfile.ZIP_DEFLATED) as target:
            target.writestr("summary.md", ANS)
            target.writestr(padding, b"x" * (3 * 1024 * 1024))
        bundle.write_bytes(stream.getvalue())
        opened = []
        real = converter.os.fdopen

        def counting(fd, mode, *args, **kwargs):
            stream = real(fd, mode, *args, **kwargs)
            if mode != "rb":
                return stream
            counted = Counted(stream)
            opened.append(counted)
            return counted

        real_zip = converter.zipfile.ZipFile
        before = []

        def opening(stream, *args, **kwargs):
            before.append(opened[0].bytes)
            return real_zip(stream, *args, **kwargs)

        with mock.patch.object(converter.os, "fdopen", side_effect=counting):
            with mock.patch.object(converter.zipfile, "ZipFile", side_effect=opening):
                note = self.convert(*self.args("claude-memory", bundle, "--member", "summary.md"))
        self.assertEqual(note["memories"][0]["bytes"], len(ANS.encode()))
        self.assertTrue(opened)
        self.assertEqual(before, [min(bundle.stat().st_size, 65535 + 22)])
        self.assertLessEqual(sum(item.bytes for item in opened) * 10, bundle.stat().st_size)

    def test_archive_member_read_recovers_from_short_reads(self):
        class Short(io.BytesIO):
            def read(self, size=-1):
                return super().read(min(size, 3))

        bundle = self.root / "export.zip"
        bundle.write_bytes(archive([("summary.md", ANS)]))
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        with mock.patch.object(converter.zipfile.ZipFile, "open", return_value=Short(ANS.encode())):
            result = self.convert(*args)
        self.assertEqual(result["memories"][0]["sha256"], converter.digest(ANS.encode()))

    def test_archive_member_read_stops_one_byte_past_checked_size(self):
        requested = []

        class Counted(io.BytesIO):
            def read(self, size=-1):
                requested.append(size)
                return super().read(size)

        raw = ANS.encode()
        bundle = self.root / "export.zip"
        bundle.write_bytes(archive([("summary.md", raw)]))
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        with mock.patch.object(converter.zipfile.ZipFile, "open", return_value=Counted(raw)):
            result = self.convert(*args)
        self.assertEqual(result["memories"][0]["sha256"], converter.digest(raw))
        self.assertEqual(requested, [len(raw) + 1, 1])

        requested.clear()
        with mock.patch.object(converter.zipfile.ZipFile, "open", return_value=Counted(raw + b"x" * 1000)):
            with self.assertRaisesRegex(converter.Refused, "source_size"):
                self.convert(*args)
        self.assertEqual(requested, [len(raw) + 1])

    def test_archive_tail_read_recovers_from_short_reads(self):
        class Short(io.BytesIO):
            def read(self, size=-1):
                return super().read(min(size, 3))

        raw = archive([("summary.md", ANS)])
        self.assertEqual(converter.archive_entries(Short(raw)), 1)

    def test_zip_for_unsupported_source_reports_unsupported_archive(self):
        bundle = self.root / "export.zip"
        bundle.write_bytes(archive([("note.md", ANS)]))
        args = self.args("markdown", bundle)
        with self.assertRaisesRegex(converter.Refused, "unsupported_archive"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_archive")

    def test_empty_member_flag_is_refused_for_regular_file(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        reason = "non_zip_input_omit_member"
        for member in ("", self.note.name):
            flagged = [*args, "--member", member]
            with self.subTest(member=member):
                with self.assertRaisesRegex(converter.Refused, reason):
                    self.convert(*flagged)
                self.assertEqual(self.run_adapter(flagged, ok=False)["reason"], reason)
        self.assertEqual(self.write(args)["text"], ANS)

    def test_truncated_archive_reports_unsupported_format(self):
        bundle = self.root / "export.zip"
        bundle.write_bytes(archive([("summary.md", ANS)])[:20])
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")

    def test_archive_comment_length_mismatch_reports_unsupported_format(self):
        bundle = self.root / "export.zip"
        # Declare a one-byte archive comment in the end record.
        raw = archive([("summary.md", ANS)])[:-2] + b"\x01\x00"
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        for comment in (b"", b"xx"):
            bundle.write_bytes(raw + comment)
            with self.subTest(comment=comment):
                with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")
        bundle.write_bytes(raw + b"x")
        self.assertEqual(self.write(args)["text"], ANS)

    def test_nonzero_archive_disk_numbers_report_unsupported_format(self):
        bundle = self.root / "export.zip"
        raw = archive([("summary.md", ANS)])
        end = raw.rfind(b"PK\x05\x06")
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        entry = raw.rfind(b"PK\x01\x02")
        for offset in (end + 4, end + 6, entry + 34):
            bundle.write_bytes(raw[:offset] + b"\x01" + raw[offset + 1:])
            with self.subTest(offset=offset):
                with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")

    def test_archive_directory_count_mismatch_reports_unsupported_format(self):
        bundle = self.root / "export.zip"
        raw = archive([("summary.md", ANS)])
        end = raw.rfind(b"PK\x05\x06")
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        for counts in (b"\x02\x00\x02\x00", b"\x02\x00\x01\x00"):
            bundle.write_bytes(raw[:end + 8] + counts + raw[end + 12:])
            with self.subTest(counts=counts):
                with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")

    def test_archive_with_prepended_bytes_reports_unsupported_format(self):
        bundle = self.root / "export.zip"
        bundle.write_bytes(b"#!/bin/sh\n" + archive([("summary.md", ANS)]))
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        with mock.patch.object(converter.zipfile, "ZipFile", wraps=converter.zipfile.ZipFile) as open_zip:
            with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
                self.convert(*args)
        open_zip.assert_not_called()
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")

    def test_stored_member_with_conflicting_sizes_reports_unsupported_format(self):
        bundle = self.root / "export.zip"
        member = zipfile.ZipInfo("summary.md")
        member.compress_type = zipfile.ZIP_STORED
        args = self.args("claude-memory", bundle, "--member", member.filename)
        data = ANS.encode()
        body = data + b"PRIVATE_OTHER"
        raw = bytearray(archive([(member, body)]))
        # Both headers give the uncompressed size and CRC of only the prefix.
        for offset in (14, raw.rfind(b"PK\x01\x02") + 16):
            converter.struct.pack_into("<III", raw, offset, converter.zlib.crc32(data), len(body), len(data))
        bundle.write_bytes(raw)
        with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")
        bundle.write_bytes(archive([(member, data)]))
        self.assertEqual(self.write(args)["text"], ANS)

    def test_corrupted_archive_member_reports_unsupported_format(self):
        bundle = self.root / "export.zip"
        raw = archive([("summary.md", ANS)])
        offset = 30 + int.from_bytes(raw[26:28], "little") + int.from_bytes(raw[28:30], "little")
        bundle.write_bytes(raw[:offset] + b"\xff" + raw[offset + 1:])
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")

    def test_unsupported_zip_version_reports_unsupported_format(self):
        bundle = self.root / "export.zip"
        member = zipfile.ZipInfo("summary.md")
        member.extract_version = 99
        bundle.write_bytes(archive([(member, ANS)]))
        args = self.args("claude-memory", bundle, "--member", member.filename)
        with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")

    def test_archive_with_undecodable_member_name_reports_unsupported_format(self):
        bundle = self.root / "export.zip"
        raw = archive([("summary.md", ANS)])
        entry = raw.rfind(b"PK\x01\x02")
        # The directory entry flags its name as UTF-8, but the name is not UTF-8.
        damaged = raw[:entry + 8] + b"\x00\x08" + raw[entry + 10:entry + 46] + b"\xff" + raw[entry + 47:]
        bundle.write_bytes(damaged)
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")

    def test_patched_or_strongly_encrypted_member_reports_unsupported_member(self):
        bundle = self.root / "export.zip"
        raw = archive([("summary.md", ANS)])
        entry = raw.rfind(b"PK\x01\x02")
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        for flag in (0x20, 0x40, 0x2000):
            bundle.write_bytes(raw[:entry + 8] + flag.to_bytes(2, "little") + raw[entry + 10:])
            with self.subTest(flag=flag):
                with self.assertRaisesRegex(converter.Refused, "unsupported_member"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_member")

    def test_claude_memory_markdown_selector_ignores_fenced_headings(self):
        bundle = self.root / "export.zip"
        content = "~~~\n# Summary\nPRIVATE_CODE\n~~~\n# Summary\n" + ANS + "\n# Other\nPRIVATE_OTHER"
        bundle.write_bytes(archive([("Work/summary.md", content), ("Other.md", "PRIVATE_SECOND")]))
        note = self.write(self.args("claude-memory", bundle, "--member", "Work/summary.md", "--heading", "Summary"))
        self.assertEqual(note, dict(id="ctx-claude-memory-weekly-plan", source="claude-memory",
                                    author="operator", text="# Summary\n" + ANS))

    def test_html_comment_cannot_hide_the_next_section(self):
        self.note.write_text("# Summary\n" + ANS + "\n<!--\n```\n-->\n# Other\nPRIVATE_OTHER\n",
                             encoding="utf-8")
        args = self.args("markdown", self.note, "--heading", "Summary")
        with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")
        self.assertFalse(self.output.exists())

    def test_nonbreaking_space_does_not_close_a_fence(self):
        for mark in ("```", "~~~"):
            chosen = ["# Summary", mark, mark + "\u00a0", mark + " \t", ANS]
            lines = chosen + ["# Other", "PRIVATE_OTHER"]
            with self.subTest(mark=mark):
                self.assertEqual(converter.section(lines, "Summary"), chosen)

    def test_inline_code_line_does_not_extend_selected_section(self):
        chosen = "# Summary\n```sh\n# Other\n```\n```spool status``` shows it.\n" + ANS
        self.note.write_text(chosen + "\n# Other\nPRIVATE_OTHER\n", encoding="utf-8")
        note = self.write(self.args("markdown", self.note, "--heading", "Summary"))
        self.assertEqual(note["text"], chosen)

    def test_underlined_heading_ends_the_selected_section(self):
        chosen = "## Summary\n" + ANS + "\n\n---\n- item\n---"
        args = self.args("markdown", self.note, "--heading", "Summary")
        for mark in ("===", "---"):
            self.note.write_text(chosen + "\nPRIVATE_OTHER\n" + mark + "\nPRIVATE_BODY\n", encoding="utf-8")
            with self.subTest(mark=mark):
                self.assertEqual(self.convert(*args)["memories"][0]["bytes"], len(chosen.encode()))
        self.assertEqual(self.write(args)["text"], chosen)

    def test_underlined_heading_can_start_with_inline_code(self):
        chosen = "## Summary\n````\n" + ANS + "\n````"
        self.note.write_text(chosen + "\n```Next``` section\n---\nPRIVATE_BODY\n", encoding="utf-8")
        args = self.args("markdown", self.note, "--heading", "Summary")
        self.assertEqual(self.write(args)["text"], chosen)

    def test_multiline_underlined_heading_ends_before_its_first_line(self):
        chosen = "## Summary\n" + ANS
        self.note.write_text(chosen + "\n\nNext section\ncontinues here\n---\nPRIVATE_BODY\n", encoding="utf-8")
        args = self.args("markdown", self.note, "--heading", "Summary")
        self.assertEqual(self.write(args)["text"], chosen)

    def test_horizontal_rule_after_a_blockquote_keeps_the_selected_section(self):
        for quote in (">Quoted text", ">>Nested quote", ">"):
            chosen = ["## Summary", ANS, quote, "---", "More"]
            lines = chosen + ["## Other", "PRIVATE_BODY"]
            with self.subTest(quote=quote):
                self.assertEqual(converter.section(lines, "Summary"), chosen)

    def test_horizontal_rule_after_an_empty_list_item_keeps_the_selected_section(self):
        for marker in ("-", "+", "*", "1.", "1)"):
            chosen = ["## Summary", "", marker + " " + ANS, marker, "---", "More"]
            lines = chosen + ["## Other", "PRIVATE_BODY"]
            with self.subTest(marker=marker):
                self.assertEqual(converter.section(lines, "Summary"), chosen)

    def test_underlined_heading_does_not_cross_a_horizontal_rule(self):
        for rule in ("***", "___", "** *", "_ _ _", "-- -"):
            chosen = ["## Summary", ANS, rule]
            lines = chosen + ["***Next section***", "continues here", "---", "PRIVATE_BODY"]
            with self.subTest(rule=rule):
                self.assertEqual(converter.section(lines, "Summary"), chosen)

    def test_heading_closing_marks_are_not_part_of_the_title(self):
        chosen = "## Summary ##\n" + ANS
        self.note.write_text(chosen + "\n## Other ##\nPRIVATE_OTHER\n", encoding="utf-8")
        args = self.args("markdown", self.note, "--heading", "Summary")
        self.assertEqual(self.write(args)["text"], chosen)
        self.note.write_text("# Summary\nfirst\n# Summary #\nsecond\n", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "duplicate_heading_use_lines"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "duplicate_heading_use_lines")
        chosen = self.convert(*self.args("markdown", self.note, "--lines", "4-4"))
        self.assertEqual(chosen["memories"][0]["sha256"], converter.digest(b"second"))
        self.note.write_text("# #\n" + ANS + "\n", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "select_one_heading"):
            self.convert(*self.args("markdown", self.note, "--heading", "#"))
        self.note.write_text("# Notes on C#\n" + ANS + "\n", encoding="utf-8")
        result = self.convert(*self.args("markdown", self.note, "--heading", "Notes on C#"))
        self.assertEqual(result["status"], "preview")

    def test_heading_match_preserves_nonbreaking_spaces(self):
        chosen = ["# Summary\t##\t", ANS]
        for label in ("\u00a0Summary", "Summary\u00a0", "Summary ##\u00a0", "Summary\u00a0 ##"):
            other = ["# " + label, "PRIVATE_OTHER"]
            with self.subTest(label=label):
                with self.assertRaisesRegex(converter.Refused, "select_one_heading"):
                    converter.section(other, "Summary")
                self.assertEqual(converter.section(other + chosen, "Summary"), chosen)

    def test_empty_heading_ends_the_selected_section(self):
        chosen = "# Summary\n" + ANS
        self.note.write_text(chosen + "\n#\nPRIVATE_OTHER\n", encoding="utf-8")
        args = self.args("markdown", self.note, "--heading", "Summary")
        self.assertEqual(self.write(args)["text"], chosen)

    def test_plain_headings_skip_the_closing_mark_scan(self):
        lines = [f"# Topic {i}" for i in range(200)] + ["# Summary ##  ", ANS]
        with mock.patch.object(converter.re, "sub", wraps=converter.re.sub) as sub:
            chosen = converter.section(lines, "Summary")
        self.assertEqual(chosen, lines[-2:])
        self.assertEqual(sub.call_count, 1)

    def test_heading_scan_skips_unrelated_sections(self):
        other = ["# Other", "Earlier topic", "---"] * 50
        chosen = ["   # Summary ##", ANS, "## Details", "More", "---"]
        lines = other + chosen + ["# Next", "~~~", "# Summary", "~~~"] + other
        with mock.patch.object(converter.re, "fullmatch", wraps=converter.re.fullmatch) as fullmatch:
            self.assertEqual(converter.section(lines, "Summary"), chosen)
        self.assertEqual(fullmatch.call_count, 4)
        with self.assertRaisesRegex(converter.Refused, "duplicate_heading_use_lines"):
            converter.section(lines + ["# Summary"], "Summary")

    def test_heading_scan_skips_underline_regex_on_list_items(self):
        chosen = ["## Summary", ANS] + [f"- item {i}" for i in range(200)]
        lines = chosen + ["Next section", "--- \t", "PRIVATE_BODY"]
        with mock.patch.object(converter.re, "fullmatch", wraps=converter.re.fullmatch) as fullmatch:
            self.assertEqual(converter.section(lines, "Summary"), chosen)
        self.assertEqual(fullmatch.call_count, 2)

    def test_heading_scan_skips_mismatched_fence_markers(self):
        examples = ["```sh", "# Example", "```", "~~~~", "## Other", "~~~~"] * 50
        chosen = ["## Summary", "````markdown", *examples, "  `````"]
        lines = chosen + ["## Other", "PRIVATE_BODY"]
        with mock.patch.object(converter.re, "match", wraps=converter.re.match) as match:
            self.assertEqual(converter.section(lines, "Summary"), chosen)
        self.assertEqual(match.call_count, 2)

    def test_heading_scan_skips_indented_code(self):
        chosen = ["   ## Summary", ""] + ["    # comment", "    ---", "    ```"] * 100
        lines = chosen + ["   ## Other", "PRIVATE_BODY"]
        with mock.patch.object(converter.re, "match", wraps=converter.re.match) as match, \
                mock.patch.object(converter.re, "fullmatch", wraps=converter.re.fullmatch) as fullmatch:
            self.assertEqual(converter.section(lines, "Summary"), chosen)
        self.assertEqual(match.call_count + fullmatch.call_count, 2)
        with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
            converter.section(lines + ["    <!--"], "Summary")

    def test_heading_scan_skips_trimming_plain_lines(self):
        class Text(str):
            strips = 0

            def lstrip(self, chars=None):
                Text.strips += 1
                return str.lstrip(self, chars)

        lines = [Text("# Summary"), Text(ANS)]
        lines += [Text("Plain body line.") for _ in range(200)] + [Text("# Other"), Text("PRIVATE_OTHER")]
        self.assertEqual(converter.section(lines, "Summary"), lines[:-2])
        self.assertEqual(Text.strips, 0)

    def test_heading_scan_skips_regexes_on_plain_lines(self):
        lines = ["# Summary", ANS, *("Plain body line." for _ in range(200)), "# Other", "PRIVATE_OTHER"]
        with mock.patch.object(converter.re, "match", wraps=converter.re.match) as match, \
                mock.patch.object(converter.re, "fullmatch", wraps=converter.re.fullmatch) as fullmatch:
            chosen = converter.section(lines, "Summary")
        self.assertEqual(chosen, lines[:-2])
        self.assertEqual(match.call_count, 0)
        self.assertEqual(fullmatch.call_count, 2)

    def test_rejects_ambiguous_members_and_special_archive_files(self):
        bundle = self.root / "export.zip"
        link = zipfile.ZipInfo("link.md")
        link.external_attr = (stat.S_IFLNK | 0o777) << 16
        bundle.write_bytes(archive([("dup.md", ANS), ("dup.md", ANS), ("../bad.md", ANS),
                                    ("long.md", "x" * (converter.TEXT_LIMIT + 1)), (link, "other")]))
        for member in ("dup.md", "../bad.md", "long.md", "missing.md", "/bad.md", "link.md", "x\\y.md"):
            with self.subTest(member=member), self.assertRaises(converter.Refused):
                self.convert(*self.args("claude-memory", bundle, "--member", member))
        with self.assertRaisesRegex(converter.Refused, "select_one_member"):
            self.convert(*self.args("claude-memory", bundle))
        self.assertFalse((self.root / "bad.md").exists())

    def test_manual_answers_and_selected_project_files(self):
        for source in ("grok-bot", "instinct", "markdown", "claude-memory"):
            result = self.convert(*self.args(source, self.note, "--lines", "2-2"))
            note = result["memories"][0]
            self.assertEqual(note["bytes"], len(ANS.encode()))
            self.assertEqual(note["source"], source)
        for filename in converter.PROJECT:
            path = self.root / filename
            path.write_bytes(self.note.read_bytes())
            result = self.convert(*self.args("project", path, "--heading", "Summary"))
            self.assertEqual(result["memories"][0]["source"], "project-" + path.stem.lower())
        with self.assertRaises(converter.Refused):
            self.convert(*self.args("project", self.note))
        text = self.root / "summary.txt"
        text.write_bytes(b"\xef\xbb\xbf\r\n" + ANS.encode())
        self.assertEqual(self.write(self.args("text", text))["text"], ANS)

    def test_oversize_notes_and_control_characters_are_not_truncated(self):
        for value in (" ", "a\0b", "a\u202eb", "é" * 2049, "\x1b[32mPRIVATE"):
            self.note.write_bytes(value.encode())
            with self.subTest(length=len(value)), self.assertRaises(converter.Refused):
                self.convert(*self.args("markdown", self.note))
        self.note.write_bytes(("é" * 2048).encode())
        self.assertEqual(self.convert(*self.args("markdown", self.note))["memories"][0]["bytes"], 4096)

    def test_empty_selection_asks_for_a_nonempty_note(self):
        self.note.write_text("# Summary\n\n" + ANS + "\n", encoding="utf-8")
        args = self.args("markdown", self.note, "--lines", "2-2")
        with self.assertRaisesRegex(converter.Refused, "select_nonempty_note"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_nonempty_note")

    def test_oversize_note_is_refused_without_scanning_characters(self):
        category = converter.unicodedata.category
        for size in (converter.NOTE_LIMIT + 1, converter.NOTE_LIMIT * 4):
            with mock.patch.object(converter.unicodedata, "category", wraps=category) as scan:
                with self.subTest(size=size), self.assertRaisesRegex(converter.Refused, "select_shorter_note"):
                    converter.safe_text("x" * size)
            self.assertEqual(scan.call_count, 0)
        with mock.patch.object(converter.unicodedata, "category", wraps=category) as scan:
            converter.safe_text("é" * (converter.NOTE_LIMIT // 2))
        self.assertEqual(scan.call_count, 1)

    def test_printable_ascii_skips_unicode_category_lookups(self):
        category = converter.unicodedata.category
        note = "Keep\t" + ANS
        with mock.patch.object(converter.unicodedata, "category", wraps=category) as scan:
            converter.safe_text(note)
        self.assertEqual(scan.call_count, 0)
        with mock.patch.object(converter.unicodedata, "category", wraps=category) as scan:
            converter.safe_text(note + "é")
        self.assertEqual(scan.call_count, 1)

    def test_printable_ascii_skips_per_character_validation(self):
        class Text(str):
            steps = 0

            def __iter__(self):
                for c in str.__iter__(self):
                    Text.steps += 1
                    yield c

        converter.safe_text(Text("Keep\t" + ANS))
        self.assertEqual(Text.steps, 0)

    def test_printable_ascii_skips_unicode_normalization(self):
        normalize = converter.unicodedata.normalize
        note = "Keep\t" + ANS
        with mock.patch.object(converter.unicodedata, "normalize", wraps=normalize) as scan:
            converter.safe_text(note)
        self.assertEqual(scan.call_count, 0)
        with mock.patch.object(converter.unicodedata, "normalize", wraps=normalize) as scan:
            converter.safe_text(note + "é")
        self.assertEqual(scan.call_count, 1)

    def test_printable_ascii_skips_joiner_scans(self):
        note = "Keep\t" + ANS
        with mock.patch.object(converter, "JOINERS", wraps=converter.JOINERS) as joiners:
            converter.safe_text(note)
        self.assertEqual(joiners.sub.call_count, 0)
        self.assertEqual(joiners.search.call_count, 0)

    def test_ascii_notes_skip_the_separate_ascii_scan(self):
        class Text(str):
            scans = 0

            def isascii(self):
                Text.scans += 1
                return str.isascii(self)

        converter.safe_text(Text("Ship now.\n" * 400))
        self.assertEqual(Text.scans, 0)

    def test_mixed_note_joiner_scan_is_reused(self):
        with mock.patch.object(converter, "JOINERS", wraps=converter.JOINERS) as joiners:
            converter.safe_text("Café\n" + ANS)
        self.assertEqual(joiners.sub.call_count + joiners.search.call_count, 1)

    def test_mixed_note_joiner_scan_skips_ascii_text(self):
        class Counted:
            def __init__(self, pattern):
                self.pattern = pattern
                self.scanned = 0

            def search(self, text, *args):
                self.scanned += len(text)
                return self.pattern.search(text, *args)

            def sub(self, replacement, text):
                self.scanned += len(text)
                return self.pattern.sub(replacement, text)

        counted = Counted(converter.JOINERS)
        with mock.patch.object(converter, "JOINERS", counted):
            converter.safe_text("é" + " x" * 999)
        self.assertEqual(counted.scanned, 1)

    def test_mixed_note_skips_printable_ascii_in_character_loop(self):
        # Count characters passed to the loop directly or in matched runs.
        class Text(str):
            steps = 0

            def __iter__(self):
                for c in str.__iter__(self):
                    Text.steps += 1
                    yield c

        finditer = converter.re.finditer

        def counted(pattern, text):
            for match in finditer(pattern, text):
                Text.steps += len(match[0])
                yield match

        note = Text("Ship now.\n" * 200 + "Café 東京")
        with mock.patch.object(converter.re, "finditer", side_effect=counted):
            converter.safe_text(note)
        self.assertEqual(Text.steps, 3)
        for c in ("\x00", "\x7f", "\u202e"):
            with self.subTest(c=c), self.assertRaisesRegex(converter.Refused, "control_characters"):
                converter.safe_text(note + c)

    def test_repeated_characters_lookup_their_category_once(self):
        category = converter.unicodedata.category
        with mock.patch.object(converter.unicodedata, "category", wraps=category) as scan:
            converter.safe_text("é" * 64 + "\n" + ANS)
        self.assertEqual(scan.call_count, 1)

    def test_repeated_characters_reuse_utf8_widths(self):
        note = "Café ☕ + 🍰" * 256
        self.assertEqual(len(note.encode()), converter.NOTE_LIMIT)
        with mock.patch.object(converter, "ord", wraps=ord, create=True) as lookup:
            converter.safe_text(note)
        self.assertEqual(lookup.call_count, 3)
        with self.assertRaisesRegex(converter.Refused, "select_shorter_note"):
            converter.safe_text(note + "x")

    def test_preview_entry_encodes_the_selected_note_once(self):
        class Text(str):
            encodings = 0

            def encode(self, encoding="utf-8", errors="strict"):
                Text.encodings += 1
                return str.encode(self, encoding, errors)

        real = converter.safe_text
        text = Text(ANS)

        def checked(value):
            result = real(value)
            if value is text:
                Text.encodings = 0
            return result

        with mock.patch.object(converter, "selected_text", return_value=("markdown", text)), \
                mock.patch.object(converter, "safe_text", side_effect=checked):
            result = self.convert(*self.args("markdown", self.note))
        self.assertEqual(result["memories"][0]["bytes"], len(ANS.encode()))
        self.assertEqual(Text.encodings, 1)

    def test_convert_encodes_a_selected_note_once(self):
        class Text(str):
            encodings = 0

            def encode(self, encoding="utf-8", errors="strict"):
                Text.encodings += 1
                return str.encode(self, encoding, errors)

            def strip(self, chars=None):
                stripped = str.strip(self, chars)
                return self if stripped == self else Text(stripped)

        class Raw(bytes):
            def decode(self, encoding="utf-8", errors="strict"):
                return Text(bytes.decode(self, encoding, errors))

        args = converter.parse(self.args("markdown", self.note))
        with mock.patch.object(converter, "read_source", return_value=Raw(ANS.encode())):
            result = converter.convert(args)
        self.assertEqual(result["memories"][0]["bytes"], len(ANS.encode()))
        self.assertEqual(Text.encodings, 1)

    def test_whole_note_is_not_split_into_lines(self):
        class Text(str):
            splits = 0

            def split(self, sep=None, maxsplit=-1):
                if sep == "\n":
                    Text.splits += 1
                return str.split(self, sep, maxsplit)

            def replace(self, old, new, count=-1):
                return Text(str.replace(self, old, new, count))

        class Raw(bytes):
            def decode(self, encoding="utf-8", errors="strict"):
                return Text(bytes.decode(self, encoding, errors))

        whole = converter.parse(self.args("markdown", self.note))
        for raw, note in (
            (b"# Summary\n" + ANS.encode() + b"\n# Other\nrest\n",
             "# Summary\n" + ANS + "\n# Other\nrest"),
            (b"line\r\nrow\r\n", "line\nrow"),
        ):
            Text.splits = 0
            self.assertEqual(converter.selected_text(whole, Raw(raw))[1], note)
            self.assertEqual(Text.splits, 0)
        Text.splits = 0
        ranged = converter.parse(self.args("markdown", self.note, "--lines", "1-1"))
        self.assertEqual(converter.selected_text(ranged, Raw(b"one\ntwo\n"))[1], "one")
        self.assertEqual(Text.splits, 1)

    def test_line_range_stops_splitting_after_end_line(self):
        class Text(str):
            parts = 0

            def split(self, sep=None, maxsplit=-1):
                result = str.split(self, sep, maxsplit)
                if sep == "\n":
                    Text.parts = len(result)
                return result

        class Raw(bytes):
            def decode(self, encoding="utf-8", errors="strict"):
                return Text(bytes.decode(self, encoding, errors))

        raw = Raw(("# Summary\n" + ANS + "\n" + "\n".join(f"line {i}" for i in range(3, 201))).encode())
        ranged = converter.parse(self.args("markdown", self.note, "--lines", "2-2"))
        Text.parts = 0
        self.assertEqual(converter.selected_text(ranged, raw)[1], ANS)
        self.assertEqual(Text.parts, 3)
        last = converter.parse(self.args("markdown", self.note, "--lines", "200-200"))
        self.assertEqual(converter.selected_text(last, raw)[1], "line 200")
        for bad in ("4-1", "200-201"):
            Text.parts = 0
            invalid = converter.parse(self.args("markdown", self.note, "--lines", bad))
            with self.subTest(bad=bad), self.assertRaisesRegex(converter.Refused, "invalid_lines"):
                converter.selected_text(invalid, raw)
            if bad == "4-1":
                self.assertEqual(Text.parts, 0)

    def test_line_range_hints_only_in_a_terminal(self):
        class Terminal(io.StringIO):
            def isatty(self):
                return True

        note = self.root / "note.txt"
        note.write_text("one\ntwo\n", encoding="utf-8")
        error = dict(version=1, status="error", reason="invalid_lines")
        cases = (
            ("0-2", "Use --lines START-END, such as --lines 1-2. Line numbers start at 1."),
            ("2-1", "Put the earlier line first. Use --lines 2-2 to select only line 2."),
            ("2-3", "Keep --lines within the text. A final newline adds no extra line."),
        )
        for spec, hint in cases:
            args = self.args("text", note, "--lines", spec)
            with self.subTest(spec=spec):
                self.assertEqual(self.run_adapter(args, ok=False), error)
                for out, err, expected in ((io.StringIO(), Terminal(), ""), (Terminal(), io.StringIO(), ""),
                                           (Terminal(), Terminal(), hint + "\n")):
                    with mock.patch.multiple(sys, argv=["context_import.py", *args], stdout=out, stderr=err):
                        self.assertEqual(converter.main(), 2)
                    self.assertEqual(out.getvalue(), converter.encode(error).decode() + "\n")
                    self.assertEqual(err.getvalue(), expected)

    def test_line_range_past_the_final_newline_is_refused(self):
        self.note.write_text("one\ntwo\n", encoding="utf-8")
        for spec in ("2-3", "3-3"):
            args = self.args("markdown", self.note, "--lines", spec)
            with self.subTest(spec=spec):
                with self.assertRaisesRegex(converter.Refused, "invalid_lines"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "invalid_lines")
        self.assertEqual(self.write(self.args("markdown", self.note, "--lines", "2-2"))["text"], "two")

    def test_surrogate_in_message_is_control_characters(self):
        self.chat.write_bytes(self.chat.read_bytes().replace(ANS.encode(), b"A\\uD800B"))
        args = self.args("chatgpt", self.chat, *SCOPE)
        with self.assertRaisesRegex(converter.Refused, "control_characters"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "control_characters")

    def test_hexadecimal_topic_slug_is_not_mistaken_for_a_secret(self):
        topic = "0123456789abcdef0123456789abcdef"
        result = self.convert(*self.args("markdown", self.note, "--topic", topic))
        self.assertEqual(result["memories"][0]["id"], "ctx-markdown-" + topic)

    def test_secret_token_topic_slug_is_refused(self):
        for topic in ("sk-proj-private_abcdefghj01234", "ghp_0123456789abcdef", "weekly_ghp_0123456789abcdef"):
            args = self.args("markdown", self.note, "--topic", topic)
            with self.subTest(topic=topic):
                with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")

    def test_single_line_selection_skips_speaker_scans(self):
        answer = "Assistant: " + " ".join([ANS] * 80)
        self.note.write_text("User: PRIVATE_QUESTION\n" + answer, encoding="utf-8")
        args = self.args("markdown", self.note)
        with mock.patch.object(converter, "SPEAKER", wraps=converter.SPEAKER) as speaker:
            chosen = self.convert(*args, "--lines", "2-2")
            self.assertEqual(chosen["memories"][0]["sha256"], converter.digest(answer.encode()))
            self.assertEqual(speaker.finditer.call_count, 0)
            with self.assertRaisesRegex(converter.Refused, "select_one_note"):
                self.convert(*args)
        self.assertEqual(speaker.finditer.call_count, 1)

    def test_speaker_scan_stops_at_the_second_match(self):
        class Counted:
            def __init__(self, pattern):
                self.pattern = pattern
                self.matches = 0

            def findall(self, text):
                found = self.pattern.findall(text)
                self.matches += len(found)
                return found

            def finditer(self, text):
                for match in self.pattern.finditer(text):
                    self.matches += 1
                    yield match

        self.note.write_text("User: turn\n" * 20 + ANS)
        counted = Counted(converter.SPEAKER)
        with mock.patch.object(converter, "SPEAKER", counted):
            with self.assertRaisesRegex(converter.Refused, "select_one_note"):
                self.convert(*self.args("markdown", self.note))
        self.assertEqual(counted.matches, 2)

    def test_high_entropy_scan_stops_at_the_first_match(self):
        matches = 0
        real_findall = converter.re.findall
        real_finditer = converter.re.finditer

        def counted_findall(pattern, text, *args, **kwargs):
            nonlocal matches
            found = real_findall(pattern, text, *args, **kwargs)
            matches += len(found)
            return found

        def counted_finditer(pattern, text, *args, **kwargs):
            nonlocal matches
            for match in real_finditer(pattern, text, *args, **kwargs):
                matches += 1
                yield match

        self.note.write_text("A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8\n" * 20, encoding="utf-8")
        with mock.patch.object(converter.re, "findall", side_effect=counted_findall), \
                mock.patch.object(converter.re, "finditer", side_effect=counted_finditer):
            with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
                self.convert(*self.args("markdown", self.note))
        self.assertEqual(matches, 1)

    def test_long_tokens_skip_python_digit_checks(self):
        checks = 0

        def counted(items):
            nonlocal checks
            for item in items:
                checks += 1
                if item:
                    return True
            return False

        with mock.patch.object(converter, "any", side_effect=counted, create=True):
            converter.safe_text("g" * 2000)
        self.assertEqual(checks, 0)
        with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
            converter.safe_text("ghijklmnopqrstuvwxyz0123456789" * 2)

    def test_joiners_of_emoji_and_words_are_kept(self):
        # A joined emoji, Persian with its usual joiner and a word with a place to break it.
        for value in ("Ask the \U0001f469\u200d\U0001f4bb first.",
                      "\u0646\u0645\u06cc\u200c\u062e\u0648\u0627\u0647\u06cc\u0645", "Donau\u00addampf"):
            self.note.write_text(value, encoding="utf-8")
            with self.subTest(value=ascii(value)):
                result = self.convert(*self.args("markdown", self.note))
                self.assertEqual(result["memories"][0]["bytes"], len(value.encode()))
        for c in ("\u200b", "\u200e", "\u2060", "\u2066", "\ufeff", "\U000e0041"):
            with self.subTest(c=ascii(c)), self.assertRaisesRegex(converter.Refused, "control_characters"):
                converter.safe_text("Keep" + c + " it")
        with self.assertRaisesRegex(converter.Refused, "select_nonempty_note"):
            converter.safe_text("\u200d \u00ad")

    def test_private_use_characters_are_refused(self):
        args = self.args("markdown", self.note)
        answer = "Assistant: " + ANS
        for c in ("\ue000", "\uf8ff", "\U000f0000", "\U0010fffd"):
            self.note.write_text("U" + c + "ser: PRIVATE_QUESTION\n" + answer, encoding="utf-8")
            with self.subTest(c=ascii(c)), self.assertRaisesRegex(converter.Refused, "control_characters"):
                self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "control_characters")
        self.assertEqual(self.write([*args, "--lines", "2-2"])["text"], answer)

    def test_noncharacters_cannot_hide_a_transcript(self):
        args = self.args("markdown", self.note)
        answer = "Assistant: " + ANS
        for c in ("\ufdd0", "\ufffe", "\U0001fffe", "\U0010ffff"):
            self.note.write_text("U" + c + "ser: PRIVATE_QUESTION\n" + answer, encoding="utf-8")
            with self.subTest(c=ascii(c)), self.assertRaisesRegex(converter.Refused, "control_characters"):
                self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "control_characters")
        self.assertEqual(self.write([*args, "--lines", "2-2"])["text"], answer)

    def test_a_joiner_does_not_hide_a_secret(self):
        for c in ("\u200c", "\u200d", "\u00ad"):
            for secret in ("sk-proj-PRI%sVATE_abcdefghj01234", "pass%sword: PRIVATE", "%ssk-proj-PRIVATE_abcdefghj01234",
                           "x%ssk-proj-PRIVATE_abcdefghj01234", "A1b2C3d4E5f6G7h8%sI9j0K1l2M3n4O5p6Q7r8"):
                with self.subTest(c=ascii(c), secret=secret), \
                        self.assertRaisesRegex(converter.Refused, "sensitive_content"):
                    converter.safe_text("Note " + secret % c)

    def test_only_high_entropy_tokens_need_path_checks(self):
        path = "src/components/dashboard/analytics/WeeklyRevenueChart"
        note = " ".join([path, "src/v1/" * 6] * 32 + [path + "2"])
        with mock.patch.object(converter, "path_like", wraps=converter.path_like) as check:
            converter.safe_text(note)
        check.assert_called_once_with(path + "2")
        with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
            converter.safe_text("docs/WeeklyRevenueChartComponentsDashboard2")

    def test_a_long_path_is_no_secret(self):
        for path in ("src/components/dashboard/analytics/WeeklyRevenueChart2.tsx",
                     "/srv/web/tests/e2e/dashboard/analytics_page/weekly-revenue-2.spec.ts",
                     "https://example.com/acme/shop/blob/main/db/migrations/20261230_add_weekly_revenue.sql"):
            with self.subTest(path=path):
                converter.safe_text("Edit " + path + " first.")

    def test_a_key_with_a_slash_is_still_refused(self):
        for secret in ("mAdeXUpnKEYS/N7OTREAL/bOxTsiNAEXAMPLEONLY",
                       "A1b2C3d4E5f6G7h8I9j0/K1l2M3n4O5p6Q7r8",
                       "A1b2C3d4E5f6+G7h8I9j0/K1l2M3n4O5p6Q7r8==",
                       "abcdefgh/ijklmnop/qrstuvwx/12345678+abcdef=",
                       # The words around a key do not make it one of them.
                       "src/components/dashboard/analytics/A1b2C3d4E5f6G7h8I9j0",
                       "/hooks/T0A1B2C3D4/B5E6F7G8H9/A1b2C3d4E5f6G7h8I9j0",
                       "docs/a1b2c3d4e5f6g7h8/weekly_revenue_chart",
                       "/account/recover/A1B2C-D3E4F-G5H6I-J7K8L",
                       # Neither do slashes around something that is too long by itself.
                       "docs/abcdefghij-klmnopqrst-uvwxyzabcd-12345678/chart"):
            with self.subTest(secret=secret), self.assertRaisesRegex(converter.Refused, "sensitive_content"):
                converter.safe_text("Use " + secret + " first.")

    def test_manual_transcripts_require_a_single_selected_answer(self):
        self.note.write_text("**User**: PRIVATE_QUESTION\n**Assistant**: " + ANS)
        with self.assertRaisesRegex(converter.Refused, "select_one_note"):
            self.convert(*self.args("instinct", self.note))
        chosen = self.convert(*self.args("instinct", self.note, "--lines", "2-2"))
        self.assertEqual(chosen["memories"][0]["source"], "instinct")
        self.assertNotIn("PRIVATE", str(chosen))

    def test_blockquoted_transcript_requires_a_single_selected_answer(self):
        args = self.args("markdown", self.note)
        answer = "> Assistant: " + ANS
        for mark in ("> ", ">>", "> > ### "):
            self.note.write_text(mark + "User: PRIVATE_QUESTION\n" + answer, encoding="utf-8")
            with self.subTest(mark=mark), self.assertRaisesRegex(converter.Refused, "select_one_note"):
                self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")
        self.assertEqual(self.write([*args, "--lines", "2-2"])["text"], answer)

    def test_list_transcript_requires_a_single_selected_answer(self):
        args = self.args("markdown", self.note)
        for first, second in (("-", "-"), ("+", "+"), ("*", "*"), ("1.", "2."), ("1)", "2)"),
                              ("- >", "- >"), ("1. -", "2. -")):
            answer = second + " Assistant: " + ANS
            self.note.write_text(first + " User: PRIVATE_QUESTION\n" + answer, encoding="utf-8")
            with self.subTest(first=first), self.assertRaisesRegex(converter.Refused, "select_one_note"):
                self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")
        self.assertEqual(self.write([*args, "--lines", "2-2"])["text"], answer)

    def test_a_list_of_who_does_what_is_a_note(self):
        for note in ("- Claude: reviews every pull request\n- Codex: writes the code\n- Grok: reads the news\n",
                     "1. Codex: writes the change\n2. Claude: reads it before it lands\n",
                     "- **Claude Code**: reviews\n- **Codex**: writes\n",
                     "- Claude\n- Codex\n",
                     "## Claude\nReviews every pull request.\n\n## Codex\nWrites the code.\n",
                     "> Codex: one job at a time\n> Claude: two jobs at a time\n",
                     "- User: can read reports\n- Human: approves the payment\n",
                     # One answer that names them is still one.
                     "Assistant: This is who does what.\n- Claude: reviews\n- Codex: writes\n"):
            self.note.write_text(note, encoding="utf-8")
            with self.subTest(note=note):
                self.assertEqual(self.convert(*self.args("markdown", self.note))["status"], "preview")

    def test_agents_that_speak_in_turns_require_a_single_selected_answer(self):
        # Without a person there, only a second turn of the same one tells them from a list of agents.
        for first, second in (("- Claude: ", "- Codex: "), ("> Claude Code: ", "> Codex: "),
                              ("### Claude\n", "### Codex\n")):
            self.note.write_text(first + "PRIVATE_PLAN\n" + second + ANS + "\n" + first.lower() + "Agreed.\n",
                                 encoding="utf-8")
            args = self.args("markdown", self.note)
            with self.subTest(first=first):
                with self.assertRaisesRegex(converter.Refused, "select_one_note"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")

    def test_bold_speaker_headings_require_a_single_selected_answer(self):
        self.note.write_text("### **User**\nPRIVATE_QUESTION\n### **Assistant**\n" + ANS, encoding="utf-8")
        args = self.args("markdown", self.note)
        with self.assertRaisesRegex(converter.Refused, "select_one_note"):
            self.convert(*args)
        self.assertEqual(self.write([*args, "--lines", "4-4"])["text"], ANS)

    def test_bold_italic_transcript_requires_a_single_selected_answer(self):
        args = self.args("markdown", self.note)
        answer = "***Assistant***: " + ANS
        self.note.write_text("***User***: PRIVATE_QUESTION\n" + answer, encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "select_one_note"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")
        self.assertEqual(self.write([*args, "--lines", "2-2"])["text"], answer)

    def test_speaker_headings_with_closing_marks_require_one_answer(self):
        args = self.args("markdown", self.note)
        answer = "### Assistant #\n" + ANS
        self.note.write_text("### **User** ###\nPRIVATE_QUESTION\n" + answer, encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "select_one_note"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")
        self.assertEqual(self.write([*args, "--heading", "Assistant"])["text"], answer)
        self.assertIsNone(converter.SPEAKER.search("User #\n### Assistant#"))

    def test_variation_selectors_cannot_hide_a_transcript(self):
        args = self.args("markdown", self.note)
        answer = "Assistant: " + ANS
        for selector in ("\u180b", "\u180c", "\u180d", "\u180f", "\ufe0f"):
            self.note.write_text("U" + selector + "ser: PRIVATE_QUESTION\n" + answer, encoding="utf-8")
            with self.subTest(selector=ascii(selector)), self.assertRaisesRegex(converter.Refused, "select_one_note"):
                self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")
        self.assertEqual(self.write([*args, "--lines", "2-2"])["text"], answer)

    def test_underscored_transcript_requires_a_single_selected_answer(self):
        self.note.write_text("__User__\nPRIVATE_QUESTION\n__Assistant__\n" + ANS)
        args = self.args("markdown", self.note)
        with self.assertRaisesRegex(converter.Refused, "select_one_note"):
            self.convert(*args)
        chosen = self.convert(*self.args("markdown", self.note, "--lines", "4-4"))
        self.assertEqual(chosen["memories"][0]["bytes"], len(ANS.encode()))

    def test_coding_agent_transcripts_require_a_single_selected_answer(self):
        args = self.args("markdown", self.note)
        for agent in ("Claude Code", "Codex", "Devin"):
            answer = agent + ": " + ANS
            self.note.write_text("User: PRIVATE_QUESTION\n" + answer, encoding="utf-8")
            with self.subTest(agent=agent), self.assertRaisesRegex(converter.Refused, "select_one_note"):
                self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")
        self.assertEqual(self.write([*args, "--lines", "2-2"])["text"], answer)

    def test_copied_chat_page_requires_a_single_selected_answer(self):
        for mark in ("", "##### "):
            self.note.write_text(mark + "You said:\nPRIVATE_QUESTION\n" + mark + "ChatGPT said:\n" + ANS)
            with self.subTest(mark=mark), self.assertRaisesRegex(converter.Refused, "select_one_note"):
                self.convert(*self.args("markdown", self.note))
            chosen = self.convert(*self.args("markdown", self.note, "--lines", "4-4"))
            self.assertEqual(chosen["memories"][0]["bytes"], len(ANS.encode()))
        self.note.write_text("You said: ship weekly.\nyou\nyou: " + ANS)
        self.assertEqual(self.convert(*self.args("markdown", self.note))["status"], "preview")

    def test_copied_gemini_transcript_requires_a_single_selected_answer(self):
        for mark in ("", "##### "):
            self.note.write_text(mark + "You said\nPRIVATE_QUESTION\n" + mark + "Gemini said\n" + ANS)
            args = self.args("markdown", self.note)
            with self.subTest(mark=mark):
                with self.assertRaisesRegex(converter.Refused, "select_one_note"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")
            chosen = self.convert(*self.args("markdown", self.note, "--lines", "4-4"))
            self.assertEqual(chosen["memories"][0]["bytes"], len(ANS.encode()))
        self.note.write_text("Gemini said the check passed.\nKeep using Gemini for reviews.")
        self.assertEqual(self.convert(*self.args("markdown", self.note))["status"], "preview")

    def test_unicode_line_separators_require_a_single_selected_answer(self):
        args = self.args("markdown", self.note)
        answer = "Assistant: " + ANS
        for separator in ("\u2028", "\u2029"):
            self.note.write_text("User: PRIVATE_QUESTION" + separator + answer, encoding="utf-8")
            with self.subTest(separator=ascii(separator)), self.assertRaisesRegex(converter.Refused, "select_one_note"):
                self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")
        self.assertEqual(self.write([*args, "--lines", "2-2"])["text"], answer)

    def test_invalid_heading_names_the_rules_to_use(self):
        reason = "invalid_heading_use_nonempty_printable_title_up_to_128"
        for heading in ("", "x" * 129, "bad\ntitle"):
            args = self.args("markdown", self.note, "--heading", heading)
            with self.subTest(heading=heading):
                with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)
        chosen = self.write(self.args("markdown", self.note, "--heading", "Summary"))
        self.assertEqual(chosen["text"], "# Summary\n" + ANS)

    def test_invalid_arguments_say_to_check_help(self):
        self.assertEqual(self.run_adapter([], ok=False)["reason"], "arguments_check_help")

    def test_no_implicit_secret_transfer_or_echo(self):
        for secret in ("api_key = PRIVATE", "Authorization: Bearer PRIVATE_VALUE", "SESSION_ID=PRIVATE",
                       "Meeting passcode: 482913", "PASS_CODE=PRIVATE", "pass-code: PRIVATE", "pass code: PRIVATE",
                       "passphrase: PRIVATE", "PASS_PHRASE=PRIVATE", "pass-phrase: PRIVATE", "pass phrase: PRIVATE",
                       "ACCESS_KEY_ID=PRIVATE", "access-key-id: PRIVATE", "access key id: PRIVATE", "accesskeyid=PRIVATE",
                       "password: PRIVATE", "sk-proj-PRIVATE_abcdefghj01234", "-----BEGIN PRIVATE KEY-----",
                       "_api_key_ = PRIVATE", "__password__: PRIVATE", "_glrt-PRIVATE0abcdefghj0123_", 
                       "https://user:PRIVATE@example.invalid", "GITHUB_TOKEN='PRIVATE'"):
            self.note.write_text(secret)
            with self.subTest(length=len(secret)), self.assertRaisesRegex(converter.Refused, "sensitive_content"):
                self.convert(*self.args("markdown", self.note))
        status = self.run_adapter(self.args("markdown", self.note), ok=False)
        self.assertEqual(status["reason"], "sensitive_content")
        self.run_adapter(["--PRIVATE_INVALID"], ok=False)
        self.assertFalse(self.output.exists())

    def test_stripe_key_without_label_is_refused(self):
        args = self.args("markdown", self.note)
        for prefix in ("sk_live_", "sk_test_", "rk_live_", "rk_test_"):
            self.note.write_text("Billing uses " + prefix + "PRIVATE0abcdefghj01234", encoding="utf-8")
            with self.subTest(prefix=prefix), self.assertRaisesRegex(converter.Refused, "sensitive_content"):
                self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text("Live billing uses the sk_live_ prefix.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_webhook_secret_without_label_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("Webhook uses whsec_PRIVATE0abcdefghj01234", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text("Webhook verification uses the whsec_ prefix.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_gitlab_runner_token_without_label_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("Runner uses glrt-PRIVATE0abcdefghj0123", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text("GitLab runner tokens use the glrt- prefix.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_gitlab_deploy_token_without_label_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("Deploy uses gldt-PRIVATE0abcdefghj0123", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text("GitLab deploy tokens use the gldt- prefix.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_gitlab_feed_token_without_label_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("Feed uses glft-PRIVATE0abcdefghj0123", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text("GitLab feed tokens use the glft- prefix.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_gitlab_pipeline_trigger_token_without_label_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("Trigger uses glptt-PRIVATE0abcdefghj0123", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text("GitLab pipeline trigger tokens use the glptt- prefix.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_gitlab_ci_job_token_without_label_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("Job uses glcbt-PRIVATE0abcdefghj0123", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text("GitLab CI job tokens use the glcbt- prefix.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_telegram_bot_token_in_base_url_is_refused(self):
        args = self.args("markdown", self.note)
        url = "https://example.invalid/bot123456789"
        self.note.write_text(url + ":PRIVATEABC0123456789abcdefghijABCDE", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text(url, encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_telegram_bot_token_without_label_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("Bot 123456789:ABCDEFGHIJ0123456789abcdefghijABCDE", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text("Bot 123456789:ABCDEFGHIJ0123456789abcdefghijABCD-", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
            self.convert(*args)
        self.note.write_text("Telegram bot tokens use a numeric bot ID and a colon.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_slack_app_level_token_without_label_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("Slack app uses xapp-PRIVATE0abcdefghj0123", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text("Slack app-level tokens use the xapp- prefix.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_slack_browser_tokens_without_label_are_refused(self):
        args = self.args("markdown", self.note)
        for prefix in ("xoxc-", "xoxd-"):
            self.note.write_text("Slack browser uses " + prefix + "PRIVATE0abcdefghj0123", encoding="utf-8")
            with self.subTest(prefix=prefix), self.assertRaisesRegex(converter.Refused, "sensitive_content"):
                self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text("Slack browser tokens use xoxc- and xoxd- prefixes.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_huggingface_token_without_label_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("Model download uses hf_PRIVATEabcdefghjklmnopqrstuvwxyz", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text("Hugging Face tokens use the hf_ prefix.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_scheme_relative_url_password_is_refused(self):
        args = self.args("markdown", self.note)
        for user in ("user", ""):
            self.note.write_text(f"[Cache](//{user}:PRIVATE@example.invalid:6379/0)", encoding="utf-8")
            with self.subTest(user=user), self.assertRaisesRegex(converter.Refused, "sensitive_content"):
                self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text("[Cache](//example.invalid:6379/0)", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_url_password_without_username_is_refused(self):
        args = self.args("markdown", self.note)
        for scheme in ("redis", "rediss", "amqp"):
            self.note.write_text("Cache: " + scheme + "://:PRIVATE@example.invalid:6379/0", encoding="utf-8")
            with self.subTest(scheme=scheme), self.assertRaisesRegex(converter.Refused, "sensitive_content"):
                self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text("Cache: redis://example.invalid:6379/0", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_review_binds_source_selector_and_author_prevents_overwrite(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        save = ["--expect", key, "--out", str(self.output)]
        for changed in (args + ["--author", "new"], args[:-1] + ["1-2"]):
            with self.assertRaisesRegex(converter.Refused, "changed"):
                self.convert(*changed, *save)
        self.note.write_text("Changed\n" + ANS)
        with self.assertRaisesRegex(converter.Refused, "changed"):
            self.convert(*args, *save)
        self.assertFalse(self.output.exists())
        self.output.write_text("existing")
        new = self.convert(*args)["preview_sha256"]
        self.run_adapter([*args, "--expect", new, "--out", str(self.output)], ok=False)
        self.assertEqual(self.output.read_text(), "existing")

    def test_invalid_expect_is_refused_without_reading_source(self):
        reason = "invalid_expect_use_preview_sha256"
        with mock.patch.object(converter, "read_source", wraps=converter.read_source) as read:
            for value in ("a" * 63, "g" * 64):
                args = self.args("markdown", self.note, "--expect", value, "--out", str(self.output))
                with self.subTest(value=value):
                    with self.assertRaisesRegex(converter.Refused, reason):
                        self.convert(*args)
                    self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)
        read.assert_not_called()
        self.assertFalse(self.output.exists())

    def test_changed_preview_reason_says_to_review_again(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        save = [*args, "--expect", key, "--out", str(self.output)]
        self.note.write_text("Changed\n" + ANS)
        with self.assertRaisesRegex(converter.Refused, "^changed_since_preview_review_again$"):
            self.convert(*save)
        self.assertEqual(self.run_adapter(save, ok=False)["reason"], "changed_since_preview_review_again")
        self.assertFalse(self.output.exists())

    def test_write_without_expect_reason_says_to_preview_without_out(self):
        save = self.args("markdown", self.note, "--lines", "2-2", "--out", str(self.output))
        with self.assertRaisesRegex(converter.Refused, "^review_required_preview_without_out$"):
            self.convert(*save)
        self.assertEqual(self.run_adapter(save, ok=False)["reason"], "review_required_preview_without_out")
        self.assertFalse(self.output.exists())

    def test_rejects_nonregular_sources_and_unknown_or_ambiguous_sections(self):
        self.note.write_text("# Repeated\nfirst\n# Repeated\nsecond")
        for flags in (["--heading", "Repeated"], ["--heading", "Missing"], ["--lines", "4-1"],
                      ["--lines", "1-6"], ["--conversation", "x"], ["--out", str(self.output)]):
            with self.assertRaises(converter.Refused):
                self.convert(*self.args("markdown", self.note, *flags))
        folder = self.root / "directory.md"
        folder.mkdir()
        with self.assertRaises(converter.Refused):
            self.convert(*self.args("markdown", folder))
        if os.name != "nt":
            link = self.root / "linked.md"
            link.symlink_to(self.note)
            pipe = self.root / "pipe.md"
            os.mkfifo(pipe)
            for path in (pipe, link):
                with self.assertRaises(converter.Refused):
                    self.convert(*self.args("markdown", path))
            os.link(self.note, self.root / "hardlink.md")
            with self.assertRaises(converter.Refused):
                self.convert(*self.args("markdown", self.note))

    def test_unknown_json_and_duplicate_fields_never_print_raw_data(self):
        args = self.args("chatgpt", self.chat, *SCOPE)
        self.chat.write_bytes(b'[{"id":"PRIVATE_A","id":"PRIVATE_B"}]')
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "duplicate_fields")
        self.chat.write_bytes(b"\xffPRIVATE_DATA")
        self.run_adapter(args, ok=False)
        self.assertFalse(self.output.exists())

    @unittest.skipIf(os.name == "nt", "Windows does not open directories with os.open")
    def test_written_packet_flushes_the_directory_entry(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        save = [*args, "--expect", key, "--out", str(self.output)]
        with mock.patch.object(converter.os, "fsync", wraps=converter.os.fsync) as sync:
            self.assertEqual(self.convert(*save)["status"], "written")
        self.assertEqual(sync.call_count, 2)

    def test_failed_packet_write_removes_incomplete_output(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        save = [*args, "--expect", key, "--out", str(self.output)]
        with mock.patch.object(converter.os, "fsync", side_effect=OSError("disk full")):
            with self.assertRaises(OSError):
                self.convert(*save)
        self.assertFalse(self.output.exists())
        self.assertEqual(self.convert(*save)["status"], "written")

    def test_windows_path_creation_time_and_handle_change_time_are_distinct(self):
        # Windows path stat can expose creation time as ctime while fstat
        # reports metadata change time. Both readings must retain identity.
        path_stat, handle_stat = Path.lstat, os.fstat
        for source, path, extra in (("markdown", self.note, ["--lines", "2-2"]),
                                    ("claude-memory", self.root / "export.zip", ["--member", "note.md"])):
            if source == "claude-memory":
                path.write_bytes(archive([("note.md", ANS)]))

            def reading(info, ctime, birthtime=10, **overrides):
                fields = {name: getattr(info, name) for name in
                          ("st_mode", "st_ino", "st_dev", "st_nlink", "st_size", "st_mtime_ns")}
                fields.update(st_ctime_ns=ctime, st_birthtime_ns=birthtime)
                fields.update(overrides)
                return mock.Mock(**fields)

            def before(selected):
                return reading(path_stat(selected), 10) if selected == path else path_stat(selected)

            for changed in (None, "st_ctime_ns", "st_mtime_ns", "path_mtime",
                            "path_identity", "path_size", "birthtime", "link"):
                calls = []

                def handle(fd):
                    info = handle_stat(fd)
                    calls.append(info)
                    fields = {}
                    if len(calls) == 1:
                        if changed == "path_mtime":
                            fields["st_mtime_ns"] = info.st_mtime_ns + 1
                        if changed == "path_identity":
                            fields["st_ino"] = info.st_ino + 1
                        if changed == "path_size":
                            fields["st_size"] = info.st_size + 1
                        if changed == "link":
                            fields["st_nlink"] = 2
                    if changed == "st_mtime_ns" and len(calls) == 2:
                        fields["st_mtime_ns"] = info.st_mtime_ns + 1
                    return reading(info, 31 if changed == "st_ctime_ns" and len(calls) == 2 else 30,
                                   birthtime=11 if changed == "birthtime" else 10, **fields)

                platform = SimpleNamespace(**dict(vars(os), name="nt", fstat=handle))
                with (self.subTest(source=source, changed=changed),
                      mock.patch.object(Path, "lstat", autospec=True, side_effect=before),
                      mock.patch.object(converter, "os", platform)):
                    args = self.args(source, path, *extra)
                    if changed is None:
                        result = self.convert(*args)
                        self.assertEqual(result["memories"][0]["sha256"], converter.digest(ANS.encode()))
                    else:
                        with self.assertRaisesRegex(converter.Refused, "source_changed"):
                            self.convert(*args)

    def test_plain_source_read_requests_one_byte_past_checked_size(self):
        requested = []

        class Counted(io.FileIO):
            def read(self, size=-1):
                requested.append(size)
                return super().read(size)

        raw = ANS.encode()
        self.note.write_bytes(raw)
        with mock.patch.object(converter.os, "fdopen", Counted):
            self.assertEqual(converter.source_file(self.note, converter.TEXT_LIMIT), raw)
        self.assertEqual(requested, [len(raw) + 1])

    def test_source_change_with_restored_mtime_is_refused(self):
        real = converter.os.fstat
        for source, path, extra in (("markdown", self.note, []),
                                    ("claude-memory", self.root / "export.zip", ["--member", "note.md"])):
            if source == "claude-memory":
                path.write_bytes(archive([("note.md", ANS)]))
            calls = []

            def changed(fd):
                info = real(fd)
                calls.append(info)
                if len(calls) == 2:
                    return mock.Mock(st_size=info.st_size, st_mtime_ns=info.st_mtime_ns,
                                     st_ctime_ns=info.st_ctime_ns + 1)
                return info

            with self.subTest(source=source), mock.patch.object(converter.os, "fstat", side_effect=changed):
                with self.assertRaisesRegex(converter.Refused, "source_changed"):
                    self.convert(*self.args(source, path, *extra))

    def test_existing_output_is_refused_without_reading_source_again(self):
        args = self.args("chatgpt", self.chat, *SCOPE)
        key = self.convert(*args)["preview_sha256"]
        save = [*args, "--expect", key, "--out", str(self.output)]
        self.assertEqual(self.convert(*save)["status"], "written")
        packet = self.output.read_bytes()
        with mock.patch.object(converter, "source_file", wraps=converter.source_file) as read:
            for _ in range(3):
                with self.assertRaises((converter.Refused, OSError)):
                    self.convert(*save)
            with self.assertRaisesRegex(converter.Refused, "output_exists_choose_new_path"):
                self.convert(*save[:-1], str(self.output) + os.sep)
        self.assertEqual(read.call_count, 0)
        self.assertEqual(self.output.read_bytes(), packet)

    def test_existing_output_reason_says_to_choose_a_new_path(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        self.write(args)
        packet = self.output.read_bytes()
        save = [*args, "--expect", self.convert(*args)["preview_sha256"], "--out"]
        status = self.run_adapter([*save, str(self.output)], ok=False)
        self.assertEqual(status["reason"], "output_exists_choose_new_path")
        self.assertEqual(self.output.read_bytes(), packet)
        other = self.root / "second-note.json"
        self.assertEqual(self.run_adapter([*save, str(other)])["status"], "written")
        self.assertEqual(other.read_bytes(), packet)

    def test_output_created_during_read_is_refused_as_existing(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        save = [*args, "--expect", key, "--out", str(self.output)]
        real_read = converter.read_source

        def race(parsed):
            raw = real_read(parsed)
            self.output.write_text("existing", encoding="utf-8")
            return raw

        with mock.patch.object(converter, "read_source", side_effect=race):
            with self.assertRaisesRegex(converter.Refused, "output_exists_choose_new_path"):
                self.convert(*save)
        self.assertEqual(self.output.read_text(encoding="utf-8"), "existing")

    def test_invalid_output_path_is_refused_without_reading_source(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        for name in (".spool", ".git"):
            (self.root / name).mkdir()
        with mock.patch.object(converter, "source_file", wraps=converter.source_file) as read:
            for out in ("project-note.json", self.root / "packet.txt", self.root / ".spool" / "packet.json",
                        self.root / ".git" / "packet.json", self.root / "missing" / "packet.json"):
                with self.subTest(out=str(out)), self.assertRaises((converter.Refused, OSError)):
                    self.convert(*args, "--expect", key, "--out", str(out))
                self.assertFalse(os.path.lexists(out))
        self.assertEqual(read.call_count, 0)

    def test_invalid_topic_or_author_names_the_value_to_fix(self):
        cases = (
            (self.args("markdown", self.note, "--topic", "PRIVATE_TOPIC"),
             "invalid_topic_use_lowercase_slug_up_to_32"),
            (self.args("markdown", self.note, "--author", "PRIVATE/author"),
             "invalid_author_use_existing_team_id"),
        )
        for args, reason in cases:
            with self.subTest(reason=reason):
                with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)
        self.assertEqual(self.convert(*self.args("markdown", self.note))["status"], "preview")

    def test_project_import_names_chatgpt_only_flags_to_remove(self):
        path = self.root / "AGENTS.md"
        path.write_text(ANS, encoding="utf-8")
        args = self.args("project", path)
        for name in ("conversation", "project", "message"):
            invalid = [*args, "--" + name, "PRIVATE_ID"]
            reason = f"remove_{name}_flag_for_non_chatgpt_source"
            with self.subTest(name=name):
                with self.assertRaisesRegex(converter.Refused, reason):
                    self.convert(*invalid)
                self.assertEqual(self.run_adapter(invalid, ok=False)["reason"], reason)
        self.assertEqual(self.write(args)["text"], ANS)

    def test_invalid_chatgpt_project_names_the_flag_value_to_fix(self):
        args = self.args("chatgpt", self.chat, "--conversation", CONVERSATION,
                         "--project", "bad/id", "--message", MESSAGE)
        reason = "invalid_project_use_exact_chatgpt_project_id"
        with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)

    def test_invalid_selector_is_refused_without_reading_source(self):
        cases = [
            self.args("chatgpt", self.chat),
            self.args("chatgpt", self.chat, "--conversation", "bad/id", "--message", MESSAGE),
            self.args("chatgpt", self.chat, "--conversation", CONVERSATION, "--project", "bad/id",
                      "--message", MESSAGE),
            self.args("markdown", self.note, "--conversation", CONVERSATION),
            self.args("markdown", self.note, "--lines", "4-1"),
            self.args("markdown", self.note, "--lines", "0-2"),
            self.args("markdown", self.note, "--heading", ""),
            self.args("markdown", self.note, "--heading", "x" * 129),
        ]
        with mock.patch.object(converter, "source_file", wraps=converter.source_file) as read:
            for args in cases:
                with self.subTest(args=args), self.assertRaises(converter.Refused):
                    self.convert(*args)
        self.assertEqual(read.call_count, 0)

    def test_invalid_archive_member_is_refused_without_reading_source(self):
        bundle = self.root / "export.zip"
        bundle.write_bytes(archive([("note.md", ANS)]))
        with mock.patch.object(converter, "source_file", wraps=converter.source_file) as read:
            for member in ("../bad.md", "/bad.md", "x\\y.md", "c:bad.md", "a" * 513 + ".md"):
                with self.subTest(member=member), self.assertRaisesRegex(converter.Refused, "invalid_member"):
                    self.convert(*self.args("claude-memory", bundle, "--member", member))
        self.assertEqual(read.call_count, 0)

    def test_oversized_archive_member_is_refused_without_splitting(self):
        class Member(str):
            splits = 0

            def split(self, sep=None, maxsplit=-1):
                Member.splits += 1
                return str.split(self, sep, maxsplit)

        bundle = self.root / "export.zip"
        args = converter.parse(self.args("chatgpt", bundle, *SCOPE, "--member", "a/b"))
        args.member = Member("/" * 10000)
        with self.assertRaisesRegex(converter.Refused, "invalid_member"):
            converter.read_source(args)
        self.assertEqual(Member.splits, 0)

    def test_missing_or_file_output_parent_reports_output_path(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        for out in (self.root / "missing" / "packet.json", self.note / "packet.json"):
            save = [*args, "--expect", key, "--out", str(out)]
            with self.subTest(out=str(out)):
                with self.assertRaisesRegex(converter.Refused, "output_path"):
                    self.convert(*save)
                self.assertEqual(self.run_adapter(save, ok=False)["reason"], "output_path")

    def test_expect_without_output_reason_says_to_add_out(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        missing_out = [*args, "--expect", key]
        with self.assertRaisesRegex(converter.Refused, "^expect_requires_out$"):
            self.convert(*missing_out)
        self.assertEqual(self.run_adapter(missing_out, ok=False)["reason"], "expect_requires_out")

    def test_missing_or_file_source_path_reports_source_path(self):
        for path in (self.root / "missing.md", self.note / "missing.md"):
            args = self.args("markdown", path)
            with self.subTest(path=str(path)):
                with self.assertRaisesRegex(converter.Refused, "source_path"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "source_path")

    def test_symlink_loops_report_the_affected_path(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        # Python 3.9 raises RuntimeError for a symlink loop in Path.resolve.
        with mock.patch.object(Path, "resolve", side_effect=RuntimeError("Symlink loop")):
            with self.assertRaisesRegex(converter.Refused, "source_path"):
                self.convert(*args)
            with self.assertRaisesRegex(converter.Refused, "output_path"):
                self.convert(*args, "--expect", key, "--out", str(self.output))

    def test_nul_byte_in_source_or_output_path_is_refused(self):
        with self.assertRaisesRegex(converter.Refused, "source_path"):
            self.convert(*self.args("markdown", str(self.root / "bad\x00.md")))
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        with self.assertRaisesRegex(converter.Refused, "output_path"):
            self.convert(*args, "--expect", key, "--out", str(self.root / "bad\x00.json"))

    def test_deeply_nested_json_is_refused_before_decoding(self):
        nested = b"[" * 2000 + b"]" * 2000
        exported = self.chat.read_bytes()
        self.chat.write_bytes(exported[:2] + b"\"padding\":" + nested + b"," + exported[2:])
        args = self.args("chatgpt", self.chat, *SCOPE)
        with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")

    def test_json_depth_check_does_not_iterate_every_byte(self):
        class Raw(bytes):
            steps = 0

            def __iter__(self):
                for byte in bytes.__iter__(self):
                    Raw.steps += 1
                    yield byte

        payload = Raw(b'[{"text":"\\"' + b"[" * 200 + b'\\\\"}]')
        self.assertEqual(converter.decode(payload), [{"text": '"' + "[" * 200 + "\\"}])
        self.assertEqual(Raw.steps, 0)

    def test_json_depth_check_skips_string_tokens(self):
        class Counted:
            def __init__(self, pattern):
                self.pattern = pattern
                self.matches = 0
                self.seen = None

            def finditer(self, raw):
                self.seen = raw
                for match in self.pattern.finditer(raw):
                    self.matches += 1
                    yield match

            def match(self, raw, pos=0):
                self.seen = raw
                match = self.pattern.match(raw, pos)
                if match is not None:
                    self.matches += 1
                return match

        data = {f"k{i}": "[" * 200 if i == 0 else f"v{i}" for i in range(200)}
        counted = Counted(converter.JSON_TOKEN)
        with mock.patch.object(converter, "JSON_TOKEN", counted):
            self.assertEqual(converter.decode(converter.encode(data)), data)
        self.assertEqual(counted.matches, 2)
        counted = Counted(converter.JSON_TOKEN)
        payload = b"[" * (converter.JSON_DEPTH + 1)
        payload += b",".join([b'""'] * 200) + b"]" * (converter.JSON_DEPTH + 1)
        with mock.patch.object(converter, "JSON_TOKEN", counted):
            with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
                converter.decode(payload)
        self.assertIs(counted.seen, payload)
        self.assertEqual(counted.matches, converter.JSON_DEPTH + 1)

    def test_json_depth_check_skips_long_whitespace_runs(self):
        payload = b" " * (1024 * 1024)
        payload += b"[" * (converter.JSON_DEPTH + 1) + b"]" * (converter.JSON_DEPTH + 1)
        self.assertLessEqual(len(payload), converter.JSON_LIMIT)
        tracemalloc.start()
        try:
            base = tracemalloc.get_traced_memory()[0]
            tracemalloc.reset_peak()
            with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
                converter.decode(payload)
            peak = tracemalloc.get_traced_memory()[1] - base
        finally:
            tracemalloc.stop()
        self.assertLess(peak, len(payload) // 2)

    def test_valid_json_with_trailing_whitespace_decodes(self):
        self.chat.write_bytes(self.chat.read_bytes() + b" " * 40)
        result = self.run_adapter(self.args("chatgpt", self.chat, *SCOPE))
        self.assertEqual(result["status"], "preview")

    def test_invalid_utf8_and_json_report_unsupported_format(self):
        chat_args = self.args("chatgpt", self.chat, *SCOPE)
        for raw in (b"{", b"\xffPRIVATE_DATA"):
            self.chat.write_bytes(raw)
            with self.subTest(raw=raw):
                with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
                    self.convert(*chat_args)
                self.assertEqual(self.run_adapter(chat_args, ok=False)["reason"], "unsupported_format")
        self.note.write_bytes(b"\xffPRIVATE_DATA")
        note_args = self.args("markdown", self.note)
        with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
            self.convert(*note_args)
        self.assertEqual(self.run_adapter(note_args, ok=False)["reason"], "unsupported_format")

    def test_oversized_json_integer_reports_unsupported_format(self):
        self.chat.write_bytes(b"[" + b"9" * 5000 + b"]")
        args = self.args("chatgpt", self.chat, *SCOPE)
        with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")

    def test_malformed_chatgpt_conversation_reports_refused_reason(self):
        args = self.args("chatgpt", self.chat, *SCOPE)
        for mutate, reason in (
            (lambda row: row.pop("mapping"), "unsupported_format"),
            (lambda row: row.pop("current_node"), "unsupported_format"),
            (lambda row: row["mapping"][MESSAGE].pop("parent"), "unsupported_format"),
            (lambda row: row["mapping"][MESSAGE]["message"].pop("author"), "visible_text_only"),
            (lambda row: row["mapping"][MESSAGE]["message"].update(content=None), "visible_text_only"),
            (lambda row: row["mapping"][MESSAGE]["message"].update(attachments=[{}]), "visible_text_only"),
            (lambda row: row["mapping"][MESSAGE]["message"].update(tool_calls=[{}]), "visible_text_only"),
        ):
            row = conversation()
            mutate(row)
            self.chat.write_bytes(converter.encode([row]))
            with self.subTest(reason=reason):
                with self.assertRaisesRegex(converter.Refused, reason):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)

    @unittest.skipUnless(ENGINE, "set SPOOL_BIN for native team import verification")
    def test_real_spool_import_requires_second_review_and_keeps_local_only(self):
        exe = Path(ENGINE).resolve(strict=True)
        pool = self.root / "pool.json"
        pool.write_bytes(converter.encode({
            "version": 1, "default": "solo",
            "groups": {"offline": {"billing": "local", "slots": 1, "limit": 1}},
            "resources": {"worker": {"group": "offline", "command": ["never-run"], "units": 1,
                                     "context_bytes": 8192}},
            "actions": {"solo": {"writer": "worker"}},
        }))

        def team(*args):
            result = subprocess.run([exe, "--pool", pool, "team", *args], cwd=self.root, env=self.env,
                                    timeout=6, check=True, capture_output=True)
            return json.loads(result.stdout)

        team("init")
        note = self.write(self.args("chatgpt", self.chat, *SCOPE))
        self.assertEqual(team("status")["memories"], [])
        preview = team("import", self.output)
        self.assertFalse(preview["share_all"])
        self.assertEqual(preview["memories"][0]["id"], note["id"])
        self.assertNotIn(ANS, str(preview))
        self.assertEqual(team("status")["memories"], [])
        saved = team("import", self.output, "--expect", preview["preview_sha256"])
        self.assertFalse(saved["share_all"])
        self.assertNotIn(ANS, str(saved))
        self.assertEqual(team("read", "--kind", "memory", "--id", note["id"])["text"], ANS)
        self.assertFalse(team("import", self.output)["changes"])


if __name__ == "__main__":
    unittest.main()
