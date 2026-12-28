"""Synthetic, offline provider exports. No import from an actual account."""

import errno
import io
import json
import os
from pathlib import Path
import stat
import struct
import subprocess
import sys
import tempfile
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

    def test_chatgpt_visits_each_conversation_row_once(self):
        class Rows(list):
            visits = 0

            def __iter__(self):
                for row in super().__iter__():
                    self.visits += 1
                    yield row

        rows = Rows([conversation(), *({"id": f"other-{i}"} for i in range(200))])
        with mock.patch.object(converter, "decode", return_value=rows):
            result = self.convert(*self.args("chatgpt", self.chat, *SCOPE))
        self.assertEqual(result["memories"][0]["sha256"], converter.digest(ANS.encode()))
        self.assertEqual(rows.visits, len(rows))

    def test_chatgpt_keeps_only_the_chosen_conversation_messages(self):
        others = [dict(conversation(), id=f"other-{i}", conversation_id=f"other-{i}") for i in range(20)]
        self.chat.write_bytes(converter.encode([*others, conversation()]))
        real = converter.decode
        kept = []

        def counted(*args):
            rows = real(*args)
            kept.append(sum(len(row.get("mapping") or ()) for row in rows))
            return rows

        with mock.patch.object(converter, "decode", side_effect=counted):
            result = self.convert(*self.args("chatgpt", self.chat, *SCOPE))
        self.assertEqual(result["memories"][0]["sha256"], converter.digest(ANS.encode()))
        self.assertEqual(kept, [len(conversation()["mapping"])])

    def test_chatgpt_keeps_one_placeholder_for_all_other_conversations(self):
        args = self.args("chatgpt", self.chat, *SCOPE)
        real = converter.decode
        kept = []

        def counted(*args):
            rows = real(*args)
            # Count the fields of each distinct row once.
            kept.append(sum(len(row) for row in {id(row): row for row in rows}.values()))
            return rows

        for size in (20, 200):
            others = [dict(conversation(), id=f"other-{i}", conversation_id=f"other-{i}") for i in range(size)]
            self.chat.write_bytes(converter.encode([*others, conversation()]))
            kept.clear()
            with self.subTest(size=size), mock.patch.object(converter, "decode", side_effect=counted):
                result = self.convert(*args)
                self.assertEqual(result["memories"][0]["sha256"], converter.digest(ANS.encode()))
                self.assertEqual(kept, [len(conversation()) + 1])
        # A conversation that is not kept is still checked.
        raw = self.chat.read_bytes()
        self.chat.write_bytes(raw.replace(b'"id":"other-0"', b'"id":"other-0","id":"other-0"', 1))
        with self.assertRaisesRegex(converter.Refused, "^duplicate_fields$"):
            self.convert(*args)
        # Hidden metadata shaped like another conversation stays hidden.
        row = conversation()
        row["mapping"][MESSAGE]["message"]["metadata"] = dict(mapping={}, current_node="other", is_redacted=True)
        self.chat.write_bytes(converter.encode([row]))
        with self.assertRaisesRegex(converter.Refused, "^visible_text_only$"):
            self.convert(*args)

    def test_chatgpt_keeps_only_the_chosen_message(self):
        args = self.args("chatgpt", self.chat, *SCOPE)
        real = converter.decode
        kept = []

        def counted(*args):
            rows = real(*args)
            kept.append(sum("message" in entry for row in rows for entry in row["mapping"].values()))
            return rows

        for size in (20, 200):
            keys = [*(f"ancestor-{i}" for i in range(size - 1)), MESSAGE]
            nodes = {key: node(key, keys[i - 1] if i else None, "assistant", ANS)
                     for i, key in enumerate(keys)}
            self.chat.write_bytes(converter.encode([dict(conversation(), mapping=nodes)]))
            kept.clear()
            with self.subTest(size=size), mock.patch.object(converter, "decode", side_effect=counted):
                result = self.convert(*args)
                self.assertEqual(result["memories"][0]["sha256"], converter.digest(ANS.encode()))
                self.assertEqual(kept, [1])
        # A message that is not kept is still checked.
        raw = self.chat.read_bytes()
        self.chat.write_bytes(raw.replace(b'"id":"ancestor-0"', b'"id":"ancestor-0","id":"ancestor-0"', 1))
        with self.assertRaisesRegex(converter.Refused, "^duplicate_fields$"):
            self.convert(*args)

    def test_chatgpt_reads_each_active_node_once(self):
        class Nodes(dict):
            reads = 0

            def __contains__(self, key):
                self.reads += 1
                return super().__contains__(key)

            def __getitem__(self, key):
                self.reads += 1
                return super().__getitem__(key)

        args = converter.parse(self.args("chatgpt", self.chat, *SCOPE))
        for size in (20, 200):
            keys = [*(f"ancestor-{i}" for i in range(size - 1)), MESSAGE]
            nodes = Nodes((key, node(key, keys[i - 1] if i else None, "assistant", ANS))
                          for i, key in enumerate(keys))
            row = dict(conversation(), mapping=nodes)
            with self.subTest(size=size), mock.patch.object(converter, "decode", return_value=[row]):
                self.assertEqual(converter.chatgpt(b"[]", args), ("chatgpt-assistant", ANS))
                self.assertEqual(nodes.reads, size)

    def test_chatgpt_retains_only_two_ambiguous_matches(self):
        rows = [conversation()] * 8192
        args = self.args("chatgpt", self.chat, *SCOPE)
        with mock.patch.object(converter, "decode", return_value=rows), \
                mock.patch.object(converter, "only", wraps=converter.only) as selected:
            with self.assertRaisesRegex(converter.Refused, "^select_one_conversation$"):
                self.convert(*args)
        selected.assert_called_once()
        self.assertEqual(len(selected.call_args[0][0]), 2)
        rows[-1] = None
        with mock.patch.object(converter, "decode", return_value=rows):
            with self.assertRaisesRegex(converter.Refused, "^unsupported_format$"):
                self.convert(*args)

    def test_chatgpt_stops_id_lookups_after_two_matches(self):
        class Row(dict):
            reads = 0

            def get(self, key, default=None):
                if key in ("id", "conversation_id"):
                    Row.reads += 1
                return super().get(key, default)

        args = converter.parse(self.args("chatgpt", self.chat, *SCOPE))
        for size in (20, 200):
            rows = [Row(id=CONVERSATION) for _ in range(size)]
            Row.reads = 0
            with self.subTest(size=size), mock.patch.object(converter, "decode", return_value=rows):
                with self.assertRaisesRegex(converter.Refused, "^select_one_conversation$"):
                    converter.chatgpt(b"[]", args)
            self.assertEqual(Row.reads, 4)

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
            dict(metadata={"attachments": [{}]}), dict(attachments=[{}]), dict(tool_calls=[{}]),
            dict(channel="analysis"), dict(recipient="tool"),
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
        note = self.write(self.args("chatgpt", bundle, *SCOPE, "--member", "history/conversations-001.json"))
        self.assertEqual(note["text"], ANS)
        self.assertFalse((self.root / "history").exists())
        self.assertFalse((self.root / "index.html").exists())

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
        self.assertEqual(len(before), 1)
        self.assertLessEqual(before[0] * 10, 65535 + 22)
        self.assertLessEqual(sum(item.bytes for item in opened) * 10, bundle.stat().st_size)

    def test_concatenated_archive_read_skips_leading_bytes(self):
        class Counted:
            def __init__(self, stream):
                self.stream = stream
                self.bytes = 0

            def read(self, size=-1):
                data = self.stream.read(size)
                self.bytes += len(data)
                return data

            def __enter__(self):
                return self

            def __exit__(self, *exc):
                self.stream.close()

            def __getattr__(self, name):
                return getattr(self.stream, name)

        bundle = self.root / "concatenated-export.zip"
        bundle.write_bytes(b"x" * (2 * 1024 * 1024) + archive([("summary.md", ANS)]))
        opened = []
        real = converter.os.fdopen

        def counting(fd, mode, *args, **kwargs):
            stream = real(fd, mode, *args, **kwargs)
            if mode != "rb":
                return stream
            counted = Counted(stream)
            opened.append(counted)
            return counted

        with mock.patch.object(converter.os, "fdopen", side_effect=counting):
            note = self.convert(*self.args("claude-memory", bundle, "--member", "summary.md"))
        self.assertEqual(note["memories"][0]["bytes"], len(ANS.encode()))
        self.assertTrue(opened)
        self.assertLessEqual(sum(item.bytes for item in opened) * 10, bundle.stat().st_size)

    def test_small_archive_directory_is_left_for_zipfile_to_read(self):
        class Counted(io.BytesIO):
            total = 0

            def read(self, size=-1):
                data = super().read(size)
                self.total += len(data)
                return data

        for size in (20, 200):
            stream = Counted(archive([(f"{i}.md", "") for i in range(size)]))
            with self.subTest(size=size):
                self.assertEqual(converter.archive_entries(stream), size)
                # Only the end record and the place of a ZIP64 locator.
                self.assertEqual(stream.total, 22 + 4)
        with self.assertRaisesRegex(converter.Refused, "^archive_size$"):
            converter.archive_entries(io.BytesIO(archive([(f"{i}.md", "") for i in range(4097)])))

    def test_small_commented_archive_directory_is_not_read_twice(self):
        class Counted(io.BytesIO):
            total = 0

            def read(self, size=-1):
                data = super().read(size)
                self.total += len(data)
                return data

        for size in (1500, 2500):
            raw = archive([(f"{i}.md", "") for i in range(size)])
            stream = Counted(raw[:-2] + b"\x01\x00x")
            with self.subTest(size=size):
                self.assertEqual(converter.archive_entries(stream), size)
                self.assertEqual(stream.total, 22 + 65536 + 22)

    def test_oversized_claimed_archive_count_is_refused_without_reading_the_directory(self):
        class Counted(io.BytesIO):
            total = 0

            def read(self, size=-1):
                data = super().read(size)
                self.total += len(data)
                return data

        for size in (4097, 6000):
            raw = archive([(f"{i}.md", "") for i in range(size)])
            for data, total in ((raw, 22 + 4), (raw[:-2] + b"\x01\x00x", 22 + 65536 + 22)):
                stream = Counted(data)
                with self.subTest(size=size, total=total):
                    with self.assertRaisesRegex(converter.Refused, "^archive_size$"):
                        converter.archive_entries(stream)
                    self.assertEqual(stream.total, total)

    def test_zip64_archive_is_not_scanned_from_the_start(self):
        class Counted(io.BytesIO):
            total = 0

            def read(self, size=-1):
                data = super().read(size)
                self.total += len(data)
                return data

        for size in (1, 2):
            raw = archive([("summary.md", ANS), (zipfile.ZipInfo("padding.bin"), bytes(size * 1024 * 1024))])
            end = raw.rfind(b"PK\x05\x06")
            length, offset = struct.unpack("<2L", raw[end + 12:end + 20])
            head = (raw[:end] + struct.pack("<4sQ2H2L4Q", b"PK\x06\x06", 44, 45, 45, 0, 0, 2, 2, length, offset)
                    + struct.pack("<4sLQL", b"PK\x06\x07", 0, end, 1))
            for comment in (b"", b"x"):
                last = struct.pack("<4s4H2LH", b"PK\x05\x06", 0, 0, 65535, 65535,
                                   0xffffffff, 0xffffffff, len(comment))
                data = head + last + comment
                stream = Counted(data)
                with self.subTest(size=size, comment=comment):
                    converter.archive_entries(stream)
                    # Only the last record's place and the widest comment before it.
                    self.assertEqual(stream.total, 22 + 65536 + 22)
                    self.assertEqual(converter.archive_member(io.BytesIO(data), "summary.md", converter.TEXT_LIMIT),
                                     ANS.encode())

    def test_cut_off_archive_is_not_scanned_from_the_start(self):
        class Counted(io.BytesIO):
            total = 0

            def read(self, size=-1):
                data = super().read(size)
                self.total += len(data)
                return data

        for size in (1, 2):
            stream = Counted(b"PK\x03\x04" + bytes(size * 1024 * 1024))
            with self.subTest(size=size):
                self.assertIsNone(converter.archive_entries(stream))
                # Only the last record's place and the widest comment before it.
                self.assertEqual(stream.total, 22 + 65536 + 22)

    def test_oversized_claimed_archive_count_is_refused_before_opening(self):
        raw = archive([("summary.md", ANS)])
        end = raw.rfind(b"PK\x05\x06")
        raw = raw[:end + 8] + struct.pack("<HH", 4097, 4097) + raw[end + 12:]
        with mock.patch.object(converter.zipfile, "ZipFile") as opened:
            with self.assertRaisesRegex(converter.Refused, "^archive_size$"):
                converter.archive_member(io.BytesIO(raw), "summary.md", converter.TEXT_LIMIT)
        opened.assert_not_called()

    def test_earlier_end_record_cannot_hide_entries_from_the_directory_cap(self):
        raw = archive([(f"{i}.md", "") for i in range(4097)])
        end = raw.rfind(b"PK\x05\x06")
        size, offset = struct.unpack("<2L", raw[end + 12:end + 20])
        # The first record claims an empty directory. Its comment holds the record zipfile uses.
        first = struct.pack("<4s4H2LH", b"PK\x05\x06", 0, 0, 0, 0, 0, end, 23)
        last = struct.pack("<4s4H2LH", b"PK\x05\x06", 0, 0, 4097, 4097, size + 22, offset, 0)
        stream = io.BytesIO(raw[:end] + first + last + b"x")
        with mock.patch.object(converter.zipfile, "ZipFile") as opened:
            with self.assertRaisesRegex(converter.Refused, "^archive_size$"):
                converter.archive_member(stream, "0.md", converter.TEXT_LIMIT)
        opened.assert_not_called()

    def test_ambiguous_archive_member_stops_after_two_filename_reads(self):
        class Entry:
            reads = 0

            @property
            def filename(self):
                Entry.reads += 1
                return "summary.md"

        for size in (20, 200):
            Entry.reads = 0
            with self.subTest(size=size), \
                    mock.patch.object(converter, "archive_entries", return_value=None), \
                    mock.patch.object(converter.zipfile, "ZipFile") as opened:
                opened.return_value.__enter__.return_value.infolist.return_value = [Entry() for _ in range(size)]
                with self.assertRaisesRegex(converter.Refused, "^select_one_member$"):
                    converter.archive_member(io.BytesIO(), "summary.md", converter.TEXT_LIMIT)
            self.assertEqual(Entry.reads, 2)

    def test_zip_for_unsupported_source_reports_unsupported_archive(self):
        bundle = self.root / "export.zip"
        bundle.write_bytes(archive([("note.md", ANS)]))
        args = self.args("markdown", bundle)
        with self.assertRaisesRegex(converter.Refused, "unsupported_archive"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_archive")

    def test_zip_without_member_says_to_use_member(self):
        bundle = self.root / "export.zip"
        bundle.write_bytes(archive([("note.md", ANS)]))
        args = self.args("claude-memory", bundle)
        with self.assertRaisesRegex(converter.Refused,
                                    "^member_required_use_member_with_exact_zip_path$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"],
                         "member_required_use_member_with_exact_zip_path")

    def test_empty_member_flag_is_refused_for_regular_file(self):
        reason = "member_requires_zip_input_or_remove_member"
        for member in ("", "note.md"):
            args = self.args("markdown", self.note, "--member", member)
            with self.subTest(member=member):
                with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)

    def test_truncated_archive_reports_unsupported_format(self):
        bundle = self.root / "export.zip"
        bundle.write_bytes(archive([("summary.md", ANS)])[:20])
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")

    def test_unsupported_archive_version_reports_unsupported_format(self):
        bundle = self.root / "export.zip"
        raw = archive([("summary.md", ANS)])
        entry = raw.rfind(b"PK\x01\x02")
        # The directory requires an extraction version zipfile cannot read.
        bundle.write_bytes(raw[:entry + 6] + b"\x64" + raw[entry + 7:])
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        with self.assertRaisesRegex(converter.Refused, "^unsupported_format$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")
        self.assertFalse(self.output.exists())

    def test_archive_member_unexpected_eof_reports_unsupported_format(self):
        bundle = self.root / "export.zip"
        bundle.write_bytes(archive([("summary.md", ANS)]))
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        with mock.patch.object(converter.zipfile.ZipExtFile, "read", side_effect=EOFError):
            with self.assertRaisesRegex(converter.Refused, "^unsupported_format$"):
                self.convert(*args)
        self.assertFalse(self.output.exists())

    def test_archive_directory_count_mismatch_reports_unsupported_format(self):
        bundle = self.root / "export.zip"
        raw = archive([("summary.md", ANS)])
        end = raw.rfind(b"PK\x05\x06")
        damaged = raw[:end + 8] + b"\x02\x00\x02\x00" + raw[end + 12:]
        bundle.write_bytes(damaged)
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")

    def test_archive_with_missing_bytes_reports_unsupported_format(self):
        bundle = self.root / "export.zip"
        raw = archive([("summary.md", ANS)])
        # One byte of member data is gone, so the directory points before the file.
        data = 30 + len("summary.md")
        bundle.write_bytes(raw[:data] + raw[data + 1:])
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        with self.assertRaisesRegex(converter.Refused, "^unsupported_format$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")

    def test_corrupted_archive_member_reports_unsupported_format(self):
        bundle = self.root / "export.zip"
        raw = archive([("summary.md", ANS)])
        offset = 30 + int.from_bytes(raw[26:28], "little") + int.from_bytes(raw[28:30], "little")
        bundle.write_bytes(raw[:offset] + b"\xff" + raw[offset + 1:])
        args = self.args("claude-memory", bundle, "--member", "summary.md")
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

    def test_raw_html_block_cannot_hide_the_next_section(self):
        self.note.write_text("# Summary\n" + ANS + "\n<script>\n```\n</script>\n"
                             "# Other\nPRIVATE_OTHER\n", encoding="utf-8")
        args = self.args("markdown", self.note, "--heading", "Summary")
        with self.assertRaisesRegex(converter.Refused, "^unsupported_format$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")
        self.assertFalse(self.output.exists())

    def test_self_closing_html_block_cannot_hide_the_next_section(self):
        self.note.write_text("# Summary\n" + ANS + "\n<script/>\n```\n</script>\n"
                             "# Other\nPRIVATE_OTHER\n", encoding="utf-8")
        args = self.args("markdown", self.note, "--heading", "Summary")
        with self.assertRaisesRegex(converter.Refused, "^unsupported_format$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")
        self.assertFalse(self.output.exists())

    def test_raw_xml_block_cannot_hide_the_next_section(self):
        args = self.args("markdown", self.note, "--heading", "Summary")
        for start, end in (("<?php", "?>"), ("<![CDATA[", "]]>"), ("<!NOTE", ">")):
            self.note.write_text("# Summary\n" + ANS + "\n" + start + "\n```\n" + end
                                 + "\n# Other\nPRIVATE_OTHER\n", encoding="utf-8")
            with self.subTest(start=start):
                with self.assertRaisesRegex(converter.Refused, "^unsupported_format$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")
        self.assertFalse(self.output.exists())
        chosen = "# Summary\n```php\n<?php\n# code\n```\n" + ANS
        self.note.write_text(chosen + "\n# Other\nPRIVATE_OTHER\n", encoding="utf-8")
        self.assertEqual(self.write(args)["text"], chosen)

    def test_nonbreaking_space_does_not_close_a_code_fence(self):
        chosen = "# Summary\n" + ANS
        self.note.write_text("```\n```\u00a0\n# Summary\nPRIVATE_CODE\n```\n" + chosen
                             + "\n# Other\nPRIVATE_OTHER\n", encoding="utf-8")
        args = self.args("markdown", self.note, "--heading", "Summary")
        self.assertEqual(self.write(args)["text"], chosen)

    def test_inline_code_line_does_not_extend_selected_section(self):
        chosen = "# Summary\n```sh\n# Other\n```\n```spool status``` shows it.\n" + ANS
        self.note.write_text(chosen + "\n# Other\nPRIVATE_OTHER\n", encoding="utf-8")
        note = self.write(self.args("markdown", self.note, "--heading", "Summary"))
        self.assertEqual(note["text"], chosen)

    def test_code_fence_in_a_list_item_does_not_extend_selected_section(self):
        args = self.args("markdown", self.note, "--heading", "Summary")
        for item, pad in (("- ", "  "), ("10. ", "    ")):
            opened = "# Summary\n" + ANS + "\n" + item + "```sh\n" + pad + "# code"
            for chosen in (opened + "\n" + pad + "```", opened):
                self.note.write_text(chosen + "\n# Other\nPRIVATE_OTHER\n", encoding="utf-8")
                with self.subTest(chosen=chosen):
                    self.assertEqual(self.convert(*args)["memories"][0]["sha256"],
                                     converter.digest(chosen.encode()))

    def test_tab_indented_code_in_a_list_item_stays_inside_its_fence(self):
        chosen = "# Summary\n" + ANS + "\n- ```make\n  all:\n\t\n\techo ok\n  ```"
        self.note.write_text(chosen + "\n# Other\nPRIVATE_OTHER\n", encoding="utf-8")
        args = self.args("markdown", self.note, "--heading", "Summary")
        self.assertEqual(self.convert(*args)["memories"][0]["sha256"], converter.digest(chosen.encode()))

    def test_list_fence_expands_only_lines_with_tabs(self):
        class Text(str):
            expansions = 0

            def expandtabs(self, tabsize=8):
                Text.expansions += 1
                return str.expandtabs(self, tabsize)

        for size in (20, 200):
            chosen = ["# Summary", "- ```", *[Text("  code") for _ in range(size)], "  ```"]
            Text.expansions = 0
            with self.subTest(size=size):
                self.assertEqual(converter.section([*chosen, "# Other"], "Summary"), chosen)
                self.assertEqual(Text.expansions, 0)
        chosen = ["# Summary", "- ```", Text("\tcode"), "  ```"]
        Text.expansions = 0
        self.assertEqual(converter.section([*chosen, "# Other"], "Summary"), chosen)
        self.assertEqual(Text.expansions, 1)

    def test_underlined_heading_ends_the_selected_section(self):
        chosen = "## Summary\n" + ANS + "\n\n---\n- item\n---"
        args = self.args("markdown", self.note, "--heading", "Summary")
        for mark in ("===", "---"):
            self.note.write_text(chosen + "\nPRIVATE_OTHER\n" + mark + "\nPRIVATE_BODY\n", encoding="utf-8")
            with self.subTest(mark=mark):
                self.assertEqual(self.convert(*args)["memories"][0]["bytes"], len(chosen.encode()))
        self.assertEqual(self.write(args)["text"], chosen)

    def test_multiline_underlined_heading_ends_before_its_first_line(self):
        chosen = "## Summary\n" + ANS
        self.note.write_text(chosen + "\n\nNext section\ncontinues here\n---\nPRIVATE_BODY\n", encoding="utf-8")
        args = self.args("markdown", self.note, "--heading", "Summary")
        self.assertEqual(self.write(args)["text"], chosen)

    def test_indented_wrap_does_not_hide_an_underlined_heading(self):
        args = self.args("markdown", self.note, "--heading", "Summary")
        start = "## Summary\n" + ANS
        for chosen, rest in (
            (start, "\n\nNext section\n    continues here\n---\nPRIVATE_BODY\n"),
            (start, "\n\nNext section\n\tcontinues here\n===\nPRIVATE_BODY\n"),
            (start + "\n\n    code", "\nNext section\n---\nPRIVATE_BODY\n"),
            (start + "\n\n    code\n---\nStill in this section.", "\n## Other\nPRIVATE_OTHER\n"),
            (start + "\n\n- First point\n      wrapped text\n---\nStill in this section.",
             "\n## Other\nPRIVATE_OTHER\n"),
            (start + "\n\n- First point\n    - Nested\n      wrapped text\n---\nStill in this section.",
             "\n## Other\nPRIVATE_OTHER\n"),
        ):
            self.note.write_text(chosen + rest, encoding="utf-8")
            with self.subTest(chosen=chosen, rest=rest):
                self.assertEqual(self.convert(*args)["memories"][0]["sha256"],
                                 converter.digest(chosen.encode()))

    def test_thematic_break_stays_before_the_underlined_heading(self):
        args = self.args("markdown", self.note, "--heading", "Summary")
        for mark in ("***", "___", "- - -"):
            chosen = "## Summary\n" + ANS + "\n\n" + mark
            self.note.write_text(chosen + "\nNext section\n---\nPRIVATE_BODY\n", encoding="utf-8")
            with self.subTest(mark=mark):
                self.assertEqual(self.convert(*args)["memories"][0]["bytes"], len(chosen.encode()))

    def test_quote_without_a_space_before_a_break_stays_in_the_section(self):
        chosen = "## Summary\n" + ANS + "\n\n>Quoted line\n---\nStill in this section."
        self.note.write_text(chosen + "\n## Other\nPRIVATE_OTHER\n", encoding="utf-8")
        args = self.args("markdown", self.note, "--heading", "Summary")
        self.assertEqual(self.write(args)["text"], chosen)

    def test_wrapped_item_before_a_divider_stays_in_the_section(self):
        args = self.args("markdown", self.note, "--heading", "Summary")
        for item in ("- First point\n  wrapped text", "1. First point\n   wrapped\n   text",
                     "> Quoted line\nwrapped text"):
            chosen = "## Summary\n" + ANS + "\n\n" + item + "\n---\nStill in this section."
            for other in ("\n## Other\nPRIVATE_OTHER\n", "\n- item\n\nPRIVATE_OTHER\n---\nPRIVATE_BODY\n"):
                self.note.write_text(chosen + other, encoding="utf-8")
                expected = chosen + ("\n- item" if "- item" in other else "")
                with self.subTest(item=item, other=other):
                    self.assertEqual(self.convert(*args)["memories"][0]["sha256"],
                                     converter.digest(expected.encode()))

    def test_equals_line_that_underlines_no_heading_is_text(self):
        args = self.args("markdown", self.note, "--heading", "Summary")
        start = "## Summary\n" + ANS
        more = "\n===\nMore text\n---\nStill in this section."
        for chosen, rest in (
            (start + "\n\n- First point\n  wrapped text" + more, "\n## Other\nPRIVATE_OTHER\n"),
            (start + "\n\n> Quoted line\nwrapped text" + more, "\n## Other\nPRIVATE_OTHER\n"),
            (start, "\n\n===\nNext section\n---\nPRIVATE_BODY\n"),
        ):
            self.note.write_text(chosen + rest, encoding="utf-8")
            with self.subTest(chosen=chosen, rest=rest):
                self.assertEqual(self.convert(*args)["memories"][0]["sha256"],
                                 converter.digest(chosen.encode()))

    def test_heading_closing_marks_are_not_part_of_the_title(self):
        chosen = "## Summary ##\n" + ANS
        self.note.write_text(chosen + "\n## Other ##\nPRIVATE_OTHER\n", encoding="utf-8")
        args = self.args("markdown", self.note, "--heading", "Summary")
        self.assertEqual(self.write(args)["text"], chosen)
        self.note.write_text("# Summary\nfirst\n# Summary #\nsecond\n", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "select_one_heading"):
            self.convert(*args)
        self.note.write_text("# #\n" + ANS + "\n", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "select_one_heading"):
            self.convert(*self.args("markdown", self.note, "--heading", "#"))
        self.note.write_text("# Notes on C#\n" + ANS + "\n", encoding="utf-8")
        result = self.convert(*self.args("markdown", self.note, "--heading", "Notes on C#"))
        self.assertEqual(result["status"], "preview")

    def test_heading_does_not_discard_nonbreaking_spaces(self):
        args = self.args("markdown", self.note, "--heading", "Summary")
        self.note.write_text("# Summary\u00a0\n" + ANS, encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "^select_one_heading$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_heading")
        chosen = "# Summary \t## \t\n" + ANS
        self.note.write_text(chosen, encoding="utf-8")
        self.assertEqual(self.write(args)["text"], chosen)

    def test_empty_heading_ends_the_selected_section(self):
        chosen = "# Summary\n" + ANS
        self.note.write_text(chosen + "\n#\nPRIVATE_OTHER\n", encoding="utf-8")
        args = self.args("markdown", self.note, "--heading", "Summary")
        self.assertEqual(self.write(args)["text"], chosen)

    def test_duplicate_heading_stops_scanning_at_the_second_match(self):
        class Lines(list):
            visits = 0

            def __iter__(self):
                for line in super().__iter__():
                    self.visits += 1
                    yield line

        for size in (20, 200):
            lines = Lines(["# Summary", ANS, "# Summary", *(["Plain body line."] * size)])
            with self.subTest(size=size):
                with self.assertRaisesRegex(converter.Refused, "^select_one_heading$"):
                    converter.section(lines, "Summary")
                self.assertEqual(lines.visits, 3)
        self.assertEqual(converter.section(["# Summary", ANS, "# Other"], "Summary"),
                         ["# Summary", ANS])

    def test_heading_scan_skips_regexes_on_plain_lines(self):
        lines = ["# Summary", ANS, *("Plain body line." for _ in range(200)), "# Other", "PRIVATE_OTHER"]
        with mock.patch.object(converter.re, "match", wraps=converter.re.match) as match, \
                mock.patch.object(converter.re, "fullmatch", wraps=converter.re.fullmatch) as fullmatch:
            chosen = converter.section(lines, "Summary")
        self.assertEqual(chosen, lines[:-2])
        self.assertEqual(match.call_count, 0)
        self.assertEqual(fullmatch.call_count, 2)

    def test_heading_scan_skips_html_block_regex_on_plain_lines(self):
        lines = ["# Summary", ANS, *("Plain body line." for _ in range(200)), "# Other", "PRIVATE_OTHER"]
        with mock.patch.object(converter.re, "search", wraps=converter.re.search) as search:
            chosen = converter.section(lines, "Summary")
        self.assertEqual(chosen, lines[:-2])
        self.assertEqual(search.call_count, 0)

    def test_heading_scan_skips_closing_mark_regex_without_trailing_hash(self):
        lines = ["# Summary", ANS, *(f"# Section {i}" for i in range(50))]
        with mock.patch.object(converter.re, "sub", wraps=converter.re.sub) as sub:
            chosen = converter.section(lines, "Summary")
        self.assertEqual(chosen, lines[:2])
        self.assertEqual(sub.call_count, 0)
        with mock.patch.object(converter.re, "sub", wraps=converter.re.sub) as sub:
            chosen = converter.section(["# Summary ##", ANS, "# Other"], "Summary")
        self.assertEqual(chosen, ["# Summary ##", ANS])
        self.assertEqual(sub.call_count, 1)

    def test_heading_scan_skips_underline_regex_on_bullet_lists(self):
        lines = ["# Summary", ANS, *(f"- item {i}" for i in range(200)), "# Other", "PRIVATE_OTHER"]
        with mock.patch.object(converter.re, "fullmatch", wraps=converter.re.fullmatch) as fullmatch:
            chosen = converter.section(lines, "Summary")
        self.assertEqual(chosen, lines[:-2])
        self.assertEqual(fullmatch.call_count, 2)

    def test_heading_scan_builds_one_wrap_pattern_for_all_dividers(self):
        for size in (20, 200):
            chosen = ["## Summary", ANS, *(["- item", "  wrapped text", "---"] * size)]
            with self.subTest(size=size), \
                    mock.patch.object(converter.re, "match", wraps=converter.re.match) as match:
                self.assertEqual(converter.section([*chosen, "## Other"], "Summary"), chosen)
            # Mock calls retain the patterns, so object identities count allocations.
            patterns = [call.args[0] for call in match.call_args_list
                        if call.args[0].startswith(r"[ \t]*")]
            self.assertGreaterEqual(len(patterns), size)
            self.assertEqual(len({id(pattern) for pattern in patterns}), 1)

    def test_heading_scan_walks_back_over_wrapped_text_once(self):
        for size in (20, 200):
            chosen = ["# Summary", "- item", *(["  wrapped text", "==="] * size)]
            with self.subTest(size=size), \
                    mock.patch.object(converter.re, "match", wraps=converter.re.match) as match:
                self.assertEqual(converter.section([*chosen, "# Other"], "Summary"), chosen)
                self.assertLessEqual(match.call_count, 5 * size)

    def test_heading_scan_skips_underlines_outside_the_selected_section(self):
        before = [line for i in range(50) for line in (f"Before {i}", "---")]
        after = [line for i in range(50) for line in (f"After {i}", "===")]
        lines = [*before, "## Summary", ANS, "", "Next", "---", *after]
        with mock.patch.object(converter.re, "match", wraps=converter.re.match) as match:
            chosen = converter.section(lines, "Summary")
        self.assertEqual(chosen, ["## Summary", ANS, ""])
        self.assertEqual(match.call_count, 2)
        shallow = ["# Summary", ANS, *before, "# Other", "PRIVATE_OTHER"]
        with mock.patch.object(converter.re, "match", wraps=converter.re.match) as match:
            self.assertEqual(converter.section(shallow, "Summary"), shallow[:-2])
        self.assertEqual(match.call_count, 0)

    def test_zip64_record_cannot_hide_entries_from_the_directory_cap(self):
        bundle = self.root / "export.zip"
        raw = archive([(f"{i}.md", "") for i in range(4097)])
        end = raw.rfind(b"PK\x05\x06")
        size, offset = struct.unpack("<2L", raw[end + 12:end + 20])
        head = (raw[:end] + struct.pack("<4sQ2H2L4Q", b"PK\x06\x06", 44, 45, 45, 0, 0, 4097, 4097, size, offset)
                + struct.pack("<4sLQL", b"PK\x06\x07", 0, end, 1))
        args = self.args("claude-memory", bundle, "--member", "0.md")
        for comment in (b"", b"x"):
            # The ordinary end record claims an empty directory.
            last = struct.pack("<4s4H2LH", b"PK\x05\x06", 0, 0, 0, 0, 0, len(head), len(comment))
            bundle.write_bytes(head + last + comment)
            with self.subTest(comment=comment), self.assertRaisesRegex(converter.Refused, "^archive_size$"):
                self.convert(*args)

    def test_rejects_ambiguous_members_and_special_archive_files(self):
        bundle = self.root / "export.zip"
        link = zipfile.ZipInfo("link.md")
        link.external_attr = (stat.S_IFLNK | 0o777) << 16
        bundle.write_bytes(archive([("dup.md", ANS), ("dup.md", ANS), ("../bad.md", ANS),
                                    ("long.md", "x" * (converter.TEXT_LIMIT + 1)), (link, "other")]))
        for member in ("dup.md", "../bad.md", "long.md", "missing.md", "/bad.md", "link.md", "x\\y.md"):
            with self.subTest(member=member), self.assertRaises(converter.Refused):
                self.convert(*self.args("claude-memory", bundle, "--member", member))
        with self.assertRaises(converter.Refused):
            self.convert(*self.args("claude-memory", bundle))
        self.assertFalse((self.root / "bad.md").exists())

    def test_unsupported_archive_member_says_which_member_to_select(self):
        link = zipfile.ZipInfo("link.md")
        link.external_attr = (stat.S_IFLNK | 0o777) << 16
        bundle = self.root / "export.zip"
        bundle.write_bytes(archive([(link, ANS)]))
        args = self.args("claude-memory", bundle, "--member", "link.md")
        reason = "unsupported_member_select_regular_unencrypted_stored_or_deflated_file"
        with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)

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

    def test_oversized_archive_member_asks_for_a_smaller_file(self):
        bundle = self.root / "export.zip"
        bundle.write_bytes(archive([("long.md", "x" * (converter.TEXT_LIMIT + 1))]))
        args = self.args("claude-memory", bundle, "--member", "long.md")
        with self.assertRaisesRegex(converter.Refused, "^source_size_select_smaller_file$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "source_size_select_smaller_file")
        self.assertFalse(self.output.exists())

    def test_oversized_source_asks_for_a_smaller_file(self):
        self.note.write_bytes(b"x" * (converter.TEXT_LIMIT + 1))
        args = self.args("markdown", self.note)
        with self.assertRaisesRegex(converter.Refused, "^source_size_select_smaller_file$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "source_size_select_smaller_file")
        self.assertFalse(self.output.exists())

    def test_directory_source_says_to_select_a_regular_file(self):
        folder = self.root / "directory.md"
        folder.mkdir()
        args = self.args("markdown", folder)
        reason = "not_regular_select_regular_file_without_hard_links"
        with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)
        self.assertFalse(self.output.exists())
        self.assertEqual(self.write(self.args("markdown", self.note, "--lines", "2-2"))["text"], ANS)

    def test_empty_source_asks_for_a_nonempty_note(self):
        self.note.write_bytes(b"")
        args = self.args("markdown", self.note)
        with self.assertRaisesRegex(converter.Refused, "^select_nonempty_note$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_nonempty_note")
        self.assertFalse(self.output.exists())

    def test_empty_archive_member_asks_for_a_nonempty_note(self):
        bundle = self.root / "export.zip"
        bundle.write_bytes(archive([("summary.md", "")]))
        args = self.args("claude-memory", bundle, "--member", "summary.md")
        with self.assertRaisesRegex(converter.Refused, "^select_nonempty_note$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_nonempty_note")
        self.assertFalse(self.output.exists())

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
            converter.safe_text("\u00a0" + "é" * (converter.NOTE_LIMIT // 2 - 1))
        self.assertEqual(scan.call_count, 2)

    def test_printable_ascii_skips_unicode_category_lookups(self):
        category = converter.unicodedata.category
        note = "Keep\t" + ANS
        with mock.patch.object(converter.unicodedata, "category", wraps=category) as scan:
            converter.safe_text(note)
        self.assertEqual(scan.call_count, 0)
        with mock.patch.object(converter.unicodedata, "category", wraps=category) as scan:
            converter.safe_text(note + "\u00a0")
        self.assertEqual(scan.call_count, 1)

    def test_printable_notes_skip_translated_copies(self):
        class Text(str):
            copied = 0

            def translate(self, table):
                result = str.translate(self, table)
                Text.copied += len(result)
                return result

        for size in (200, 2000, 4096):
            Text.copied = 0
            with self.subTest(size=size):
                converter.safe_text(Text("x" * size))
                self.assertEqual(Text.copied, 0)
        Text.copied = 0
        converter.safe_text(Text("Keep\tgoing"))
        self.assertEqual(Text.copied, 0)
        for control in ("\x00", "\u202e", "\ud800"):
            with self.subTest(control=repr(control)):
                with self.assertRaisesRegex(converter.Refused, "^control_characters$"):
                    converter.safe_text(Text("Keep" + control + "going"))

    def test_printable_ascii_whitespace_skips_translated_copies(self):
        class Text(str):
            copied = 0

            def translate(self, table):
                result = str.translate(self, table)
                Text.copied += len(result)
                return result

        for size in (200, 2000, 4096):
            Text.copied = 0
            with self.subTest(size=size):
                converter.safe_text(Text("Keep\t\n\r" + "x" * (size - 7)))
                self.assertEqual(Text.copied, 0)

    def test_printable_ascii_skips_per_character_validation(self):
        class Text(str):
            steps = 0

            def __iter__(self):
                for c in str.__iter__(self):
                    Text.steps += 1
                    yield c

        converter.safe_text(Text("Keep\t" + ANS))
        self.assertEqual(Text.steps, 0)

    def test_printable_unicode_skips_per_character_validation(self):
        class Text(str):
            steps = 0

            def __iter__(self):
                for c in str.__iter__(self):
                    Text.steps += 1
                    yield c

        category = converter.unicodedata.category
        with mock.patch.object(converter.unicodedata, "category", wraps=category) as scan:
            converter.safe_text(Text("é" * 64))
        self.assertEqual(scan.call_count, 0)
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

    def test_repeated_characters_lookup_their_category_once(self):
        category = converter.unicodedata.category
        with mock.patch.object(converter.unicodedata, "category", wraps=category) as scan:
            converter.safe_text("\u00a0" * 64 + "\n" + ANS)
        self.assertEqual(scan.call_count, 1)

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

        with mock.patch.object(converter, "selected_text", return_value=("markdown", text, None)), \
                mock.patch.object(converter, "safe_text", side_effect=checked):
            result = self.convert(*self.args("markdown", self.note))
        self.assertEqual(result["memories"][0]["bytes"], len(ANS.encode()))
        self.assertEqual(Text.encodings, 1)

    def test_review_checksum_preserves_encoder_separators(self):
        def encode(value):
            return json.dumps(value, ensure_ascii=False, sort_keys=True, allow_nan=False).encode()

        args = self.args("markdown", self.note, "--lines", "2-2")
        parsed = converter.parse(args)
        selection = {k: getattr(parsed, k) for k in ("source", "member", "conversation", "project",
                                                    "message", "heading", "lines")}
        packet = dict(version=1, agents=[], memories=[
            dict(id="ctx-markdown-weekly-plan", author="operator", source="markdown", text=ANS)])
        key = converter.digest(encode(["spool-context-v1", converter.digest(self.note.read_bytes()),
                                       selection, packet]))
        with mock.patch.object(converter, "encode", side_effect=encode):
            self.assertEqual(self.convert(*args)["preview_sha256"], key)
            result = self.convert(*args, "--expect", key, "--out", str(self.output))
        self.assertEqual(result["status"], "written")
        self.assertEqual(self.output.read_bytes(), encode(packet) + b"\n")

    def test_written_packet_is_serialized_once(self):
        encodings = 0
        real = converter.json.dumps

        def counted(value, **kwargs):
            nonlocal encodings
            encoded = real(value, **kwargs)
            if ANS in encoded:
                encodings += 1
            return encoded

        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        save = [*args, "--expect", key, "--out", str(self.output)]
        with mock.patch.object(converter.json, "dumps", side_effect=counted):
            self.assertEqual(self.convert(*save)["status"], "written")
        self.assertEqual(encodings, 1)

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

    def test_convert_encodes_a_unicode_note_once(self):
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
        with mock.patch.object(converter, "read_source", return_value=Raw("é".encode())):
            result = converter.convert(args)
        self.assertEqual(result["memories"][0]["bytes"], len("é".encode()))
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

    def test_convert_parses_line_bounds_once(self):
        with mock.patch.object(converter, "line_bounds", wraps=converter.line_bounds) as bounds:
            for _ in range(3):
                result = self.convert(*self.args("markdown", self.note, "--lines", "2-2"))
                self.assertEqual(result["memories"][0]["bytes"], len(ANS.encode()))
        self.assertEqual(bounds.call_count, 3)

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

    def test_line_range_past_the_final_newline_is_refused(self):
        self.note.write_text("one\ntwo\n", encoding="utf-8")
        for spec in ("2-3", "3-3"):
            args = self.args("markdown", self.note, "--lines", spec)
            with self.subTest(spec=spec):
                reason = "invalid_lines_end_beyond_file_end_select_existing_lines"
                with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)
        self.assertEqual(self.write(self.args("markdown", self.note, "--lines", "2-2"))["text"], "two")

    def test_invalid_line_range_reason_says_how_to_select_lines(self):
        cases = (
            ("0-2", "invalid_lines_use_start_hyphen_end_with_line_numbers_from_1"),
            ("4-1", "invalid_lines_start_after_end_choose_start_before_end"),
            ("5-5", "invalid_lines_end_beyond_file_end_select_existing_lines"),
        )
        for spec, reason in cases:
            args = self.args("markdown", self.note, "--lines", spec)
            with self.subTest(spec=spec):
                with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)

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
        for topic in ("sk-proj-private_abcdefghj01234", "ghp_0123456789abcdef"):
            args = self.args("markdown", self.note, "--topic", topic)
            with self.subTest(topic=topic):
                with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")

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

    def test_letter_only_tokens_skip_entropy_scan_work(self):
        matches = 0
        real = converter.re.finditer

        def counted(pattern, text, *args, **kwargs):
            nonlocal matches
            for match in real(pattern, text, *args, **kwargs):
                matches += 1
                yield match

        note = "\n".join("g" * 36 for _ in range(20))
        with mock.patch.object(converter.re, "finditer", side_effect=counted):
            self.assertIsNone(converter.safe_text(note))
        self.assertEqual(matches, 0)
        with mock.patch.object(converter.re, "search", wraps=converter.re.search) as search:
            self.assertIsNone(converter.safe_text(note))
        self.assertEqual(search.call_count, 0)

    def test_high_entropy_scan_stops_after_sixteen_distinct_characters(self):
        class Text(str):
            steps = 0

            def __iter__(self):
                for c in str.__iter__(self):
                    Text.steps += 1
                    yield c

        token = Text("abcdefghijklmnop" + "qrstuvwxyz0123456789" * 20)

        class Match:
            def __getitem__(self, key):
                return token

        with mock.patch.object(converter.re, "finditer", return_value=iter([Match()])):
            with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                converter.safe_text("plain note")
        self.assertEqual(Text.steps, 16)
        self.assertGreaterEqual(len(token), Text.steps * 10)

    def test_repeated_token_characters_are_checked_once(self):
        for size in (20, 200):
            with self.subTest(size=size), \
                    mock.patch.object(converter, "require", wraps=converter.require) as check:
                self.assertIsNone(converter.safe_text("g1" * size))
            checks = [call for call in check.call_args_list
                      if call.args[1:] == ("sensitive_content",)]
            # One secret scan and one check for each distinct token character.
            self.assertEqual(len(checks), 3)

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

    def test_manual_transcripts_require_a_single_selected_answer(self):
        self.note.write_text("**User**: PRIVATE_QUESTION\n**Assistant**: " + ANS)
        with self.assertRaisesRegex(converter.Refused, "select_one_note"):
            self.convert(*self.args("instinct", self.note))
        chosen = self.convert(*self.args("instinct", self.note, "--lines", "2-2"))
        self.assertEqual(chosen["memories"][0]["source"], "instinct")
        self.assertNotIn("PRIVATE", str(chosen))

    def test_bold_chat_headings_require_a_single_selected_answer(self):
        self.note.write_text("### **User**: PRIVATE_QUESTION\n### **Assistant**: " + ANS,
                             encoding="utf-8")
        args = self.args("markdown", self.note)
        with self.assertRaisesRegex(converter.Refused, "select_one_note"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")
        chosen = self.write(self.args("markdown", self.note, "--lines", "2-2"))
        self.assertEqual(chosen["text"], "### **Assistant**: " + ANS)

    def test_bulleted_transcript_requires_a_single_selected_answer(self):
        args = self.args("markdown", self.note)
        self.note.write_text("- **User**: PRIVATE_QUESTION\n- **Assistant**: " + ANS,
                             encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "^select_one_note$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")
        chosen = self.write([*args, "--lines", "2-2"])
        self.assertEqual(chosen["text"], "- **Assistant**: " + ANS)

    def test_closed_markdown_chat_headings_require_one_selected_answer(self):
        self.note.write_text("### User ###\nPRIVATE_QUESTION\n### Assistant ###\n" + ANS,
                             encoding="utf-8")
        args = self.args("markdown", self.note)
        with self.assertRaisesRegex(converter.Refused, "^select_one_note$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")
        chosen = self.write([*args, "--heading", "Assistant"])
        self.assertEqual(chosen["text"], "### Assistant ###\n" + ANS)

    def test_triply_emphasized_transcript_requires_a_single_selected_answer(self):
        args = self.args("markdown", self.note)
        for mark in ("***", "___"):
            self.note.write_text(mark + "User" + mark + ": PRIVATE_QUESTION\n"
                                 + mark + "Assistant" + mark + ": " + ANS, encoding="utf-8")
            with self.subTest(mark=mark):
                with self.assertRaisesRegex(converter.Refused, "^select_one_note$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")
                chosen = self.convert(*args, "--lines", "2-2")
                text = mark + "Assistant" + mark + ": " + ANS
                self.assertEqual(chosen["memories"][0]["sha256"], converter.digest(text.encode()))

    def test_quoted_transcript_requires_a_single_selected_answer(self):
        args = self.args("markdown", self.note)
        self.note.write_text("> User: PRIVATE_QUESTION\n> Assistant: " + ANS, encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "^select_one_note$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")
        chosen = self.write([*args, "--lines", "2-2"])
        self.assertEqual(chosen["text"], "> Assistant: " + ANS)

    def test_underscored_transcript_requires_a_single_selected_answer(self):
        self.note.write_text("__User__\nPRIVATE_QUESTION\n__Assistant__\n" + ANS)
        args = self.args("markdown", self.note)
        with self.assertRaisesRegex(converter.Refused, "select_one_note"):
            self.convert(*args)
        chosen = self.convert(*self.args("markdown", self.note, "--lines", "4-4"))
        self.assertEqual(chosen["memories"][0]["bytes"], len(ANS.encode()))

    def test_copied_chat_page_requires_a_single_selected_answer(self):
        for mark in ("", "##### "):
            self.note.write_text(mark + "You said:\nPRIVATE_QUESTION\n" + mark + "ChatGPT said:\n" + ANS)
            with self.subTest(mark=mark), self.assertRaisesRegex(converter.Refused, "select_one_note"):
                self.convert(*self.args("markdown", self.note))
            chosen = self.convert(*self.args("markdown", self.note, "--lines", "4-4"))
            self.assertEqual(chosen["memories"][0]["bytes"], len(ANS.encode()))
        self.note.write_text("You said: ship weekly.\nyou\nyou: " + ANS)
        self.assertEqual(self.convert(*self.args("markdown", self.note))["status"], "preview")

    def test_bold_said_transcript_requires_a_single_selected_answer(self):
        args = self.args("markdown", self.note)
        self.note.write_text("**User** said: PRIVATE_QUESTION\n**Assistant** said: " + ANS,
                             encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "^select_one_note$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")
        chosen = self.write([*args, "--lines", "2-2"])
        self.assertEqual(chosen["text"], "**Assistant** said: " + ANS)

    def test_bold_you_said_transcript_requires_a_single_selected_answer(self):
        args = self.args("markdown", self.note)
        self.note.write_text("**You** said: PRIVATE_QUESTION\n**ChatGPT** said: " + ANS,
                             encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "^select_one_note$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "select_one_note")
        chosen = self.write([*args, "--lines", "2-2"])
        self.assertEqual(chosen["text"], "**ChatGPT** said: " + ANS)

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

    def test_wrong_extension_reason_names_the_file_type_to_select(self):
        for source, name, kinds in (("markdown", "note.txt", "md"), ("text", "note.md", "txt"),
                                    ("grok-bot", "note.pdf", "md_or_txt")):
            args = self.args(source, self.root / name)
            with self.subTest(source=source):
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "text_file_select_" + kinds + "_file")

    def test_wrong_project_file_reason_names_the_files_to_select(self):
        args = self.args("project", self.note)
        reason = "project_file_select_AGENTS_or_CLAUDE_or_GEMINI_or_GROK_or_SPOOL_or_CONTRIBUTING_md"
        with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)

    def test_wrong_chatgpt_file_reason_names_the_file_to_select(self):
        reason = "conversation_file_select_conversations_json_or_numbered_conversations_json"
        for name, extra in (("user.json", []), ("chat.html", []), ("export.zip", ["--member", "user.json"])):
            args = self.args("chatgpt", self.root / name, *SCOPE, *extra)
            with self.subTest(name=name):
                with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)

    def test_invalid_topic_or_author_reason_says_what_to_use(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        end = "_letters_digits_hyphens_or_underscores_starting_with_letter_or_digit"
        for flag, values, reason in (
            ("--topic", ("Weekly Plan", "_plan", "x" * 33), "invalid_topic_use_1_to_32_lowercase" + end),
            ("--author", ("alice@example", "_alice", "x" * 65), "invalid_author_use_1_to_64" + end),
        ):
            for value in values:
                with self.subTest(flag=flag, value=value):
                    self.assertEqual(self.run_adapter([*args, flag, value], ok=False)["reason"], reason)
        self.assertFalse(self.output.exists())
        self.assertEqual(self.write([*args, "--topic", "weekly_plan", "--author", "alice"])["text"], ANS)

    def test_invalid_arguments_say_to_check_help(self):
        self.assertEqual(self.run_adapter([], ok=False)["reason"], "arguments_check_help")

    def test_no_implicit_secret_transfer_or_echo(self):
        for secret in ("api_key = PRIVATE", "Authorization: Bearer PRIVATE_VALUE", "SESSION_ID=PRIVATE",
                       "password: PRIVATE", "sk-proj-PRIVATE_abcdefghj01234", "-----BEGIN PRIVATE KEY-----",
                       "https://user:PRIVATE@example.invalid", "GITHUB_TOKEN='PRIVATE'"):
            self.note.write_text(secret)
            with self.subTest(length=len(secret)), self.assertRaisesRegex(converter.Refused, "sensitive_content"):
                self.convert(*self.args("markdown", self.note))
        status = self.run_adapter(self.args("markdown", self.note), ok=False)
        self.assertEqual(status["reason"], "sensitive_content")
        self.run_adapter(["--PRIVATE_INVALID"], ok=False)
        self.assertFalse(self.output.exists())

    def test_markdown_emphasis_cannot_hide_a_secret_token(self):
        args = self.args("markdown", self.note)
        for mark in ("_", "__"):
            self.note.write_text("GitHub uses " + mark + "ghp_" + "g" * 36 + mark, encoding="utf-8")
            with self.subTest(mark=mark):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())

    def test_unicode_line_separators_cannot_hide_a_transcript(self):
        args = self.args("markdown", self.note)
        for separator in ("\u2028", "\u2029"):
            self.note.write_text("User: PRIVATE_QUESTION" + separator + "Assistant: " + ANS,
                                 encoding="utf-8")
            with self.subTest(separator=repr(separator)):
                with self.assertRaisesRegex(converter.Refused, "^control_characters$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "control_characters")
        self.assertFalse(self.output.exists())

    def test_xml_password_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("<password>PRIVATE</password>", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("Read the password from the keychain.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_secret_in_a_labeled_xml_tag_is_refused(self):
        args = self.args("markdown", self.note)
        for tag in ("token", "apiKey", "clientSecret", "passphrase", "github_token"):
            self.note.write_text("<" + tag + ">PRIVATE</" + tag + ">", encoding="utf-8")
            with self.subTest(tag=tag):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("Run login <token> before the check.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_secret_in_an_xml_tag_with_attributes_is_refused(self):
        args = self.args("markdown", self.note)
        for line in ('<token type="api">PRIVATE</token>',
                     '<clientSecret\n  env="prod">PRIVATE</clientSecret>'):
            self.note.write_text(line, encoding="utf-8")
            with self.subTest(line=line):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("<p>Run login <token name> before the check.</p>", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_secret_in_an_xml_cdata_block_is_refused(self):
        args = self.args("markdown", self.note)
        for line in ("<token><![CDATA[PRIVATE]]></token>",
                     '<apiKey env="prod">\n  <![CDATA[PRIVATE<VALUE]]>\n</apiKey>'):
            self.note.write_text(line, encoding="utf-8")
            with self.subTest(line=line):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("<p>Run login <token> before <![CDATA[the check]]>.</p>", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_placeholder_inside_an_xml_paragraph_is_accepted(self):
        args = self.args("markdown", self.note)
        self.note.write_text("<p>Run login <token> before the check.</p>", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")
        for line in ("<p><token>PRIVATE</token></p>", "<p><github_Token>PRIVATE</github_token></p>"):
            self.note.write_text(line, encoding="utf-8")
            with self.subTest(line=line):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)

    def test_placeholder_inside_a_tag_named_like_a_label_is_accepted(self):
        args = self.args("markdown", self.note)
        for tag in ("nottoken", "tokenizer"):
            self.note.write_text("<" + tag + ">Run <token> here</" + tag + ">", encoding="utf-8")
            with self.subTest(tag=tag):
                self.assertEqual(self.convert(*args)["status"], "preview")
        for line in ("<nottoken>PRIVATE</nottoken>", "<nottoken><token>PRIVATE</token></nottoken>",
                     '<github_token type="api">PRIVATE</GitHub_Token >', "<my_token_>PRIVATE</my_token_>"):
            self.note.write_text(line, encoding="utf-8")
            with self.subTest(line=line):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)

    def test_closing_tag_must_repeat_the_underscores_of_its_opening_tag(self):
        args = self.args("markdown", self.note)
        for line in ("Run <token> here</token_>", "Run <token_> here</token>"):
            self.note.write_text(line, encoding="utf-8")
            with self.subTest(line=line):
                self.assertEqual(self.convert(*args)["status"], "preview")
        for line in ('<token_ type="api">PRIVATE</Token_>', "<__token__>PRIVATE</__token__>"):
            self.note.write_text(line, encoding="utf-8")
            with self.subTest(line=line):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)

    def test_default_netrc_password_is_refused(self):
        args = self.args("markdown", self.note)
        for gap in (" ", "\n  "):
            self.note.write_text(gap.join(("default", "login app", "password PRIVATE")),
                                 encoding="utf-8")
            with self.subTest(gap=gap):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())

    def test_netrc_password_is_refused(self):
        args = self.args("markdown", self.note)
        for gap in (" ", "\n  "):
            self.note.write_text(gap.join(("machine example.invalid", "login app", "password PRIVATE")),
                                 encoding="utf-8")
            with self.subTest(gap=gap):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("Read the machine login and password from the keychain.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_secret_assigned_to_a_bracketed_key_is_refused(self):
        args = self.args("markdown", self.note)
        for line in ('config["password"] = "PRIVATE"', "os.environ['API_KEY'] = 'PRIVATE'"):
            self.note.write_text(line, encoding="utf-8")
            with self.subTest(line=line), self.assertRaisesRegex(converter.Refused, "sensitive_content"):
                self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text('Read config["password"] from the keychain.', encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_escaped_quotes_cannot_hide_a_labeled_secret(self):
        args = self.args("markdown", self.note)
        for line in (r'curl -d "{\"password\": \"PRIVATE\"}"', r'{\"api_key\":\"PRIVATE\"}'):
            self.note.write_text(line, encoding="utf-8")
            with self.subTest(line=line):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text(r'Read \"password\" from the keychain.', encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_underscore_emphasis_cannot_hide_a_labeled_secret(self):
        args = self.args("markdown", self.note)
        for line in ("__Password__: PRIVATE", "_token_ = PRIVATE", "__Password__ is PRIVATE"):
            self.note.write_text(line, encoding="utf-8")
            with self.subTest(line=line):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("Keep the __password__ in the keychain.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_underscore_emphasis_cannot_hide_an_unlabeled_secret(self):
        args = self.args("markdown", self.note)
        for secret in ("0123456789abcdef" * 2, "Bearer PRIVATE_VALUE", "Basic " + "g" * 20,
                       "eyJhbGciOi.eyJzdWIiOi.c2lnbmF0dXJl", "123456789:" + "g" * 35):
            self.note.write_text("Use _" + secret + "_ here", encoding="utf-8")
            with self.subTest(secret=secret):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("The _bearer_ of this note keeps it.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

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

    def test_google_oauth_token_below_long_token_threshold_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("Google uses ya29." + "g" * 24, encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("Google OAuth access tokens use the ya29. prefix.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_google_client_secret_without_label_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("Google uses GOCSPX-" + "g" * 28, encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("Google OAuth client secrets use the GOCSPX- prefix.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_pypi_token_without_label_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("Registry uses pypi-" + "g" * 40, encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("PyPI API tokens use the pypi- prefix.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_digitalocean_tokens_without_label_are_refused(self):
        args = self.args("markdown", self.note)
        for prefix in ("dop_v1_", "doo_v1_", "dor_v1_"):
            self.note.write_text("Cloud uses " + prefix + "a" * 64, encoding="utf-8")
            with self.subTest(prefix=prefix):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("DigitalOcean tokens use dop_v1_, doo_v1_ and dor_v1_ prefixes.",
                             encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_npmrc_auth_credentials_are_refused(self):
        args = self.args("markdown", self.note)
        for prefix in ("  ", "//registry.example.invalid/:"):
            self.note.write_text("Registry settings\n" + prefix + "_auth=dXNlcjpzZWNyZXQ=\n",
                                 encoding="utf-8")
            with self.subTest(prefix=prefix):
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text("Read the npm _auth setting from the keychain.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_npm_token_without_label_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("Registry uses npm_abcdefghijklmnopqrstuvwxyzABCDEFGHIJ", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("npm access tokens use the npm_ prefix.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_url_password_with_one_letter_scheme_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("Service: x://user:PRIVATE@example.invalid", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "sensitive_content"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.note.write_text("Service: x://example.invalid", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_url_credentials_without_colon_are_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("Service: https://PRIVATE@example.invalid", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("Service: https://example.invalid", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_connection_string_account_key_is_refused(self):
        args = self.args("markdown", self.note)
        self.note.write_text("DefaultEndpointsProtocol=https;AccountName=example;AccountKey="
                             + "g" * 86 + "==", encoding="utf-8")
        with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("Read AccountKey from the keychain.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_signed_url_signature_is_refused(self):
        args = self.args("markdown", self.note)
        for separator in ("?", "?sv=2023-01-01&", "?sv=2023-01-01&amp;"):
            self.note.write_text("Download: https://example.invalid/note" + separator
                                 + "sig=" + "g" * 43 + "%3D", encoding="utf-8")
            with self.subTest(separator=separator):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("Download: https://example.invalid/note?version=1", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_connection_string_password_is_refused(self):
        args = self.args("markdown", self.note)
        for field in (";Pwd=PRIVATE;", "; PWD = {PRIVATE}"):
            self.note.write_text("Database: Server=db.example.invalid;Uid=app" + field, encoding="utf-8")
            with self.subTest(field=field):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("The shell sets PWD=/srv/app before the check.", encoding="utf-8")
        self.assertEqual(self.convert(*args)["status"], "preview")

    def test_protocol_relative_url_credentials_are_refused(self):
        args = self.args("markdown", self.note)
        for url in ("//user:PRIVATE@example.invalid", "//PRIVATE@example.invalid",
                    "//:PRIVATE@example.invalid"):
            self.note.write_text("Service: " + url, encoding="utf-8")
            with self.subTest(url=url):
                with self.assertRaisesRegex(converter.Refused, "^sensitive_content$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], "sensitive_content")
        self.assertFalse(self.output.exists())
        self.note.write_text("Service: //example.invalid/path", encoding="utf-8")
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

    def test_short_packet_writes_are_completed(self):
        real = converter.os.fdopen

        class ShortWrite:
            def __init__(self, stream):
                self.stream = stream

            def __enter__(self):
                return self

            def __exit__(self, *exc):
                self.stream.close()

            def write(self, raw):
                return self.stream.write(raw[:3])

            def __getattr__(self, name):
                return getattr(self.stream, name)

        packet = converter.encode({"version": 1})
        with mock.patch.object(converter.os, "fdopen", side_effect=lambda fd, mode: ShortWrite(real(fd, mode))):
            converter.write_packet(self.output, packet)
        self.assertEqual(self.output.read_bytes(), packet + b"\n")

    def test_short_packet_write_removes_incomplete_output(self):
        real = converter.os.fdopen

        class ShortWrite:
            def __init__(self, stream):
                self.stream = stream

            def __enter__(self):
                return self

            def __exit__(self, *exc):
                self.stream.close()

            def write(self, raw):
                return self.stream.write(raw[:-1])

            def __getattr__(self, name):
                return getattr(self.stream, name)

        with mock.patch.object(converter.os, "fdopen", side_effect=lambda fd, mode: ShortWrite(real(fd, mode))):
            with self.assertRaises(OSError):
                converter.write_packet(self.output, converter.encode({"version": 1}))
        self.assertFalse(self.output.exists())

    def test_full_disk_removes_incomplete_packet_and_allows_retry(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        save = [*args, "--expect", key, "--out", str(self.output)]
        with mock.patch.object(converter.os, "fsync", side_effect=OSError(errno.ENOSPC, "disk full")):
            with self.assertRaisesRegex(converter.Refused, "^output_full_free_space_and_retry$"):
                self.convert(*save)
        self.assertFalse(self.output.exists())
        self.assertEqual(self.convert(*save)["status"], "written")
        self.assertEqual(json.loads(self.output.read_bytes())["memories"][0]["text"], ANS)

    def test_full_disk_during_create_says_to_free_space_and_retry(self):
        with mock.patch.object(converter.os, "open", side_effect=OSError(errno.ENOSPC, "disk full")):
            with self.assertRaisesRegex(converter.Refused, "^output_full_free_space_and_retry$"):
                converter.write_packet(self.output, converter.encode({"version": 1}))
        self.assertFalse(self.output.exists())
        converter.write_packet(self.output, converter.encode({"version": 1}))
        self.assertEqual(self.output.read_bytes(), converter.encode({"version": 1}) + b"\n")

    def test_read_only_disk_says_to_choose_a_writable_folder(self):
        packet = converter.encode({"version": 1})
        with mock.patch.object(converter.os, "open", side_effect=OSError(errno.EROFS, "read-only")):
            with self.assertRaisesRegex(converter.Refused, "^output_read_only_choose_writable_folder$"):
                converter.write_packet(self.output, packet)
        self.assertFalse(self.output.exists())
        converter.write_packet(self.output, packet)
        self.assertEqual(self.output.read_bytes(), packet + b"\n")

    def test_too_long_output_name_says_to_use_a_shorter_one(self):
        reason = "output_path_too_long_use_shorter_file_name"
        failure = OSError(errno.ENAMETOOLONG, "name too long")
        with mock.patch.object(converter.os, "open", side_effect=failure):
            with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
                converter.write_packet(self.output, converter.encode({"version": 1}))
        args = self.args("markdown", self.note, "--lines", "2-2")
        if os.name != "nt":
            key = self.convert(*args)["preview_sha256"]
            save = [*args, "--expect", key, "--out", str(self.root / ("x" * 300 + ".json"))]
            self.assertEqual(self.run_adapter(save, ok=False)["reason"], reason)
        self.assertEqual(self.write(args)["text"], ANS)

    def test_exceeded_disk_quota_says_to_free_space_and_retry(self):
        packet = converter.encode({"version": 1})
        for call in ("open", "fsync"):
            failure = OSError(errno.EDQUOT, "quota exceeded")
            with self.subTest(call=call), mock.patch.object(converter.os, call, side_effect=failure):
                with self.assertRaisesRegex(converter.Refused, "^output_full_free_space_and_retry$"):
                    converter.write_packet(self.output, packet)
            self.assertFalse(self.output.exists())
        converter.write_packet(self.output, packet)
        self.assertEqual(self.output.read_bytes(), packet + b"\n")

    def test_failed_packet_write_removes_incomplete_output(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        save = [*args, "--expect", key, "--out", str(self.output)]
        with mock.patch.object(converter.os, "fsync", side_effect=OSError("disk full")):
            with self.assertRaises(OSError):
                self.convert(*save)
        self.assertFalse(self.output.exists())
        self.assertEqual(self.convert(*save)["status"], "written")

    def test_output_descriptor_is_closed_if_stream_creation_fails(self):
        packet = converter.encode({"version": 1})
        with mock.patch.object(converter.os, "fdopen", side_effect=OSError("stream failed")), \
                mock.patch.object(converter.os, "close", wraps=converter.os.close) as close:
            with self.assertRaisesRegex(OSError, "stream failed"):
                converter.write_packet(self.output, packet)
        close.assert_called_once()
        with self.assertRaises(OSError):
            os.fstat(close.call_args[0][0])
        self.assertFalse(self.output.exists())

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

    def test_permission_errors_say_what_to_check(self):
        args = self.args("markdown", self.note)
        with mock.patch.object(converter.os, "open", side_effect=PermissionError):
            with self.assertRaisesRegex(converter.Refused, "^source_not_readable_check_permissions$"):
                self.convert(*args)
            with self.assertRaisesRegex(converter.Refused, "^output_not_writable_check_permissions$"):
                converter.write_packet(self.output, converter.encode({"version": 1}))
        self.assertFalse(self.output.exists())

    def test_folder_that_cannot_be_entered_says_to_check_permissions(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        with mock.patch.object(Path, "resolve", side_effect=PermissionError(errno.EACCES, "denied")):
            with self.assertRaisesRegex(converter.Refused, "^source_not_readable_check_permissions$"):
                self.convert(*args)
            with self.assertRaisesRegex(converter.Refused, "^output_not_writable_check_permissions$"):
                converter.write_packet(self.output, converter.encode({"version": 1}))
        self.assertFalse(self.output.exists())
        self.assertEqual(self.write(args)["text"], ANS)

    def test_source_disappearing_before_inspection_reports_source_changed(self):
        args = self.args("markdown", self.note)
        real = converter.resolve_exact

        def disappearing(path, reason):
            real(path, reason)
            path.unlink()

        with mock.patch.object(converter, "resolve_exact", side_effect=disappearing):
            with self.assertRaisesRegex(converter.Refused, "^source_changed$"):
                self.convert(*args)
        self.assertFalse(self.output.exists())

    def test_source_descriptor_is_closed_if_stream_creation_fails(self):
        args = self.args("markdown", self.note)
        with mock.patch.object(converter.os, "fdopen", side_effect=OSError("stream failed")), \
                mock.patch.object(converter.os, "close", wraps=converter.os.close) as close:
            with self.assertRaisesRegex(OSError, "stream failed"):
                self.convert(*args)
        close.assert_called_once()
        with self.assertRaises(OSError):
            os.fstat(close.call_args[0][0])

    def test_source_disappearing_before_open_reports_source_changed(self):
        args = self.args("markdown", self.note)
        with mock.patch.object(converter.os, "open", side_effect=FileNotFoundError) as opening:
            with self.assertRaisesRegex(converter.Refused, "^source_changed$"):
                self.convert(*args)
        opening.assert_called_once()

    def test_source_parent_replaced_by_file_before_open_reports_source_changed(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        with mock.patch.object(converter.os, "open",
                               side_effect=NotADirectoryError(errno.ENOTDIR, "parent changed")) as opening:
            with self.assertRaisesRegex(converter.Refused, "^source_changed$"):
                self.convert(*args)
        opening.assert_called_once()
        self.assertFalse(self.output.exists())
        self.assertEqual(self.write(args)["text"], ANS)

    def test_source_replaced_by_symlink_before_open_reports_source_changed(self):
        args = self.args("markdown", self.note)
        with mock.patch.object(converter.os, "open", side_effect=OSError(errno.ELOOP, "symlink")) as opening:
            with self.assertRaisesRegex(converter.Refused, "^source_changed$"):
                self.convert(*args)
        opening.assert_called_once()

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
                    return mock.Mock(st_size=info.st_size, st_nlink=info.st_nlink, st_mtime_ns=info.st_mtime_ns,
                                     st_ctime_ns=info.st_ctime_ns + 1)
                return info

            with self.subTest(source=source), mock.patch.object(converter.os, "fstat", side_effect=changed):
                with self.assertRaisesRegex(converter.Refused, "source_changed"):
                    self.convert(*self.args(source, path, *extra))

    def test_source_gaining_hard_link_during_read_is_refused(self):
        real = converter.os.fstat
        calls = []

        def changed(fd):
            info = real(fd)
            calls.append(info)
            if len(calls) == 2:
                return mock.Mock(st_size=info.st_size, st_nlink=2, st_mtime_ns=info.st_mtime_ns,
                                 st_ctime_ns=info.st_ctime_ns)
            return info

        with mock.patch.object(converter.os, "fstat", side_effect=changed):
            with self.assertRaisesRegex(converter.Refused, "source_changed"):
                self.convert(*self.args("markdown", self.note))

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

    def test_missing_or_file_output_parent_reports_the_reason(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        missing = self.root / "missing" / "packet.json"
        for out, reason in ((missing, "output_folder_missing_choose_existing_folder"),
                            (self.note / "packet.json", "output_path")):
            save = [*args, "--expect", key, "--out", str(out)]
            with self.subTest(out=str(out)):
                with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
                    self.convert(*save)
                self.assertEqual(self.run_adapter(save, ok=False)["reason"], reason)
        self.assertFalse(missing.parent.exists())
        missing.parent.mkdir()
        self.assertEqual(self.run_adapter([*args, "--expect", key, "--out", str(missing)])["status"], "written")

    def test_wrong_output_name_or_folder_reason_says_what_to_use(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        reason = "output_path_use_json_file_name_outside_spool_and_git_folders"
        for out in (self.root / "packet.txt", self.root / ".spool" / "packet.json",
                    self.root / ".git" / "packet.json"):
            save = [*args, "--expect", key, "--out", str(out)]
            with self.subTest(out=str(out)):
                with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
                    self.convert(*save)
                self.assertEqual(self.run_adapter(save, ok=False)["reason"], reason)
                self.assertFalse(out.exists())
        self.assertEqual(self.write(args)["text"], ANS)

    def test_expect_without_output_reason_says_to_add_out(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        missing_out = [*args, "--expect", key]
        reason = "expect_requires_output_add_out_with_new_json_path"
        with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
            self.convert(*missing_out)
        self.assertEqual(self.run_adapter(missing_out, ok=False)["reason"], reason)

    def test_missing_or_file_source_path_reports_source_path(self):
        for path, reason in ((self.root / "missing.md", "source_path_missing_select_existing_file"),
                             (self.note / "missing.md", "source_path")):
            args = self.args("markdown", path)
            with self.subTest(path=str(path)):
                with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
                    self.convert(*args)
                self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)

    def test_missing_source_can_be_created_and_retried(self):
        path = self.root / "missing.md"
        args = self.args("markdown", path)
        reason = "source_path_missing_select_existing_file"
        with self.assertRaisesRegex(converter.Refused, "^" + reason + "$"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], reason)
        self.assertFalse(self.output.exists())
        path.write_text(ANS, encoding="utf-8")
        self.assertEqual(self.write(args)["text"], ANS)

    def test_symlink_loop_reports_the_affected_path(self):
        args = self.args("markdown", self.note)
        # Python 3.9 reports a resolution loop as RuntimeError.
        with mock.patch.object(Path, "resolve", side_effect=RuntimeError("Symlink loop")):
            with self.assertRaisesRegex(converter.Refused, "^source_path$"):
                self.convert(*args)
            with self.assertRaisesRegex(converter.Refused, "^output_path$"):
                converter.write_packet(self.output, converter.encode({"version": 1}))
        self.assertFalse(self.output.exists())

    def test_relative_or_linked_path_reason_says_what_path_to_use(self):
        args = self.args("markdown", self.note, "--lines", "2-2")
        key = self.convert(*args)["preview_sha256"]
        cases = [(self.args("markdown", "note.md"), "source"),
                 ([*args, "--expect", key, "--out", "project-note.json"], "output")]
        if os.name != "nt":
            linked = self.root / "linked"
            linked.symlink_to(self.root, target_is_directory=True)
            cases.append((self.args("markdown", linked / "note.md"), "source"))
        for case, kind in cases:
            with self.subTest(case=case):
                self.assertEqual(self.run_adapter(case, ok=False)["reason"],
                                 kind + "_path_use_absolute_path_without_links")
        self.assertFalse(self.output.exists())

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

    def test_json_depth_check_takes_runs_of_strings_together(self):
        class Counted:
            def __init__(self, pattern):
                self.pattern = pattern
                self.matches = 0

            def sub(self, new, raw):
                result, count = self.pattern.subn(new, raw)
                self.matches += count
                return result

        rows = [{f"key-{i}": "[" for i in range(200)}]
        counted = Counted(converter.JSON_TOKEN)
        with mock.patch.object(converter, "JSON_TOKEN", counted):
            self.assertEqual(converter.decode(converter.encode(rows)), rows)
        self.assertLess(counted.matches, 20)

    def test_json_depth_check_steps_follow_depth_not_size(self):
        steps = 0

        class Brackets(bytes):
            def translate(self, table, delete=b""):
                return Brackets(bytes.translate(self, table, delete))

            def replace(self, old, new, count=-1):
                nonlocal steps
                steps += 1
                return Brackets(bytes.replace(self, old, new, count))

        class Counted:
            def __init__(self, pattern):
                self.pattern = pattern

            def finditer(self, raw):
                nonlocal steps
                for match in self.pattern.finditer(raw):
                    steps += 1
                    yield match

            def sub(self, new, raw):
                return Brackets(self.pattern.sub(new, raw))

        for size in (20, 200):
            nodes = {f"node-{i}": node(f"node-{i}", None, "user", "]}[{") for i in range(size)}
            rows = [dict(conversation(), mapping=nodes)]
            raw = converter.encode(rows)
            steps = 0
            with self.subTest(size=size), \
                    mock.patch.object(converter, "JSON_TOKEN", Counted(converter.JSON_TOKEN)):
                self.assertEqual(converter.decode(raw), rows)
                # One for each level: rows, row, mapping, node, message, content and parts.
                self.assertEqual(steps, 7)
        limit = converter.JSON_DEPTH
        for start, end in ((b"[", b"]"), (b'{"a":', b"}")):
            with self.subTest(start=start):
                converter.decode(start * (limit - 1) + b"[]" + end * (limit - 1))
                for raw in (start * limit + b"[]" + end * limit, start * (limit + 1)):
                    with mock.patch.object(converter.json, "loads") as loads:
                        with self.assertRaisesRegex(converter.Refused, "^unsupported_format$"):
                            converter.decode(raw)
                    loads.assert_not_called()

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

    def test_overflowing_json_number_reports_unsupported_format(self):
        exported = self.chat.read_bytes()
        self.chat.write_bytes(exported[:2] + b'"padding":1e999,' + exported[2:])
        args = self.args("chatgpt", self.chat, *SCOPE)
        with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")

    def test_oversized_json_integer_reports_unsupported_format(self):
        self.chat.write_bytes(b"[" + b"9" * 5000 + b"]")
        args = self.args("chatgpt", self.chat, *SCOPE)
        with self.assertRaisesRegex(converter.Refused, "unsupported_format"):
            self.convert(*args)
        self.assertEqual(self.run_adapter(args, ok=False)["reason"], "unsupported_format")

    def test_json_integer_limit_does_not_depend_on_runtime_limits(self):
        if hasattr(sys, "set_int_max_str_digits"):
            digits = sys.get_int_max_str_digits()
            sys.set_int_max_str_digits(10000)
            self.addCleanup(sys.set_int_max_str_digits, digits)
        exported = self.chat.read_bytes()
        self.chat.write_bytes(exported[:2] + b"\"padding\":" + b"9" * 5000 + b"," + exported[2:])
        args = self.args("chatgpt", self.chat, *SCOPE)
        with self.assertRaisesRegex(converter.Refused, "^unsupported_format$"):
            self.convert(*args)

    def test_malformed_chatgpt_conversation_reports_refused_reason(self):
        args = self.args("chatgpt", self.chat, *SCOPE)
        for mutate, reason in (
            (lambda row: row.pop("mapping"), "unsupported_format"),
            (lambda row: row.pop("current_node"), "unsupported_format"),
            (lambda row: row["mapping"][MESSAGE].pop("parent"), "unsupported_format"),
            (lambda row: row["mapping"][MESSAGE]["message"].pop("author"), "visible_text_only"),
            (lambda row: row["mapping"][MESSAGE]["message"].update(content=None), "visible_text_only"),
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
