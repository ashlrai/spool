"""Use a temporary local bus and a simulated Shortcut. Never contact Messages."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import tracemalloc
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import messages_bus as bus


BIN = Path(os.getenv("SPOOL_BIN", "target/debug/spool")).absolute()
ROUTE = dict(transport="imessage", workspace="local", target="instinct")
BODY = "PRIVATE_HANDOFF\n\t$HOME 👋 «résumé»\r\n"
REAL_RUN = subprocess.run


class PacketTests(unittest.TestCase):
    def setUp(self):
        self.args = SimpleNamespace(id="task", target="instinct", expect_pool="a" * 64,
                                    expect="b" * 64, spool="/trusted/spool", pool="/trusted/pool.json")
        self.row = dict(ROUTE, id="task", pool_sha256=self.args.expect_pool, expect=self.args.expect,
                        version=1, agent="reviewer", text=BODY)

    def test_strict_local_packet(self):
        invalid = [
            {"version": True}, {"workspace": "other"}, {"transport": "slack"},
            {"pool_sha256": "f" * 64}, {"id": "other"}, {"target": "other"},
            {"agent": "-agent"}, {"expect": "x" * 64}, {"text": "\t \r\n"},
            {"text": "💡" * 1025}, {"text": "a\x1b"}, {"text": "a\x80"},
            {"text": []}, {"address": "private"}, {"command": "private"},
        ]
        raw = [json.dumps(dict(self.row, **entry)).encode() for entry in invalid]
        raw.extend([b'{"id":"task",' + json.dumps(self.row).encode()[1:],
                    b'\xff', b" " * 32768 + json.dumps(self.row).encode()])
        for data in raw:
            with patch.object(bus.subprocess, "run", return_value=SimpleNamespace(returncode=0, stdout=data)):
                with self.assertRaises((bus.Hold, ValueError)):
                    bus.packet(self.args, "preview")

    def test_extra_fields_are_rejected_before_dictionary_construction(self):
        data = json.dumps({str(index): index for index in range(1000)}).encode()
        output = SimpleNamespace(returncode=0, stdout=data)
        with patch.object(bus.subprocess, "run", return_value=output), \
                patch.object(bus, "dict", wraps=dict, create=True) as constructed:
            with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                bus.packet(self.args, "preview")
        self.assertEqual(sum(len(call.args[0]) for call in constructed.call_args_list), 0)
        output = SimpleNamespace(returncode=0, stdout=json.dumps(self.row).encode())
        with patch.object(bus.subprocess, "run", return_value=output):
            self.assertEqual(bus.packet(self.args, "preview"), self.row)

    def test_unknown_fields_are_rejected_before_dictionary_construction(self):
        row = dict(self.row)
        row["address"] = row.pop("target")
        output = SimpleNamespace(returncode=0, stdout=json.dumps(row).encode())
        with patch.object(bus.subprocess, "run", return_value=output), \
                patch.object(bus, "dict", wraps=dict, create=True) as constructed:
            with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                bus.packet(self.args, "preview")
        self.assertEqual(sum(len(call.args[0]) for call in constructed.call_args_list), 0)
        output = SimpleNamespace(returncode=0, stdout=json.dumps(self.row).encode())
        with patch.object(bus.subprocess, "run", return_value=output):
            self.assertEqual(bus.packet(self.args, "preview"), self.row)

    def test_blank_check_scans_the_body_without_stripping_a_copy(self):
        class Counted(str):
            calls = []

            def strip(self):
                self.calls.append("strip")
                return super().strip()

            def isspace(self):
                self.calls.append("isspace")
                return super().isspace()

        row = dict(self.row, text=Counted(BODY))
        output = SimpleNamespace(returncode=0, stdout=json.dumps(row).encode())
        Counted.calls = []
        with patch.object(bus.subprocess, "run", return_value=output), \
                patch.object(bus.json, "loads", return_value=row):
            self.assertEqual(bus.packet(self.args, "preview")["text"], BODY)
        self.assertEqual(Counted.calls, ["isspace"])

    def test_invisible_formatting_is_rejected_before_the_shortcut(self):
        for text in ["approve\u200b now", "approve\u202e now", "approve\U000e0020 now",
                     "approve\u2028 now", "approve\u2029 now"]:
            data = json.dumps(dict(self.row, text=text)).encode()
            output = SimpleNamespace(returncode=0, stdout=data)
            with patch.object(bus.subprocess, "run", return_value=output):
                with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                    bus.packet(self.args, "preview")

    def test_combining_grapheme_joiner_is_rejected_before_the_shortcut(self):
        data = json.dumps(dict(self.row, text="approve\u034f now")).encode()
        output = SimpleNamespace(returncode=0, stdout=data)
        with patch.object(bus.subprocess, "run", return_value=output):
            with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                bus.packet(self.args, "preview")

    def test_null_notehead_is_rejected_before_the_shortcut(self):
        data = json.dumps(dict(self.row, text="approve\U0001d159 now")).encode()
        output = SimpleNamespace(returncode=0, stdout=data)
        with patch.object(bus.subprocess, "run", return_value=output):
            with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                bus.packet(self.args, "preview")

    def test_blank_hieroglyphs_are_rejected_when_python_calls_them_printable(self):
        class Newer(str):
            def isprintable(self):
                return True

        for text in ["approve\U00013441now", "approve\U00013442now"]:
            row = dict(self.row, text=Newer(text))
            output = SimpleNamespace(returncode=0, stdout=json.dumps(row).encode())
            with patch.object(bus.subprocess, "run", return_value=output), \
                    patch.object(bus.json, "loads", return_value=row):
                with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                    bus.packet(self.args, "preview")

    def test_brahmi_number_joiner_is_rejected_before_the_shortcut(self):
        data = json.dumps(dict(self.row, text="approve\U0001107fnow")).encode()
        output = SimpleNamespace(returncode=0, stdout=data)
        with patch.object(bus.subprocess, "run", return_value=output):
            with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                bus.packet(self.args, "preview")

    def test_khitan_filler_is_rejected_before_the_shortcut(self):
        data = json.dumps(dict(self.row, text="approve\U00016fe4now")).encode()
        output = SimpleNamespace(returncode=0, stdout=data)
        with patch.object(bus.subprocess, "run", return_value=output):
            with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                bus.packet(self.args, "preview")

    def test_braille_blank_is_rejected_before_the_shortcut(self):
        data = json.dumps(dict(self.row, text="approve\u2800now")).encode()
        output = SimpleNamespace(returncode=0, stdout=data)
        with patch.object(bus.subprocess, "run", return_value=output):
            with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                bus.packet(self.args, "preview")

    def test_hangul_fillers_are_rejected_before_the_shortcut(self):
        for text in ["approve\u115fnow", "approve\u1160now", "approve\u3164now", "approve\uffa0now"]:
            data = json.dumps(dict(self.row, text=text)).encode()
            output = SimpleNamespace(returncode=0, stdout=data)
            with patch.object(bus.subprocess, "run", return_value=output):
                with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                    bus.packet(self.args, "preview")

    def test_variation_selectors_are_rejected_before_the_shortcut(self):
        for text in ["approve\ufe00 now", "approve\ufe0f now",
                     "approve\U000e0100 now", "approve\U000e01ef now"]:
            data = json.dumps(dict(self.row, text=text)).encode()
            output = SimpleNamespace(returncode=0, stdout=data)
            with patch.object(bus.subprocess, "run", return_value=output):
                with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                    bus.packet(self.args, "preview")

    def test_invisible_khmer_vowels_are_rejected_before_the_shortcut(self):
        for text in ["approve\u17b4now", "approve\u17b5now"]:
            data = json.dumps(dict(self.row, text=text)).encode()
            output = SimpleNamespace(returncode=0, stdout=data)
            with patch.object(bus.subprocess, "run", return_value=output):
                with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                    bus.packet(self.args, "preview")

    def test_mongolian_variation_selectors_are_rejected_before_the_shortcut(self):
        for text in ["approve\u180b now", "approve\u180c now",
                     "approve\u180d now", "approve\u180f now"]:
            data = json.dumps(dict(self.row, text=text)).encode()
            output = SimpleNamespace(returncode=0, stdout=data)
            with patch.object(bus.subprocess, "run", return_value=output):
                with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                    bus.packet(self.args, "preview")

    def test_private_or_undefined_text_is_rejected_before_the_shortcut(self):
        for text in ["approve\ue000 now", "approve\U000f0000 now", "approve\ufffe now"]:
            data = json.dumps(dict(self.row, text=text)).encode()
            output = SimpleNamespace(returncode=0, stdout=data)
            with patch.object(bus.subprocess, "run", return_value=output):
                with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                    bus.packet(self.args, "preview")

    def test_ascii_body_skips_unicode_category_lookup(self):
        text = "a" * 4096
        data = json.dumps(dict(self.row, text=text)).encode()
        output = SimpleNamespace(returncode=0, stdout=data)
        with patch.object(bus.subprocess, "run", return_value=output):
            with patch.object(bus.unicodedata, "category",
                              wraps=bus.unicodedata.category) as counted:
                self.assertEqual(bus.packet(self.args, "preview")["text"], text)
        self.assertEqual(counted.call_count, 0)

    def test_multiline_ascii_body_copies_no_characters_for_translation(self):
        translated = []

        class Counted(str):
            def translate(self, table):
                translated.append(len(self))
                return super().translate(table)

        for suffix, held in [("\r\n\t", False), ("\r\n\x1b", True)]:
            text = Counted("a" * 4093 + suffix)
            row = dict(self.row, text=text)
            output = SimpleNamespace(returncode=0, stdout=json.dumps(row).encode())
            with patch.object(bus.subprocess, "run", return_value=output), \
                    patch.object(bus.json, "loads", return_value=row):
                if held:
                    with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                        bus.packet(self.args, "preview")
                else:
                    self.assertEqual(bus.packet(self.args, "preview")["text"], text)
        self.assertEqual(sum(translated), 0)

    def test_body_without_tabs_or_line_breaks_skips_translation(self):
        translated = []

        class Counted(str):
            def translate(self, table):
                translated.append(len(self))
                return super().translate(table)

        for suffix, held in [("\u00a0", False), ("\u200b", True)]:
            text = Counted("a" * 4000 + suffix * 40)
            row = dict(self.row, text=text)
            output = SimpleNamespace(returncode=0, stdout=json.dumps(row).encode())
            with patch.object(bus.subprocess, "run", return_value=output), \
                    patch.object(bus.json, "loads", return_value=row):
                if held:
                    with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                        bus.packet(self.args, "preview")
                else:
                    self.assertEqual(bus.packet(self.args, "preview")["text"], text)
        self.assertEqual(sum(translated), 0)

    def test_mixed_body_looks_up_each_distinct_non_ascii_character_once(self):
        for text, held in [("a" * 4000 + "\u00a0" * 40, False), ("a" * 4000 + "\u200b" * 3, True)]:
            data = json.dumps(dict(self.row, text=text)).encode()
            output = SimpleNamespace(returncode=0, stdout=data)
            with patch.object(bus.subprocess, "run", return_value=output):
                with patch.object(bus.unicodedata, "category",
                                  wraps=bus.unicodedata.category) as counted:
                    if held:
                        with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                            bus.packet(self.args, "preview")
                    else:
                        self.assertEqual(bus.packet(self.args, "preview")["text"], text)
            self.assertEqual(counted.call_count, 1)

    def test_repeated_characters_are_checked_once_each_before_category_lookup(self):
        calls = []

        class Char(str):
            def isascii(self):
                calls.append(self)
                return super().isascii()

        class Body(str):
            def __iter__(self):
                return map(Char, str.__iter__(self))

        row = dict(self.row, text=Body("a" * 4000 + "\u00a0" * 40))
        output = SimpleNamespace(returncode=0, stdout=json.dumps(row).encode())
        with patch.object(bus.subprocess, "run", return_value=output), \
                patch.object(bus.json, "loads", return_value=row):
            self.assertEqual(bus.packet(self.args, "preview"), row)
        self.assertEqual(len(calls), 2)

    def test_collected_characters_are_not_checked_for_printability_again(self):
        calls = []

        class Char(str):
            def isprintable(self):
                calls.append(self)
                return super().isprintable()

        class Body(str):
            def __iter__(self):
                return map(Char, str.__iter__(self))

        row = dict(self.row, text=Body("a" * 4000 + "\u00a0" * 40))
        output = SimpleNamespace(returncode=0, stdout=json.dumps(row).encode())
        with patch.object(bus.subprocess, "run", return_value=output), \
                patch.object(bus.json, "loads", return_value=row):
            self.assertEqual(bus.packet(self.args, "preview"), row)
        self.assertEqual(calls, ["\u00a0"])

    def test_rejected_body_stops_checking_at_the_first_hidden_character(self):
        calls = []

        class Char(str):
            def isascii(self):
                calls.append(self)
                return super().isascii()

        class Body(str):
            def __iter__(self):
                return map(Char, str.__iter__(self))

        row = dict(self.row, text=Body("\u200b" + "".join(chr(0xAC00 + index) for index in range(1000))))
        output = SimpleNamespace(returncode=0, stdout=json.dumps(row).encode())
        with patch.object(bus.subprocess, "run", return_value=output), \
                patch.object(bus.json, "loads", return_value=row):
            with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                bus.packet(self.args, "preview")
        self.assertEqual(calls, ["\u200b"])

    def test_rejected_body_is_not_read_past_the_first_hidden_character(self):
        read = []

        class Body(str):
            def __iter__(self):
                for char in str.__iter__(self):
                    read.append(char)
                    yield char

        row = dict(self.row, text=Body("\u200b" + "".join(chr(0xAC00 + index) for index in range(1000))))
        output = SimpleNamespace(returncode=0, stdout=json.dumps(row).encode())
        with patch.object(bus.subprocess, "run", return_value=output), \
                patch.object(bus.json, "loads", return_value=row):
            with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                bus.packet(self.args, "preview")
        self.assertEqual(read, ["\u200b"])

    def test_category_checks_collect_only_non_ascii_characters(self):
        text = "".join(chr(index) for index in range(32, 127)) + "\u00a0" * 10
        data = json.dumps(dict(self.row, text=text)).encode()
        output = SimpleNamespace(returncode=0, stdout=data)
        with patch.object(bus.subprocess, "run", return_value=output), \
                patch.object(bus.unicodedata, "category", wraps=bus.unicodedata.category) as counted:
            self.assertEqual(bus.packet(self.args, "preview")["text"], text)
        self.assertEqual(counted.call_count, 1)

    def test_mixed_unicode_collects_only_nonprinting_characters(self):
        text = "".join(chr(0xAC00 + index) for index in range(1000)) + "\u00a0"
        data = json.dumps(dict(self.row, text=text)).encode()
        output = SimpleNamespace(returncode=0, stdout=data)
        with patch.object(bus.subprocess, "run", return_value=output), \
                patch.object(bus.unicodedata, "category", wraps=bus.unicodedata.category) as counted:
            self.assertEqual(bus.packet(self.args, "preview")["text"], text)
        self.assertEqual(counted.call_count, 1)

    def test_printable_non_ascii_text_skips_unicode_category_lookup(self):
        text = "".join(chr(0x400 + index) for index in range(64)) * 2
        data = json.dumps(dict(self.row, text=text)).encode()
        output = SimpleNamespace(returncode=0, stdout=data)
        with patch.object(bus.subprocess, "run", return_value=output):
            with patch.object(bus.unicodedata, "category",
                              wraps=bus.unicodedata.category) as counted:
                self.assertEqual(bus.packet(self.args, "preview")["text"], text)
        self.assertEqual(counted.call_count, 0)

    def test_printable_non_ascii_text_is_not_collected_for_category_checks(self):
        text = "".join(chr(0xAC00 + index) for index in range(1024))
        data = json.dumps(dict(self.row, text=text)).encode()
        output = SimpleNamespace(returncode=0, stdout=data)
        collected = []

        def counting_set(items=()):
            kept = set(items)
            collected.append(len(kept))
            return kept

        with patch.object(bus.subprocess, "run", return_value=output):
            with patch.object(bus, "set", counting_set, create=True):
                self.assertEqual(bus.packet(self.args, "preview")["text"], text)
        self.assertEqual(collected, [])

    def test_multiline_printable_non_ascii_text_skips_category_collection(self):
        text = "".join(chr(0xAC00 + index) for index in range(1024)) + "\r\n\t"
        data = json.dumps(dict(self.row, text=text)).encode()
        output = SimpleNamespace(returncode=0, stdout=data)
        collected = []

        def counting_set(items=()):
            kept = set(items)
            collected.append(len(kept))
            return kept

        with patch.object(bus.subprocess, "run", return_value=output):
            with patch.object(bus, "set", counting_set, create=True):
                self.assertEqual(bus.packet(self.args, "preview")["text"], text)
        self.assertEqual(collected, [])

    def test_oversized_utf8_body_skips_unicode_category_lookup(self):
        text = "a" + "\u00a0" * 2049
        data = json.dumps(dict(self.row, text=text)).encode()
        output = SimpleNamespace(returncode=0, stdout=data)
        with patch.object(bus.subprocess, "run", return_value=output):
            with patch.object(bus.unicodedata, "category",
                              wraps=bus.unicodedata.category) as counted:
                with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                    bus.packet(self.args, "preview")
        self.assertEqual(counted.call_count, 0)

    def test_utf8_budget_is_checked_before_scanning_characters(self):
        for text in ["💡" * 1025, "a" + "\ud800" * 2049]:
            output = SimpleNamespace(returncode=0, stdout=json.dumps(
                dict(self.row, text=text)).encode())
            with patch.object(bus.subprocess, "run", return_value=output), \
                    patch.object(bus.re, "search", wraps=bus.re.search) as scan:
                with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                    bus.packet(self.args, "preview")
            self.assertEqual(sum(len(call.args[1]) for call in scan.call_args_list), 0)
        for text, held in [("💡" * 1024, False), ("a" * 1024 + "\ud800", True)]:
            output = SimpleNamespace(returncode=0, stdout=json.dumps(
                dict(self.row, text=text)).encode())
            with patch.object(bus.subprocess, "run", return_value=output):
                if held:
                    with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                        bus.packet(self.args, "preview")
                else:
                    self.assertEqual(bus.packet(self.args, "preview")["text"], text)

    def test_short_non_ascii_body_is_not_encoded_to_count_utf8_bytes(self):
        class Counted(str):
            calls = []

            def encode(self, *args):
                self.calls.append(args)
                return super().encode(*args)

        text = Counted("é" * 1024)
        row = dict(self.row, text=text)
        output = SimpleNamespace(returncode=0, stdout=json.dumps(row).encode())
        Counted.calls = []
        with patch.object(bus.subprocess, "run", return_value=output), \
                patch.object(bus.json, "loads", return_value=row):
            self.assertEqual(bus.packet(self.args, "preview")["text"], text)
        self.assertEqual(Counted.calls, [])

    def test_long_body_checks_ascii_once(self):
        class Counted(str):
            calls = 0

            def isascii(self):
                Counted.calls += 1
                return super().isascii()

        for text in ("a" * 2048, "a" * 1024 + "é"):
            body = Counted(text)
            row = dict(self.row, text=body)
            output = SimpleNamespace(returncode=0, stdout=json.dumps(row).encode())
            Counted.calls = 0
            with patch.object(bus.subprocess, "run", return_value=output), \
                    patch.object(bus.json, "loads", return_value=row):
                self.assertEqual(bus.packet(self.args, "preview")["text"], text)
            self.assertEqual(Counted.calls, 1)

    def test_packet_validation_never_uses_string_pattern_cache_lookups(self):
        output = SimpleNamespace(returncode=0, stdout=json.dumps(self.row).encode())
        lookups = []
        compile_once = bus.re._compile

        def counted(pattern, flags=0):
            lookups.append(pattern)
            return compile_once(pattern, flags)

        with patch.object(bus.subprocess, "run", return_value=output), \
                patch.object(bus.re, "_compile", counted):
            self.assertEqual(bus.packet(self.args, "preview"), self.row)
        self.assertEqual(sum(isinstance(pattern, str) for pattern in lookups), 0)

    def test_unreadable_engine_output_is_held_before_any_claim(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            cmd = ["--spool", str(engine), "--pool", str(engine), "--expect-pool", "a" * 64,
                   "--id", "task", "--target", "instinct", "submit", "--expect", "b" * 64,
                   "--confirm", "instinct"]
            for data in [b"", json.dumps(self.row).encode()[:-1], b"\xff", b"[" * 20000,
                         json.dumps(dict(self.row, text="a\ud800")).encode()]:
                stdout = io.StringIO()
                with patch.object(bus, "available", return_value=True), \
                        patch.object(bus.subprocess, "run", return_value=SimpleNamespace(
                            returncode=0, stdout=data)) as runner, redirect_stdout(stdout):
                    self.assertEqual(bus.main(cmd), 2)
                self.assertEqual(json.loads(stdout.getvalue()), {
                    "state": "held", "reason": "invalid_packet", "check_local_receipt": True,
                    "next": ("The engine returned a malformed or disallowed message packet, so this "
                             "run wrote no claim and sent nothing. Use an agent ID of 1 to 64 ASCII "
                             "letters, digits, underscores, or hyphens starting with a letter or digit. "
                             "Confirm that --spool is a "
                             "compatible spool binary and that the queued message text is neither empty "
                             "nor whitespace-only, stays within 4096 UTF-8 bytes, has no invisible or "
                             "private-use characters or characters newer than this Python's Unicode data, "
                             "and has no control characters other than tab, line feed, or carriage "
                             "return, then retry.")})
                self.assertEqual(runner.call_count, 1)
                self.assertIn("preview", runner.call_args[0][0])

    def test_invalid_packet_says_nothing_was_sent_and_how_to_fix_it(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            prefix = ["--spool", str(engine), "--pool", str(engine), "--expect-pool", "a" * 64,
                      "--id", "task", "--target", "instinct"]
            bad = SimpleNamespace(returncode=0, stdout=json.dumps(
                dict(self.row, text="approve\u200b now")).encode())
            for action in [["preview"], ["submit", "--expect", "b" * 64, "--confirm", "instinct"]]:
                stdout = io.StringIO()
                with patch.object(bus, "available", return_value=True), \
                        patch.object(bus.subprocess, "run", return_value=bad) as runner, \
                        redirect_stdout(stdout):
                    self.assertEqual(bus.main(prefix + action), 2)
                result = json.loads(stdout.getvalue())
                self.assertEqual(result["reason"], "invalid_packet")
                self.assertIn("wrote no claim and sent nothing", result["next"])
                self.assertIn("--spool", result["next"])
                self.assertIn("4096 UTF-8 bytes", result["next"])
                self.assertEqual(runner.call_count, 1)
                self.assertIn("preview", runner.call_args[0][0])

    def test_invalid_agent_guidance_names_the_accepted_format(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        output = SimpleNamespace(returncode=0, stdout=json.dumps(
            dict(self.row, agent="-agent")).encode())
        info = SimpleNamespace(st_mode=0o100700, st_uid=0)
        stdout = io.StringIO()
        with patch.object(bus.os, "lstat", return_value=info), \
                patch.object(bus.os, "access", return_value=True), \
                patch.object(bus.subprocess, "run", return_value=output) as runner, \
                redirect_stdout(stdout):
            self.assertEqual(bus.main(cmd), 2)
        result = json.loads(stdout.getvalue())
        self.assertEqual(result["reason"], "invalid_packet")
        self.assertIn("agent ID of 1 to 64 ASCII letters, digits, underscores, or hyphens "
                      "starting with a letter or digit", result["next"])
        self.assertIn("wrote no claim and sent nothing", result["next"])
        self.assertEqual(runner.call_count, 1)

    def test_rejected_character_guidance_names_private_use_and_newer_characters(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        info = SimpleNamespace(st_mode=0o100700, st_uid=0)
        for text in ["approve \uf8ff now", "approve \u0378 now"]:
            output = SimpleNamespace(returncode=0, stdout=json.dumps(
                dict(self.row, text=text)).encode())
            stdout = io.StringIO()
            with patch.object(bus.os, "lstat", return_value=info), \
                    patch.object(bus.os, "access", return_value=True), \
                    patch.object(bus.subprocess, "run", return_value=output), \
                    redirect_stdout(stdout):
                self.assertEqual(bus.main(cmd), 2)
            result = json.loads(stdout.getvalue())
            self.assertEqual(result["reason"], "invalid_packet")
            self.assertIn("private-use characters", result["next"])
            self.assertIn("newer than this Python's Unicode data", result["next"])

    def test_blank_body_guidance_mentions_whitespace_only_text(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            cmd = ["--spool", str(engine), "--pool", str(engine), "--expect-pool", "a" * 64,
                   "--id", "task", "--target", "instinct", "preview"]
            data = json.dumps(dict(self.row, text=" \t\r\n")).encode()
            output = SimpleNamespace(returncode=0, stdout=data)
            stdout = io.StringIO()
            with patch.object(bus.subprocess, "run", return_value=output), redirect_stdout(stdout):
                self.assertEqual(bus.main(cmd), 2)
            result = json.loads(stdout.getvalue())
            self.assertEqual(result["reason"], "invalid_packet")
            self.assertIn("neither empty nor whitespace-only", result["next"])

    def test_preview_says_how_to_submit_the_reviewed_message(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            self.args.__dict__.update(action="preview", spool=engine, pool=engine)
            with patch.object(bus.os, "access", return_value=True), \
                    patch.object(bus, "packet", return_value=self.row):
                code, result = bus.bridge(self.args)
        self.assertEqual(code, 0)
        self.assertEqual(result["state"], "preview")
        self.assertIn("submit in place of preview", result["next"])
        self.assertIn("--expect", result["next"])
        self.assertIn("--confirm", result["next"])
        self.assertIn("otherwise do not submit", result["next"])

    def test_engine_refusal_says_nothing_was_sent_and_how_to_see_why(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            prefix = ["--spool", str(engine), "--pool", str(engine), "--expect-pool", "a" * 64,
                      "--id", "task", "--target", "instinct"]
            for action in [["preview"], ["submit", "--expect", "b" * 64, "--confirm", "instinct"]]:
                stdout = io.StringIO()
                with patch.object(bus, "available", return_value=True), \
                        patch.object(bus.subprocess, "run", return_value=SimpleNamespace(
                            returncode=1, stdout=b"PRIVATE")) as runner, redirect_stdout(stdout):
                    self.assertEqual(bus.main(prefix + action), 2)
                result = json.loads(stdout.getvalue())
                self.assertEqual(result["reason"], "local_hold")
                self.assertIn("wrote no claim and sent nothing", result["next"])
                self.assertIn("bus --expect-pool POOL_SHA256 preview --id ID", result["next"])
                self.assertIn("binary given as --spool: SPOOL --pool POOL", result["next"])
                self.assertNotIn("PRIVATE", stdout.getvalue())
                self.assertEqual(runner.call_count, 1)

    def test_engine_refusal_says_what_to_do_next(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        stdout = io.StringIO()
        with patch.object(bus, "bridge", side_effect=bus.Hold("local_hold")), \
                redirect_stdout(stdout):
            self.assertEqual(bus.main(cmd), 2)
        result = json.loads(stdout.getvalue())
        self.assertIn("SPOOL --pool POOL bus status shows a claim for this message, "
                      "do not submit it again", result["next"])
        self.assertIn("fix what the engine reports, then run preview again", result["next"])

    def test_engine_timeout_or_os_error_is_held_as_engine_unavailable(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            prefix = ["--spool", str(engine), "--pool", str(engine), "--expect-pool", "a" * 64,
                      "--id", "task", "--target", "instinct"]
            for action in [["preview"], ["submit", "--expect", "b" * 64, "--confirm", "instinct"]]:
                for err in [subprocess.TimeoutExpired(["PRIVATE"], 10), OSError("PRIVATE")]:
                    stdout = io.StringIO()
                    with patch.object(bus, "available", return_value=True), \
                            patch.object(bus.subprocess, "run", side_effect=err) as runner, \
                            redirect_stdout(stdout):
                        self.assertEqual(bus.main(prefix + action), 2)
                    self.assertEqual(json.loads(stdout.getvalue()), {
                        "state": "held", "reason": "engine_unavailable", "check_local_receipt": True,
                        "next": ("The engine could not be started, was interrupted, or did not answer in time, so this run "
                                 "wrote no claim and sent nothing. Confirm that the trusted spool binary "
                                 "runs, then retry.")})
                    self.assertEqual(runner.call_count, 1)
                    self.assertIn("preview", runner.call_args[0][0])

    def test_interrupted_preview_is_held_as_engine_unavailable(self):
        with patch.object(bus.subprocess, "run", side_effect=KeyboardInterrupt()) as runner:
            with self.assertRaisesRegex(bus.Hold, "engine_unavailable"):
                bus.packet(self.args, "preview")
        self.assertEqual(runner.call_count, 1)
        self.assertIn("preview", runner.call_args[0][0])

    def test_signal_killed_engine_is_held_as_engine_unavailable(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            prefix = ["--spool", str(engine), "--pool", str(engine), "--expect-pool", "a" * 64,
                      "--id", "task", "--target", "instinct"]
            killed = SimpleNamespace(returncode=-9, stdout=b"PRIVATE")
            for action in [["preview"], ["submit", "--expect", "b" * 64, "--confirm", "instinct"]]:
                stdout = io.StringIO()
                with patch.object(bus, "available", return_value=True), \
                        patch.object(bus.subprocess, "run", return_value=killed) as runner, \
                        redirect_stdout(stdout):
                    self.assertEqual(bus.main(prefix + action), 2)
                result = json.loads(stdout.getvalue())
                self.assertEqual(result["state"], "held")
                self.assertEqual(result["reason"], "engine_unavailable")
                self.assertNotIn("PRIVATE", stdout.getvalue())
                self.assertEqual(runner.call_count, 1)
                self.assertIn("preview", runner.call_args[0][0])

    def test_interrupted_engine_guidance_explains_the_failure(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        stdout = io.StringIO()
        with patch.object(bus, "bridge", side_effect=bus.Hold("engine_unavailable")), \
                redirect_stdout(stdout):
            self.assertEqual(bus.main(cmd), 2)
        result = json.loads(stdout.getvalue())
        self.assertEqual(result["reason"], "engine_unavailable")
        self.assertIn("was interrupted", result["next"])
        self.assertIn("wrote no claim and sent nothing", result["next"])
        self.assertIn("then retry", result["next"])

    def test_engine_never_runs_in_the_callers_directory(self):
        output = SimpleNamespace(returncode=0, stdout=json.dumps(self.row).encode())
        for action, reviewed in [("preview", None), ("claim", self.row)]:
            with patch.object(bus.subprocess, "run", return_value=output) as runner:
                self.assertEqual(bus.packet(self.args, action, reviewed), self.row)
            self.assertEqual(runner.call_args[1].get("cwd"), "/")

    def test_claim_rejects_non_int_version_equal_to_one(self):
        for version in (True, 1.0):
            data = json.dumps(dict(self.row, version=version)).encode()
            with patch.object(bus.subprocess, "run", return_value=SimpleNamespace(returncode=0, stdout=data)):
                with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                    bus.packet(self.args, "claim", self.row)

    def test_child_never_inherits_the_parent_environment(self):
        for opts in [{}, {"env": None}]:
            with patch.object(bus.subprocess, "run") as runner:
                bus.run([bus.SHORTCUTS, "list"], **opts)
            self.assertEqual(runner.call_args[1]["env"], {"PATH": "/usr/bin:/bin"})

    def test_child_has_its_own_session_and_process_group(self):
        output = bus.run([bus.sys.executable, "-c",
                          "import os; print(os.getpid(), os.getsid(0), os.getpgrp())"],
                         stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
        self.assertEqual(output.returncode, 0)
        pid, session, group = map(int, output.stdout.split())
        self.assertEqual(session, pid)
        self.assertEqual(group, pid)
        self.assertNotEqual(session, os.getsid(0))

    def test_child_never_inherits_a_permissive_umask(self):
        with patch.object(bus.subprocess, "run") as runner:
            bus.run([bus.SHORTCUTS, "list"])
        self.assertEqual(runner.call_args[1]["umask"], 0o077)

    def test_no_contact_or_shell_targets(self):
        for alias in ["-arg", "user@example.invalid", "+15550000", "1234", "A", "  name",
                      "", "../name", "name;", "a\n", "a/b", "x" * 65]:
            self.args.target = alias
            with self.assertRaisesRegex(bus.Hold, "invalid_scope"):
                bus.bridge(self.args)

    def test_uncertain_shortcut_says_what_happened_and_how_to_recover(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            self.args.__dict__.update(action="submit", confirm="instinct", spool=engine, pool=engine)
            incomplete = SimpleNamespace(returncode=1)
            with patch.object(bus, "available", return_value=True), \
                    patch.object(bus, "packet", return_value=self.row), \
                    patch.object(bus.subprocess, "run", return_value=incomplete):
                code, result = bus.bridge(self.args)
        self.assertEqual(code, 2)
        self.assertEqual(result["state"], "submitted")
        self.assertEqual(result["shortcut"], "uncertain")
        self.assertIn("claim was written", result["next"])
        self.assertIn("may or may not have been sent", result["next"])
        self.assertIn("Do not submit again", result["next"])
        self.assertIn("SPOOL --pool POOL bus status", result["next"])
        self.assertIn("sent after the claim was written", result["next"])
        self.assertNotIn("only if it is absent", result["next"])

    def test_unexpected_error_after_claim_reports_submitted(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            self.args.__dict__.update(action="submit", confirm="instinct", spool=engine, pool=engine)
            with patch.object(bus, "available", return_value=True), \
                    patch.object(bus, "packet", return_value=self.row), \
                    patch.object(bus.subprocess, "run", side_effect=MemoryError):
                self.assertEqual(bus.bridge(self.args), (2, {
                    "state": "submitted", "id": "task", "shortcut": "uncertain",
                    "check_local_receipt": True,
                    "next": ("The claim was written, but the Shortcut did not confirm completion, "
                             "so the message may or may not have been sent. Do not submit again. "
                             "Check the local receipt with SPOOL --pool POOL bus status, then look in Messages for a copy of "
                             "the reviewed text sent after the claim was written; queue it as a new message only if no such copy is present.")}))

    def test_submit_scans_the_body_once_and_still_rejects_a_changed_claim(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            self.args.__dict__.update(action="submit", confirm="instinct", spool=engine, pool=engine)
            for text, state, runs in [(BODY, "submitted", 3), ("changed", "claim_uncertain", 2)]:
                outputs = [SimpleNamespace(returncode=0, stdout=json.dumps(row).encode())
                           for row in (self.row, dict(self.row, text=text), {})]
                with patch.object(bus, "available", return_value=True), \
                        patch.object(bus.subprocess, "run", side_effect=outputs) as runner, \
                        patch.object(bus.re, "search", wraps=bus.re.search) as scan:
                    self.assertEqual(bus.bridge(self.args)[1]["state"], state)
                self.assertEqual(runner.call_count, runs)
                self.assertEqual(scan.call_count, 1)

    def test_interrupted_claim_says_nothing_was_sent_and_how_to_recover(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            self.args.__dict__.update(action="submit", confirm="instinct", spool=engine, pool=engine)

            def claim_timeout(args, action, reviewed=None):
                if action == "claim":
                    raise subprocess.TimeoutExpired(["spool"], 10)
                return self.row

            with patch.object(bus, "available", return_value=True), \
                    patch.object(bus, "packet", side_effect=claim_timeout):
                code, result = bus.bridge(self.args)
        self.assertEqual(code, 2)
        self.assertEqual(result["state"], "claim_uncertain")
        self.assertIn("nothing was sent", result["next"])
        self.assertIn("claim may have been written", result["next"])
        self.assertIn("Check the local receipt", result["next"])
        self.assertIn("queue it as a new message regardless of identical copies", result["next"])
        self.assertNotIn("only if", result["next"])

    def test_lost_claim_requeues_even_when_another_action_sent_identical_text(self):
        self.args.__dict__.update(action="submit", confirm="instinct",
                                  spool=Path("/trusted/spool"), pool=Path("/trusted/pool.json"))
        info = SimpleNamespace(st_mode=0o100700, st_uid=0)
        with patch.object(bus.os, "lstat", return_value=info), \
                patch.object(bus.os, "access", return_value=True), \
                patch.object(bus, "available", return_value=True), \
                patch.object(bus, "packet", side_effect=[self.row, subprocess.TimeoutExpired(["spool"], 10)]), \
                patch.object(bus.subprocess, "run") as runner:
            code, result = bus.bridge(self.args)
        self.assertEqual(code, 2)
        self.assertEqual(result["state"], "claim_uncertain")
        runner.assert_not_called()
        self.assertIn("queue it as a new message regardless of identical copies in Messages", result["next"])
        self.assertIn("this run did not invoke the Shortcut", result["next"])
        self.assertNotIn("only if no such copy is present", result["next"])

    def test_oversized_body_is_rejected_without_scanning_it(self):
        data = json.dumps(dict(self.row, text="a" * 30000)).encode()
        with patch.object(bus.subprocess, "run", return_value=SimpleNamespace(returncode=0, stdout=data)), \
                patch.object(bus.re, "search", wraps=bus.re.search) as scan:
            with self.assertRaisesRegex(bus.Hold, "invalid_packet"):
                bus.packet(self.args, "preview")
        self.assertEqual(scan.call_count, 0)

    def test_missing_shortcut_is_held_before_any_claim(self):
        name = b"Spool iMessage - instinct"
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            cmd = ["--spool", str(engine), "--pool", str(engine), "--expect-pool", "a" * 64,
                   "--id", "task", "--target", "instinct", "submit", "--expect", "b" * 64,
                   "--confirm", "instinct"]
            for code, names, found in [(0, b"Other\n", False), (0, name + b"2\n", False),
                                       (0, name + b"\n" + name + b"\n", False),
                                       (1, name + b"\n", False), (0, b"Other\n" + name + b"\n", True)]:
                calls = []

                def fake(argv, **opts):
                    calls.append(argv)
                    if argv == [bus.SHORTCUTS, "list"]:
                        return SimpleNamespace(returncode=code, stdout=names)
                    return SimpleNamespace(returncode=0, stdout=json.dumps(self.row).encode())

                stdout = io.StringIO()
                with patch.object(bus.sys, "platform", "darwin"), \
                        patch.object(bus.os, "access", return_value=True), \
                        patch.object(bus.subprocess, "run", side_effect=fake), redirect_stdout(stdout):
                    self.assertEqual(bus.main(cmd), 0 if found else 2)
                result = json.loads(stdout.getvalue())
                if found:
                    self.assertEqual(result["shortcut"], "completed")
                    self.assertEqual(calls[-1], [bus.SHORTCUTS, "run", name.decode()])
                else:
                    self.assertEqual(result["reason"], "shortcuts_unavailable")
                    self.assertIn("exactly one line", result["next"])
                    self.assertIn("preview", calls[0])
                    self.assertEqual(calls[1:], [[bus.SHORTCUTS, "list"]])

    def test_available_does_not_check_access_before_listing_shortcuts(self):
        name = "Spool iMessage - instinct"
        listed = SimpleNamespace(returncode=0, stdout=name.encode("utf-8") + b"\n")
        with patch.object(bus.sys, "platform", "darwin"), \
                patch.object(bus.os, "access", return_value=True) as access, \
                patch.object(bus.subprocess, "run", return_value=listed):
            self.assertTrue(bus.available(name))
        self.assertEqual(access.call_count, 0)

    def test_ascii_shortcut_lists_skip_utf8_decoder_construction(self):
        name = "Spool iMessage - instinct"
        for count in (1, 20000):
            names = b"Other shortcut\n" * count + name.encode() + b"\n"
            listed = SimpleNamespace(returncode=0, stdout=names)
            with patch.object(bus.sys, "platform", "darwin"), \
                    patch.object(bus.subprocess, "run", return_value=listed), \
                    patch.object(bus.codecs, "getincrementaldecoder",
                                 wraps=bus.codecs.getincrementaldecoder) as decoder:
                self.assertTrue(bus.available(name))
            self.assertEqual(decoder.call_count, 0)

    def test_large_unicode_shortcut_list_uses_fewer_decoder_calls(self):
        name = "Spool iMessage - instinct"
        names = "é".encode() * 500000 + b"\n" + name.encode() + b"\n"
        factory = bus.codecs.getincrementaldecoder("utf-8")
        for suffix, expected in [(b"", True), (b"\xc3", False)]:
            decoder = factory()
            calls = []

            def decode(data, final=False):
                calls.append(len(data))
                return decoder.decode(data, final=final)

            listed = SimpleNamespace(returncode=0, stdout=names + suffix)
            with patch.object(bus.sys, "platform", "darwin"), \
                    patch.object(bus.subprocess, "run", return_value=listed), \
                    patch.object(bus.codecs, "getincrementaldecoder",
                                 return_value=lambda: SimpleNamespace(decode=decode)):
                self.assertEqual(bus.available(name), expected)
            self.assertEqual(len(calls), 2)
            self.assertEqual(sum(calls), len(names + suffix))

    def test_unicode_shortcut_list_validation_decodes_the_list_once(self):
        name = "Spool iMessage - instinct"
        names = "é".encode() * 20000 + b"\n" + name.encode() + b"\n"
        decoder = bus.codecs.getincrementaldecoder("utf-8")()
        calls = []

        def decode(data, final=False):
            calls.append(len(data))
            return decoder.decode(data, final=final)

        listed = SimpleNamespace(returncode=0, stdout=names)
        with patch.object(bus.sys, "platform", "darwin"), \
                patch.object(bus.subprocess, "run", return_value=listed), \
                patch.object(bus.codecs, "getincrementaldecoder",
                             return_value=lambda: SimpleNamespace(decode=decode)):
            self.assertTrue(bus.available(name))
        self.assertEqual(calls, [len(names), 0])

    def test_non_ascii_shortcut_list_validation_copies_no_bytes(self):
        class Counted(bytes):
            def __getitem__(self, key):
                value = super().__getitem__(key)
                if isinstance(key, slice):
                    self.calls.append(len(value))
                return value

        name = "Spool iMessage - instinct"
        names = Counted("é".encode() * 500000 + b"\n" + name.encode() + b"\n")
        names.calls = []
        listed = SimpleNamespace(returncode=0, stdout=names)
        with patch.object(bus.sys, "platform", "darwin"), \
                patch.object(bus.subprocess, "run", return_value=listed):
            self.assertTrue(bus.available(name))
        self.assertEqual(sum(names.calls), 0)

    def test_unmatched_shortcut_list_is_not_decoded(self):
        name = "Spool iMessage - instinct"
        other = "é\n".encode() * 20000
        for names in [other, other + (name.encode() + b"\n") * 2]:
            listed = SimpleNamespace(returncode=0, stdout=names)
            with patch.object(bus.sys, "platform", "darwin"), \
                    patch.object(bus.subprocess, "run", return_value=listed), \
                    patch.object(bus.codecs, "getincrementaldecoder",
                                 wraps=bus.codecs.getincrementaldecoder) as decoder:
                self.assertFalse(bus.available(name))
            self.assertEqual(decoder.call_count, 0)

    def test_shortcut_list_requires_complete_utf8(self):
        name = "Spool iMessage - instinct"
        needle = name.encode() + b"\n"
        for names, expected in [(b"\xff\n" + needle, False),
                                (needle + b"\xc3", False),
                                (b"x" * 1023 + "é\n".encode() + needle, True)]:
            listed = SimpleNamespace(returncode=0, stdout=names)
            with patch.object(bus.sys, "platform", "darwin"), \
                    patch.object(bus.subprocess, "run", return_value=listed):
                self.assertEqual(bus.available(name), expected)

    def test_null_bytes_in_shortcut_list_are_rejected(self):
        name = "Spool iMessage - instinct"
        for names in [b"Other\x00hidden\n" + name.encode() + b"\n",
                      name.encode() + b"\nOther\x00hidden\n"]:
            listed = SimpleNamespace(returncode=0, stdout=names)
            with patch.object(bus.sys, "platform", "darwin"), \
                    patch.object(bus.subprocess, "run", return_value=listed):
                self.assertFalse(bus.available(name))

    def test_unmatched_shortcut_list_is_not_scanned_for_null_bytes(self):
        scanned = []

        class Counted(bytes):
            def __contains__(self, item):
                scanned.append(len(self))
                return super().__contains__(item)

        name = "Spool iMessage - instinct"
        needle = name.encode() + b"\n"
        other = b"Other shortcut\n" * 20000
        for names, expected in [(other, False), (other + needle * 2, False), (other + needle, True)]:
            scanned.clear()
            listed = SimpleNamespace(returncode=0, stdout=Counted(names))
            with patch.object(bus.sys, "platform", "darwin"), \
                    patch.object(bus.subprocess, "run", return_value=listed):
                self.assertEqual(bus.available(name), expected)
            self.assertEqual(sum(scanned), len(names) if expected else 0)

    def test_oversized_shortcut_list_is_not_matched(self):
        name = "Spool iMessage - instinct"
        names = b"x" * (1024 * 1024) + b"\n" + name.encode("utf-8") + b"\n"
        listed = SimpleNamespace(returncode=0, stdout=names)
        with patch.object(bus.sys, "platform", "darwin"), \
                patch.object(bus.os, "access", return_value=True), \
                patch.object(bus.subprocess, "run", return_value=listed):
            self.assertFalse(bus.available(name))

    def test_unusable_shortcut_list_skips_pattern_compilation(self):
        name = "Spool iMessage - instinct"
        oversized = b"x" * (1024 * 1024 + 1)
        for listed in [SimpleNamespace(returncode=1, stdout=name.encode("utf-8") + b"\n"),
                       SimpleNamespace(returncode=0, stdout=oversized)]:
            with patch.object(bus.sys, "platform", "darwin"), \
                    patch.object(bus.os, "access", return_value=True), \
                    patch.object(bus.subprocess, "run", return_value=listed), \
                    patch.object(bus.re, "compile", wraps=bus.re.compile) as compiled:
                self.assertFalse(bus.available(name))
            self.assertEqual(compiled.call_count, 0)

    def test_available_scans_large_shortcut_list_without_splitting_every_line(self):
        name = "Spool iMessage - instinct"
        needle = name.encode("utf-8")
        names = (b"Other shortcut entry 0000\n" * 20000
                 + b"Prefix " + needle + b"\r\n"
                 + needle + b"2\r"
                 + needle + b"\r\n")
        listed = SimpleNamespace(returncode=0, stdout=names)
        with patch.object(bus.sys, "platform", "darwin"), \
                patch.object(bus.os, "access", return_value=True), \
                patch.object(bus.subprocess, "run", return_value=listed):
            if not tracemalloc.is_tracing():
                tracemalloc.start()
                self.addCleanup(tracemalloc.stop)
            before, _ = tracemalloc.get_traced_memory()
            tracemalloc.reset_peak()
            self.assertTrue(bus.available(name))
            _, peak = tracemalloc.get_traced_memory()
        self.assertLess(peak - before, 16 * 1024)

    def test_available_does_not_restart_the_search_for_every_near_match(self):
        class Counted(bytes):
            def find(self, *args):
                self.calls += 1
                return super().find(*args)

        name = "Spool iMessage - instinct"
        needle = name.encode("utf-8")
        names = Counted((needle + b"2\n") * 1000 + needle)
        names.calls = 0
        listed = SimpleNamespace(returncode=0, stdout=names)
        with patch.object(bus.sys, "platform", "darwin"), \
                patch.object(bus.os, "access", return_value=True), \
                patch.object(bus.subprocess, "run", return_value=listed), \
                patch.object(bus.re, "search", wraps=bus.re.search) as search, \
                patch.object(bus.re, "_compile", wraps=bus.re._compile) as compiled:
            self.assertTrue(bus.available(name))
        self.assertEqual(names.calls + search.call_count, 0)
        self.assertEqual(compiled.call_count, 1)

    def test_shortcut_list_timeout_or_os_error_is_held_as_shortcuts_unavailable(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            cmd = ["--spool", str(engine), "--pool", str(engine), "--expect-pool", "a" * 64,
                   "--id", "task", "--target", "instinct", "submit", "--expect", "b" * 64,
                   "--confirm", "instinct"]
            preview = SimpleNamespace(returncode=0, stdout=json.dumps(self.row).encode())
            for err in [subprocess.TimeoutExpired([bus.SHORTCUTS, "list"], 10), OSError("gone"),
                        KeyboardInterrupt()]:
                stdout = io.StringIO()
                with patch.object(bus.sys, "platform", "darwin"), \
                        patch.object(bus.os, "access", return_value=True), \
                        patch.object(bus.subprocess, "run", side_effect=[preview, err]) as runner, \
                        redirect_stdout(stdout):
                    self.assertEqual(bus.main(cmd), 2)
                self.assertEqual(json.loads(stdout.getvalue()), {
                    "state": "held", "reason": "shortcuts_unavailable", "check_local_receipt": True,
                    "next": ("The Shortcut could not be verified before claiming, so no claim was "
                             "written and nothing was sent. This bridge requires macOS. Confirm "
                             "that /usr/bin/shortcuts list completes and prints exactly one line "
                             "equal to 'Spool iMessage - instinct'; create or rename one if needed, "
                             "remove or rename any duplicates, keep the whole list valid UTF-8 of at most "
                             "1 MiB with no null bytes, then submit again.")})
                self.assertEqual(runner.call_count, 2)
                self.assertIn("preview", runner.call_args_list[0][0][0])
                self.assertEqual(runner.call_args_list[1][0][0], [bus.SHORTCUTS, "list"])

    def test_refused_shortcut_list_guidance_names_its_limits(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "submit",
               "--expect", "b" * 64, "--confirm", "instinct"]
        preview = SimpleNamespace(returncode=0, stdout=json.dumps(self.row).encode())
        info = SimpleNamespace(st_mode=0o100700, st_uid=0)
        line = b"Spool iMessage - instinct\n"
        for names in [line + b"\x00", line + b"\xff", line + b"x" * (1024 * 1024)]:
            listed = SimpleNamespace(returncode=0, stdout=names)
            stdout = io.StringIO()
            with patch.object(bus.sys, "platform", "darwin"), \
                    patch.object(bus.os, "lstat", return_value=info), \
                    patch.object(bus.os, "access", return_value=True), \
                    patch.object(bus.subprocess, "run", side_effect=[preview, listed]), \
                    redirect_stdout(stdout):
                self.assertEqual(bus.main(cmd), 2)
            result = json.loads(stdout.getvalue())
            self.assertEqual(result["reason"], "shortcuts_unavailable")
            self.assertIn("valid UTF-8 of at most 1 MiB with no null bytes", result["next"])

    def test_refused_or_changed_message_never_lists_shortcuts(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            cmd = ["--spool", str(engine), "--pool", str(engine), "--expect-pool", "a" * 64,
                   "--id", "task", "--target", "instinct", "submit", "--expect", "b" * 64,
                   "--confirm", "instinct"]
            for code, digest, reason in [(1, "b" * 64, "local_hold"), (0, "c" * 64, "preview_changed")]:
                calls = []

                def fake(argv, **opts):
                    calls.append(argv)
                    if argv == [bus.SHORTCUTS, "list"]:
                        return SimpleNamespace(returncode=0, stdout=b"Spool iMessage - instinct\n")
                    return SimpleNamespace(returncode=code, stdout=json.dumps(
                        dict(self.row, expect=digest)).encode())

                for _ in range(3):
                    stdout = io.StringIO()
                    with patch.object(bus.sys, "platform", "darwin"), \
                            patch.object(bus.os, "access", return_value=True), \
                            patch.object(bus.subprocess, "run", side_effect=fake), redirect_stdout(stdout):
                        self.assertEqual(bus.main(cmd), 2)
                    self.assertEqual(json.loads(stdout.getvalue())["reason"], reason)
                self.assertEqual(calls.count([bus.SHORTCUTS, "list"]), 0)
                self.assertEqual(len(calls), 3)
                self.assertTrue(all("preview" in argv for argv in calls))

    def test_unconfirmed_review_says_nothing_was_sent_and_how_to_submit(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            cmd = ["--spool", str(engine), "--pool", str(engine), "--expect-pool", "a" * 64,
                   "--id", "task", "--target", "instinct", "submit", "--expect", "b" * 64,
                   "--confirm", "other"]
            stdout = io.StringIO()
            with patch.object(bus.subprocess, "run") as runner, redirect_stdout(stdout):
                self.assertEqual(bus.main(cmd), 2)
            result = json.loads(stdout.getvalue())
            self.assertEqual(result["reason"], "review_required")
            self.assertIn("wrote no claim and sent nothing", result["next"])
            self.assertIn("--expect", result["next"])
            self.assertIn("--confirm", result["next"])
            runner.assert_not_called()

    def test_review_guidance_places_confirmation_after_submit(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "submit",
               "--expect", "b" * 64, "--confirm", "other"]
        stdout = io.StringIO()
        with patch.object(bus, "bridge", side_effect=bus.Hold("review_required")), \
                redirect_stdout(stdout):
            self.assertEqual(bus.main(cmd), 2)
        result = json.loads(stdout.getvalue())
        self.assertEqual(result["reason"], "review_required")
        self.assertIn("pass its expect digest as --expect", result["next"])
        self.assertIn("and its target as --confirm after submit", result["next"])

    def test_changed_preview_says_nothing_was_sent_and_how_to_retry(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            cmd = ["--spool", str(engine), "--pool", str(engine), "--expect-pool", "a" * 64,
                   "--id", "task", "--target", "instinct", "submit", "--expect", "b" * 64,
                   "--confirm", "instinct"]
            changed = SimpleNamespace(returncode=0, stdout=json.dumps(
                dict(self.row, expect="c" * 64)).encode())
            stdout = io.StringIO()
            with patch.object(bus, "available", return_value=True), \
                    patch.object(bus.subprocess, "run", return_value=changed) as runner, \
                    redirect_stdout(stdout):
                self.assertEqual(bus.main(cmd), 2)
            result = json.loads(stdout.getvalue())
            self.assertEqual(result["reason"], "preview_changed")
            self.assertIn("wrote no claim and sent nothing", result["next"])
            self.assertIn("preview", result["next"])
            self.assertIn("new expect digest", result["next"])
            self.assertEqual(runner.call_count, 1)
            self.assertIn("preview", runner.call_args[0][0])

    def test_changed_preview_guidance_places_expect_after_submit(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "submit",
               "--expect", "b" * 64, "--confirm", "instinct"]
        stdout = io.StringIO()
        with patch.object(bus, "bridge", side_effect=bus.Hold("preview_changed")), \
                redirect_stdout(stdout):
            self.assertEqual(bus.main(cmd), 2)
        result = json.loads(stdout.getvalue())
        self.assertEqual(result["reason"], "preview_changed")
        self.assertIn("review the current message", result["next"])
        self.assertIn("new expect digest as --expect after submit", result["next"])

    def test_changed_route_says_nothing_was_sent_and_how_to_retry(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            prefix = ["--spool", str(engine), "--pool", str(engine), "--expect-pool", "a" * 64,
                      "--id", "task", "--target", "instinct"]
            changed = SimpleNamespace(returncode=0, stdout=json.dumps(
                dict(self.row, target="other")).encode())
            for action in [["preview"], ["submit", "--expect", "b" * 64, "--confirm", "instinct"]]:
                stdout = io.StringIO()
                with patch.object(bus, "available", return_value=True), \
                        patch.object(bus.subprocess, "run", return_value=changed) as runner, \
                        redirect_stdout(stdout):
                    self.assertEqual(bus.main(prefix + action), 2)
                result = json.loads(stdout.getvalue())
                self.assertEqual(result["reason"], "route_changed")
                self.assertIn("wrote no claim and sent nothing", result["next"])
                self.assertIn("--target", result["next"])
                self.assertNotIn("PRIVATE", stdout.getvalue())
                self.assertEqual(runner.call_count, 1)
                self.assertIn("preview", runner.call_args[0][0])

    def test_inaccessible_paths_are_held_before_the_engine_runs(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            cmd = ["--spool", str(engine), "--pool", str(engine), "--expect-pool", "a" * 64,
                   "--id", "task", "--target", "instinct", "preview"]
            stdout = io.StringIO()
            with patch.object(bus.os, "lstat", side_effect=OSError("PRIVATE")), \
                    patch.object(bus.subprocess, "run") as runner, redirect_stdout(stdout):
                self.assertEqual(bus.main(cmd), 2)
            result = json.loads(stdout.getvalue())
            self.assertEqual(result["reason"], "invalid_paths")
            self.assertIn("wrote no claim and sent nothing", result["next"])
            self.assertNotIn("PRIVATE", stdout.getvalue())
            runner.assert_not_called()

    def test_rejected_path_syntax_explains_how_to_fix_it(self):
        for spool in ["/trusted/../spool", "//trusted/spool"]:
            cmd = ["--spool", spool, "--pool", "/trusted/pool.json", "--expect-pool",
                   "a" * 64, "--id", "task", "--target", "instinct", "preview"]
            stdout = io.StringIO()
            with patch.object(bus.os, "lstat") as listed, \
                    patch.object(bus.subprocess, "run") as runner, redirect_stdout(stdout):
                self.assertEqual(bus.main(cmd), 2)
            result = json.loads(stdout.getvalue())
            self.assertEqual(result["reason"], "invalid_paths")
            self.assertIn("single leading slash and no '..' components", result["next"])
            self.assertIn("wrote no claim and sent nothing", result["next"])
            listed.assert_not_called()
            runner.assert_not_called()

    def test_null_byte_paths_are_held_as_invalid_paths(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            for spool, pool in [(f"{engine}\x00", str(engine)), (str(engine), f"{engine}\x00")]:
                cmd = ["--spool", spool, "--pool", pool, "--expect-pool", "a" * 64,
                       "--id", "task", "--target", "instinct", "preview"]
                stdout = io.StringIO()
                with patch.object(bus.subprocess, "run") as runner, redirect_stdout(stdout):
                    self.assertEqual(bus.main(cmd), 2)
                result = json.loads(stdout.getvalue())
                self.assertEqual(result["state"], "held")
                self.assertEqual(result["reason"], "invalid_paths")
                self.assertIn("wrote no claim and sent nothing", result["next"])
                runner.assert_not_called()

    def test_each_path_is_inspected_once_before_the_engine_runs(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            pool = Path(root) / "pool.json"
            engine.touch(mode=0o700)
            pool.touch()
            self.args.__dict__.update(action="preview", spool=engine, pool=pool)
            with patch.object(bus.os, "stat", wraps=bus.os.stat) as stated, \
                    patch.object(bus.os, "lstat", wraps=bus.os.lstat) as listed, \
                    patch.object(bus, "packet", return_value=self.row):
                self.assertEqual(bus.bridge(self.args)[0], 0)
            self.assertEqual(stated.call_count + listed.call_count, 3)

    def test_shared_parent_directory_is_read_once(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            pool = Path(root) / "pool.json"
            engine.touch(mode=0o700)
            pool.touch(mode=0o600)
            self.args.__dict__.update(action="preview", spool=engine, pool=pool)
            with patch.object(bus.os, "readlink", wraps=bus.os.readlink) as linked, \
                    patch.object(bus, "packet", return_value=self.row):
                self.assertEqual(bus.bridge(self.args)[0], 0)
            self.assertEqual(linked.call_count, 1)

    def test_each_path_type_is_checked_once(self):
        self.args.__dict__.update(action="preview", spool=Path("/trusted/spool"),
                                  pool=Path("/trusted/pool.json"))
        for uid in (0, 1234):
            info = SimpleNamespace(st_mode=0o100700, st_uid=uid)
            with patch.object(bus.os, "lstat", return_value=info), \
                    patch.object(bus.os, "geteuid", return_value=1234), \
                    patch.object(bus.os, "access", return_value=True), \
                    patch.object(bus.stat, "S_ISREG", wraps=bus.stat.S_ISREG) as checked, \
                    patch.object(bus, "packet", return_value=self.row):
                self.assertEqual(bus.bridge(self.args)[0], 0)
            self.assertEqual(checked.call_count, 2)

    def test_root_owned_paths_skip_effective_user_lookup(self):
        self.args.__dict__.update(action="preview", spool=Path("/trusted/spool"),
                                  pool=Path("/trusted/pool.json"))
        info = SimpleNamespace(st_mode=0o100700, st_uid=0)
        with patch.object(bus.os, "lstat", return_value=info), \
                patch.object(bus.os, "geteuid", wraps=bus.os.geteuid) as geteuid, \
                patch.object(bus.os, "access", return_value=True), \
                patch.object(bus, "packet", return_value=self.row):
            self.assertEqual(bus.bridge(self.args)[0], 0)
        self.assertEqual(geteuid.call_count, 0)

    def test_user_lookup_errors_and_writable_files_are_invalid_paths(self):
        self.args.__dict__.update(action="preview", spool=Path("/trusted/spool"),
                                  pool=Path("/trusted/pool.json"))
        info = SimpleNamespace(st_mode=0o100700, st_uid=1234)
        with patch.object(bus.os, "lstat", return_value=info), \
                patch.object(bus.os, "geteuid", side_effect=OSError("PRIVATE")) as geteuid:
            with self.assertRaisesRegex(bus.Hold, "invalid_paths"):
                bus.bridge(self.args)
        self.assertEqual(geteuid.call_count, 1)

        info = SimpleNamespace(st_mode=0o100620, st_uid=1234)
        with patch.object(bus.os, "lstat", return_value=info), \
                patch.object(bus.os, "geteuid", return_value=1234) as geteuid:
            with self.assertRaisesRegex(bus.Hold, "invalid_paths"):
                bus.bridge(self.args)
        self.assertEqual(geteuid.call_count, 1)

    def test_operator_owned_paths_share_one_effective_user_lookup(self):
        self.args.__dict__.update(action="preview", spool=Path("/trusted/spool"),
                                  pool=Path("/trusted/pool.json"))
        info = SimpleNamespace(st_mode=0o100700, st_uid=1234)
        with patch.object(bus.os, "lstat", return_value=info), \
                patch.object(bus.os, "geteuid", return_value=1234) as geteuid, \
                patch.object(bus.os, "access", return_value=True), \
                patch.object(bus, "packet", return_value=self.row):
            self.assertEqual(bus.bridge(self.args)[0], 0)
        self.assertEqual(geteuid.call_count, 1)

    def test_relative_paths_are_rejected_without_lstat(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            for spool, pool, expected_calls in [(Path("spool"), engine, 0),
                                                (engine, Path("pool.json"), 2)]:
                self.args.__dict__.update(action="preview", spool=spool, pool=pool)
                with patch.object(bus.os, "lstat", wraps=bus.os.lstat) as listed:
                    with self.assertRaisesRegex(bus.Hold, "invalid_paths"):
                        bus.bridge(self.args)
                self.assertEqual(listed.call_count, expected_calls)

    def test_parent_traversal_paths_are_rejected_without_lstat(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            sub = Path(root) / "sub"
            sub.mkdir()
            traversal = sub / ".." / "spool"
            for spool, pool, expected_calls in [(traversal, engine, 0),
                                                (engine, traversal, 2)]:
                self.args.__dict__.update(action="preview", spool=spool, pool=pool)
                with patch.object(bus.os, "lstat", wraps=bus.os.lstat) as listed, \
                        patch.object(bus, "packet", return_value=self.row):
                    with self.assertRaisesRegex(bus.Hold, "invalid_paths"):
                        bus.bridge(self.args)
                self.assertEqual(listed.call_count, expected_calls)

    def test_double_slash_paths_are_rejected_without_lstat(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            double = Path("/" + str(engine))
            for spool, pool, expected_calls in [(double, engine, 0),
                                                (engine, double, 2)]:
                self.args.__dict__.update(action="preview", spool=spool, pool=pool)
                with patch.object(bus.os, "lstat", wraps=bus.os.lstat) as listed, \
                        patch.object(bus, "packet", return_value=self.row):
                    with self.assertRaisesRegex(bus.Hold, "invalid_paths"):
                        bus.bridge(self.args)
                self.assertEqual(listed.call_count, expected_calls)

    def test_foreign_owned_trusted_files_are_held_before_the_engine_runs(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            pool = Path(root) / "pool.json"
            engine.touch(mode=0o700)
            pool.touch()
            real_lstat = os.lstat
            foreign_uid = os.geteuid() + 1
            cmd = ["--spool", str(engine), "--pool", str(pool), "--expect-pool", "a" * 64,
                   "--id", "task", "--target", "instinct", "preview"]
            for foreign in (engine, pool):
                def foreign_owner(path, foreign=foreign):
                    fields = list(real_lstat(path))
                    if Path(path) == foreign:
                        fields[4] = foreign_uid
                    return os.stat_result(fields)

                stdout = io.StringIO()
                with patch.object(bus.os, "lstat", side_effect=foreign_owner), \
                        patch.object(bus.subprocess, "run") as runner, redirect_stdout(stdout):
                    self.assertEqual(bus.main(cmd), 2)
                result = json.loads(stdout.getvalue())
                self.assertEqual(result["reason"], "invalid_paths")
                self.assertIn("owned by the operator or root", result["next"])
                self.assertIn("ensure they are owned by the operator or root", result["next"])
                runner.assert_not_called()

    def test_invalid_paths_says_nothing_was_sent_and_how_to_fix_paths(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            link = Path(root) / "link"
            link.symlink_to(engine)
            for spool, pool in [(Path("spool"), engine), (link, engine), (engine, link)]:
                cmd = ["--spool", str(spool), "--pool", str(pool), "--expect-pool", "a" * 64,
                       "--id", "task", "--target", "instinct", "preview"]
                stdout = io.StringIO()
                with patch.object(bus.subprocess, "run") as runner, redirect_stdout(stdout):
                    self.assertEqual(bus.main(cmd), 2)
                result = json.loads(stdout.getvalue())
                self.assertEqual(result["reason"], "invalid_paths")
                self.assertIn("wrote no claim and sent nothing", result["next"])
                self.assertIn("not symlinks", result["next"])
                self.assertIn("Resolve both paths", result["next"])
                runner.assert_not_called()

    def test_world_writable_trusted_files_are_held_before_the_engine_runs(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            pool = Path(root) / "pool.json"
            engine.touch(mode=0o700)
            pool.touch()
            cmd = ["--spool", str(engine), "--pool", str(pool), "--expect-pool", "a" * 64,
                   "--id", "task", "--target", "instinct", "preview"]
            for changed, mode in [(engine, 0o770), (pool, 0o660), (engine, 0o777), (pool, 0o666)]:
                engine.chmod(0o700)
                pool.chmod(0o600)
                changed.chmod(mode)
                stdout = io.StringIO()
                with patch.object(bus.subprocess, "run") as runner, redirect_stdout(stdout):
                    self.assertEqual(bus.main(cmd), 2)
                result = json.loads(stdout.getvalue())
                self.assertEqual(result["reason"], "invalid_paths")
                self.assertIn("not writable by the group or others", result["next"])
                self.assertIn("remove write permission for the group and others", result["next"])
                runner.assert_not_called()

    def test_writable_parent_directory_is_held_before_the_engine_runs(self):
        with tempfile.TemporaryDirectory() as root:
            directory = Path(root) / "trusted"
            directory.mkdir(mode=0o700)
            directory.chmod(0o777)
            engine = directory / "spool"
            pool = directory / "pool.json"
            engine.touch(mode=0o700)
            pool.touch(mode=0o600)
            self.args.__dict__.update(action="preview", spool=engine, pool=pool)
            with patch.object(bus, "packet", return_value=self.row) as packet:
                with self.assertRaisesRegex(bus.Hold, "invalid_paths"):
                    bus.bridge(self.args)
            packet.assert_not_called()

    def test_symlinked_parent_is_held_before_the_engine_runs(self):
        with tempfile.TemporaryDirectory() as root:
            directory = Path(root) / "trusted"
            directory.mkdir(mode=0o700)
            engine = directory / "spool"
            pool = directory / "pool.json"
            engine.touch(mode=0o700)
            pool.touch(mode=0o600)
            link = Path(root) / "link"
            link.symlink_to(directory, target_is_directory=True)
            for spool, source in [(link / "spool", pool), (engine, link / "pool.json")]:
                self.args.__dict__.update(action="preview", spool=spool, pool=source)
                with patch.object(bus.subprocess, "run") as runner:
                    with self.assertRaisesRegex(bus.Hold, "invalid_paths"):
                        bus.bridge(self.args)
                runner.assert_not_called()

    def test_privileged_engine_is_held_before_any_subprocess_runs(self):
        self.args.__dict__.update(action="preview", spool=Path("/trusted/spool"),
                                  pool=Path("/trusted/pool.json"))
        for bit in (bus.stat.S_ISUID, bus.stat.S_ISGID):
            info = SimpleNamespace(st_mode=0o100700 | bit, st_uid=0)
            with patch.object(bus.os, "lstat", return_value=info), \
                    patch.object(bus.os, "access", return_value=True), \
                    patch.object(bus.subprocess, "run") as runner:
                with self.assertRaisesRegex(bus.Hold, "invalid_engine"):
                    bus.bridge(self.args)
                runner.assert_not_called()

    def test_invalid_engine_says_nothing_was_sent_and_how_to_fix_it(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "not-spool"
            engine.touch(mode=0o700)
            cmd = ["--spool", str(engine), "--pool", str(engine), "--expect-pool", "a" * 64,
                   "--id", "task", "--target", "instinct", "preview"]
            stdout = io.StringIO()
            with patch.object(bus.subprocess, "run") as runner, redirect_stdout(stdout):
                self.assertEqual(bus.main(cmd), 2)
            result = json.loads(stdout.getvalue())
            self.assertEqual(result["reason"], "invalid_engine")
            self.assertIn("wrote no claim and sent nothing", result["next"])
            self.assertIn("trusted executable file named 'spool'", result["next"])
            self.assertIn("make it executable", result["next"])
            runner.assert_not_called()

    def test_invalid_scope_says_nothing_was_sent_and_how_to_fix_it(self):
        for scope in [
            ["--expect-pool", "not-a-digest", "--id", "task", "--target", "instinct"],
            ["--expect-pool", "a" * 64, "--id", "_bad", "--target", "instinct"],
            ["--expect-pool", "a" * 64, "--id", "task", "--target", "user@example.invalid"],
        ]:
            cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", *scope, "preview"]
            stdout = io.StringIO()
            with patch.object(bus.subprocess, "run") as runner, redirect_stdout(stdout):
                self.assertEqual(bus.main(cmd), 2)
            result = json.loads(stdout.getvalue())
            self.assertEqual(result["reason"], "invalid_scope")
            self.assertIn("wrote no claim and sent nothing", result["next"])
            self.assertIn("64-character lowercase hex pool_sha256", result["next"])
            self.assertIn("lowercase local alias", result["next"])
            self.assertIn("message ID of 1 to 64 ASCII letters, digits, underscores, or hyphens starting with a letter or digit", result["next"])
            self.assertIn("local alias of 1 to 64 ASCII letters, digits, underscores, or hyphens starting with a letter", result["next"])
            runner.assert_not_called()

    def test_interrupted_output_still_reports_the_outcome(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        result = {"state": "submitted", "text": "PRIVATE"}
        original_print = print
        calls = []

        def interrupted(*args, **kwargs):
            calls.append(args)
            if len(calls) == 1:
                raise KeyboardInterrupt()
            return original_print(*args, **kwargs)

        stdout = io.StringIO()
        with redirect_stdout(stdout), redirect_stderr(io.StringIO()) as errors, \
                patch.object(bus, "bridge", return_value=(0, result)), \
                patch.object(bus, "print", interrupted, create=True):
            try:
                self.assertEqual(bus.main(cmd), 2)
            except KeyboardInterrupt:
                self.fail("interrupted output was not reported")
            self.assertTrue(stdout.closed)
        self.assertIn("state: submitted", errors.getvalue())
        self.assertIn("Check the local receipt", errors.getvalue())
        self.assertNotIn("PRIVATE", errors.getvalue())

    def test_interrupted_recovery_output_still_returns_an_exit_status(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        stdout, stderr = io.StringIO(), io.StringIO()
        with redirect_stdout(stdout), redirect_stderr(stderr), \
                patch.object(bus, "bridge", return_value=(0, {"state": "submitted"})), \
                patch.object(bus, "print", side_effect=[OSError(), KeyboardInterrupt()],
                             create=True) as output:
            self.assertEqual(bus.main(cmd), 2)
        self.assertEqual(output.call_count, 2)
        self.assertTrue(stdout.closed)
        self.assertTrue(stderr.closed)

    def test_closed_output_pipe_still_reports_the_outcome(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        read, write = os.pipe()
        os.close(read)
        result = {"state": "submitted", "text": "PRIVATE"}
        with os.fdopen(write, "w") as stdout, redirect_stdout(stdout), \
                redirect_stderr(io.StringIO()) as errors, \
                patch.object(bus, "bridge", return_value=(0, result)):
            self.assertEqual(bus.main(cmd), 2)
            self.assertTrue(stdout.closed)
        self.assertIn("state: submitted", errors.getvalue())
        self.assertIn("Check the local receipt", errors.getvalue())
        self.assertNotIn("PRIVATE", errors.getvalue())

    def test_closed_output_pipe_names_receipt_command_before_retrying(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        read, write = os.pipe()
        os.close(read)
        with os.fdopen(write, "w") as stdout, redirect_stdout(stdout), \
                redirect_stderr(io.StringIO()) as errors, \
                patch.object(bus, "bridge", return_value=(0, {"state": "preview"})):
            self.assertEqual(bus.main(cmd), 2)
        self.assertIn("SPOOL --pool POOL bus status before retrying", errors.getvalue())

    def test_unwritten_result_says_what_to_do_for_its_state(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        for state in ("preview", "submitted"):
            with redirect_stdout(None), redirect_stderr(io.StringIO()) as errors, \
                    patch.object(bus, "bridge", return_value=(0, {"state": state})):
                self.assertEqual(bus.main(cmd), 2)
            self.assertIn("preview or held state means this run wrote no claim, so run it again",
                          errors.getvalue())
            self.assertIn("claim was written, so do not submit again", errors.getvalue())

    def test_unwritten_uncertain_claim_says_to_queue_a_new_message(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        with redirect_stdout(None), redirect_stderr(io.StringIO()) as errors, \
                patch.object(bus, "bridge", return_value=(2, {"state": "claim_uncertain"})):
            self.assertEqual(bus.main(cmd), 2)
        self.assertIn("claim_uncertain state means nothing was sent", errors.getvalue())
        self.assertIn("queue it as a new message", errors.getvalue())
        self.assertIn("if it shows no claim, submit again", errors.getvalue())

    def test_unwritten_unavailable_result_says_how_to_recover(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        with redirect_stdout(None), redirect_stderr(io.StringIO()) as errors, \
                patch.object(bus, "bridge", side_effect=RuntimeError("PRIVATE")):
            self.assertEqual(bus.main(cmd), 2)
        self.assertIn("state: unavailable", errors.getvalue())
        self.assertIn("unavailable state may have written a claim", errors.getvalue())
        self.assertIn("only if Messages has no copy", errors.getvalue())
        self.assertNotIn("PRIVATE", errors.getvalue())

    def test_closed_output_and_error_pipes_still_return_an_exit_status(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        output_read, output_write = os.pipe()
        error_read, error_write = os.pipe()
        os.close(output_read)
        os.close(error_read)
        result = {"state": "submitted", "text": "PRIVATE"}
        with os.fdopen(output_write, "w") as stdout, \
                os.fdopen(error_write, "w", buffering=1) as stderr, \
                redirect_stdout(stdout), redirect_stderr(stderr), \
                patch.object(bus, "bridge", return_value=(0, result)):
            self.assertEqual(bus.main(cmd), 2)
            self.assertTrue(stdout.closed)
            self.assertTrue(stderr.closed)

    def test_missing_output_stream_still_reports_the_outcome(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        result = {"state": "submitted", "text": "PRIVATE"}
        with redirect_stdout(None), redirect_stderr(io.StringIO()) as errors, \
                patch.object(bus, "bridge", return_value=(0, result)):
            self.assertEqual(bus.main(cmd), 2)
        self.assertIn("state: submitted", errors.getvalue())
        self.assertIn("Check the local receipt", errors.getvalue())
        self.assertNotIn("PRIVATE", errors.getvalue())

    def test_missing_error_stream_still_returns_an_exit_status(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        read, write = os.pipe()
        os.close(read)
        with os.fdopen(write, "w") as stdout, redirect_stdout(stdout), \
                redirect_stderr(None), \
                patch.object(bus, "bridge", return_value=(0, {"state": "submitted"})):
            self.assertEqual(bus.main(cmd), 2)
            self.assertTrue(stdout.closed)

    def test_output_close_value_error_still_reports_the_outcome(self):
        class Rejecting(io.StringIO):
            def write(self, text):
                raise ValueError("write failed")

            def close(self):
                raise ValueError("close failed")

        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        with redirect_stdout(Rejecting()), redirect_stderr(io.StringIO()) as errors, \
                patch.object(bus, "bridge", return_value=(0, {"state": "submitted"})):
            self.assertEqual(bus.main(cmd), 2)
        self.assertIn("state: submitted", errors.getvalue())
        self.assertIn("Check the local receipt", errors.getvalue())

    def test_rejected_output_write_still_reports_the_outcome(self):
        class Rejecting(io.StringIO):
            def write(self, text):
                raise ValueError("I/O operation on closed file")

        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        result = {"state": "submitted", "text": "PRIVATE"}
        with redirect_stdout(Rejecting()), redirect_stderr(io.StringIO()) as errors, \
                patch.object(bus, "bridge", return_value=(0, result)):
            try:
                code = bus.main(cmd)
            except ValueError:
                self.fail("rejected output was not reported")
        self.assertEqual(code, 2)
        self.assertIn("state: submitted", errors.getvalue())
        self.assertIn("SPOOL --pool POOL bus status before retrying", errors.getvalue())
        self.assertNotIn("PRIVATE", errors.getvalue())

    def test_closed_error_stream_still_returns_an_exit_status(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        read, write = os.pipe()
        os.close(read)
        stderr = io.StringIO()
        stderr.close()
        with os.fdopen(write, "w") as stdout, redirect_stdout(stdout), \
                redirect_stderr(stderr), \
                patch.object(bus, "bridge", return_value=(0, {"state": "submitted"})):
            self.assertEqual(bus.main(cmd), 2)
            self.assertTrue(stdout.closed)
            self.assertTrue(stderr.closed)

    def test_closed_block_buffered_error_pipe_is_closed_before_exit(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        output_read, output_write = os.pipe()
        error_read, error_write = os.pipe()
        os.close(output_read)
        os.close(error_read)
        result = {"state": "submitted", "text": "PRIVATE"}
        with os.fdopen(output_write, "w") as stdout, \
                os.fdopen(error_write, "w") as stderr, \
                redirect_stdout(stdout), redirect_stderr(stderr), \
                patch.object(bus, "bridge", return_value=(0, result)):
            self.assertEqual(bus.main(cmd), 2)
            self.assertTrue(stdout.closed)
            self.assertTrue(stderr.closed)

    def test_uppercase_utf8_output_encoding_is_not_escaped(self):
        class Output(io.StringIO):
            encoding = "UTF-8"

        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        stdout = Output()
        with redirect_stdout(stdout), \
                patch.object(bus, "bridge", return_value=(0, {"state": "preview", "text": "👋"})):
            self.assertEqual(bus.main(cmd), 0)
        self.assertEqual(json.loads(stdout.getvalue())["text"], "👋")
        self.assertIn("👋", stdout.getvalue())

    def test_utf8_preview_writes_each_non_ascii_character_once(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        text = "\U0001f44b" * 100
        empty = len(json.dumps({"state": "preview", "text": ""}) + "\n")
        for encoding, written in [("utf-8", 100), ("ascii", 1200)]:
            raw = io.BytesIO()
            stdout = io.TextIOWrapper(raw, encoding=encoding, newline="\n")
            with redirect_stdout(stdout), \
                    patch.object(bus, "bridge", return_value=(0, {"state": "preview", "text": text})):
                self.assertEqual(bus.main(cmd), 0)
            output = raw.getvalue().decode(encoding)
            self.assertEqual(json.loads(output)["text"], text)
            self.assertEqual(len(output) - empty, written)

    def test_confirmation_cannot_be_omitted_or_abbreviated(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "submit"]
        with patch.object(bus.subprocess, "run") as runner, redirect_stderr(io.StringIO()) as errors:
            for flags in [[], ["--confirm", "instinct"], ["--expect", "b" * 64],
                          ["--expect", "b" * 64, "--con", "instinct"],
                          ["--expect", "b" * 64, "--confirm", "instinct", "PRIVATE"]]:
                with self.assertRaises(SystemExit):
                    bus.main(cmd + flags)
            runner.assert_not_called()
            self.assertNotIn("PRIVATE", errors.getvalue())

    def test_misplaced_target_explains_argument_order(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "preview", "--target", "PRIVATE"]
        with patch.object(bus.subprocess, "run") as runner, \
                redirect_stderr(io.StringIO()) as errors:
            with self.assertRaises(SystemExit) as exited:
                bus.main(cmd)
        self.assertEqual(exited.exception.code, 2)
        self.assertIn("--target before preview or submit", errors.getvalue())
        self.assertIn("submit --help", errors.getvalue())
        self.assertNotIn("PRIVATE", errors.getvalue())
        runner.assert_not_called()

    def test_help_does_not_echo_the_invocation_path(self):
        prefix = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json",
                  "--expect-pool", "a" * 64, "--id", "task", "--target", "instinct"]
        for argv in [["--help"], prefix + ["submit", "--help"]]:
            stdout, stderr = io.StringIO(), io.StringIO()
            with patch.object(bus.sys, "argv", ["/PRIVATE/\x1b[2J/messages_bus.py"]), \
                    redirect_stdout(stdout), redirect_stderr(stderr):
                with self.assertRaises(SystemExit) as exited:
                    bus.main(argv)
            self.assertEqual(exited.exception.code, 0)
            self.assertIn("usage: messages_bus.py", stdout.getvalue())
            self.assertNotIn("PRIVATE", stdout.getvalue() + stderr.getvalue())
            self.assertNotIn("\x1b", stdout.getvalue() + stderr.getvalue())

    def test_preview_rejects_abbreviated_flags(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview", "--he"]
        stdout, stderr = io.StringIO(), io.StringIO()
        with patch.object(bus.subprocess, "run") as runner, \
                redirect_stdout(stdout), redirect_stderr(stderr):
            with self.assertRaises(SystemExit) as exited:
                bus.main(cmd)
        self.assertEqual(exited.exception.code, 2)
        self.assertEqual(stdout.getvalue(), "")
        self.assertIn("Invalid arguments", stderr.getvalue())
        runner.assert_not_called()

    def test_interrupted_or_unexpected_bridge_error_explains_recovery(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        for err in [KeyboardInterrupt(), RuntimeError("PRIVATE")]:
            stdout = io.StringIO()
            with patch.object(bus, "bridge", side_effect=err), redirect_stdout(stdout):
                self.assertEqual(bus.main(cmd), 2)
            result = json.loads(stdout.getvalue())
            self.assertEqual(result["state"], "unavailable")
            self.assertTrue(result["check_local_receipt"])
            self.assertIn("Check the local receipt", result["next"])
            self.assertIn("do not retry the same message", result["next"])
            self.assertIn("Look in Messages", result["next"])
            self.assertIn("sent after the claim was written", result["next"])
            self.assertIn("queue it as a new message only if no such copy is present", result["next"])
            self.assertNotIn("PRIVATE", stdout.getvalue())

    def test_uncertain_recovery_names_bus_status_command(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            self.args.__dict__.update(action="submit", confirm="instinct", spool=engine, pool=engine)

            def claim_timeout(args, action, reviewed=None):
                if action == "claim":
                    raise subprocess.TimeoutExpired(["spool"], 10)
                return self.row

            with patch.object(bus, "available", return_value=True), \
                    patch.object(bus, "packet", side_effect=claim_timeout):
                _, claim_result = bus.bridge(self.args)
        self.assertIn("SPOOL --pool POOL bus status", claim_result["next"])

        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "preview"]
        stdout = io.StringIO()
        with patch.object(bus, "bridge", side_effect=RuntimeError("PRIVATE")), redirect_stdout(stdout):
            self.assertEqual(bus.main(cmd), 2)
        self.assertIn("SPOOL --pool POOL bus status", json.loads(stdout.getvalue())["next"])


    def test_refused_claim_is_held_as_a_local_hold(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            self.args.__dict__.update(action="submit", confirm="instinct", spool=engine, pool=engine)
            outputs = [SimpleNamespace(returncode=0, stdout=json.dumps(self.row).encode()),
                       SimpleNamespace(returncode=1, stdout=b"")]
            with patch.object(bus, "available", return_value=True), patch.object(bus.subprocess, "run", side_effect=outputs):
                with self.assertRaisesRegex(bus.Hold, "local_hold"):
                    bus.bridge(self.args)

    def test_engine_panic_during_claim_is_uncertain_not_refused(self):
        self.args.__dict__.update(action="submit", confirm="instinct",
                                  spool=Path("/trusted/spool"), pool=Path("/trusted/pool.json"))
        info = SimpleNamespace(st_mode=0o100700, st_uid=0)
        outputs = [SimpleNamespace(returncode=0, stdout=json.dumps(self.row).encode()),
                   SimpleNamespace(returncode=101, stdout=b"")]
        with patch.object(bus.os, "lstat", return_value=info), \
                patch.object(bus.os, "access", return_value=True), \
                patch.object(bus, "available", return_value=True), \
                patch.object(bus.subprocess, "run", side_effect=outputs) as runner:
            try:
                code, result = bus.bridge(self.args)
            except bus.Hold as reason:
                self.fail("engine panic was reported as " + str(reason))
        self.assertEqual((code, result["state"]), (2, "claim_uncertain"))
        self.assertEqual(runner.call_count, 2)

    def test_terminated_submit_still_reports_the_outcome(self):
        cmd = ["--spool", "/trusted/spool", "--pool", "/trusted/pool.json", "--expect-pool",
               "a" * 64, "--id", "task", "--target", "instinct", "submit",
               "--expect", "b" * 64, "--confirm", "instinct"]
        info = SimpleNamespace(st_mode=0o100700, st_uid=0)
        self.addCleanup(signal.signal, signal.SIGTERM, signal.signal(signal.SIGTERM, signal.SIG_DFL))

        def terminated(*args, **kwargs):
            # Raising an unhandled SIGTERM would end the test run itself.
            if callable(signal.getsignal(signal.SIGTERM)):
                signal.raise_signal(signal.SIGTERM)
            return SimpleNamespace(returncode=0)

        stdout = io.StringIO()
        with patch.object(bus.os, "lstat", return_value=info), \
                patch.object(bus.os, "access", return_value=True), \
                patch.object(bus, "available", return_value=True), \
                patch.object(bus, "packet", return_value=self.row), \
                patch.object(bus.subprocess, "run", side_effect=terminated), \
                redirect_stdout(stdout):
            self.assertEqual(bus.main(cmd), 2)
        result = json.loads(stdout.getvalue())
        self.assertEqual((result["state"], result["shortcut"]), ("submitted", "uncertain"))
        self.assertIn("Do not submit again", result["next"])

    def test_unconfirmed_submit_skips_path_checks(self):
        with tempfile.TemporaryDirectory() as root:
            engine = Path(root) / "spool"
            engine.touch(mode=0o700)
            for expect, confirm in [("b" * 64, "other"), ("not-a-digest", "instinct")]:
                self.args.__dict__.update(action="submit", spool=engine, pool=engine,
                                          expect=expect, confirm=confirm)
                with patch.object(bus.os, "lstat", wraps=bus.os.lstat) as listed, \
                        patch.object(bus.os, "access", wraps=bus.os.access) as accessed:
                    with self.assertRaisesRegex(bus.Hold, "review_required"):
                        bus.bridge(self.args)
                self.assertEqual(listed.call_count, 0)
                self.assertEqual(accessed.call_count, 0)

    def test_invalid_engine_skips_pool_path_inspection(self):
        with tempfile.TemporaryDirectory() as root:
            pool = Path(root) / "pool.json"
            pool.touch(mode=0o600)
            for name, mode in [("not-spool", 0o700), ("spool", 0o600)]:
                engine = Path(root) / name
                engine.touch(mode=mode)
                self.args.__dict__.update(action="preview", spool=engine, pool=pool)
                with patch.object(bus.os, "lstat", wraps=bus.os.lstat) as listed:
                    with self.assertRaisesRegex(bus.Hold, "invalid_engine"):
                        bus.bridge(self.args)
                self.assertEqual(listed.call_count, 2)


@unittest.skipUnless(BIN.is_file(), "build spool for the offline iMessage bus tests")
class BridgeTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name).resolve()
        self.pool = root / "pool.json"
        self.pool.write_text(json.dumps(dict(
            version=1, default="one", groups={"lab": dict(slots=1, limit=8, billing="local")},
            resources={"test": dict(group="lab", units=1, context_bytes=8096, command=["DO_NOT_RUN"])},
            actions={"one": dict(writer="test")})))
        self.scope = self.spool("team init --share-all")["pool_sha256"]
        packet = root / "members.json"
        packet.write_text(json.dumps(dict(version=1, agents=[
            dict(id="reviewer", channel="imessage", role="agent", provider="instinct")])))
        cmd = ["team", "import", str(packet)]
        digest = self.spool(cmd)["preview_sha256"]
        self.spool([*cmd, "--expect", digest])
        self.spool("bus bind --agent reviewer", ROUTE)
        self.spool("team send --from operator --to reviewer --id issue", {"text": BODY})
        self.prefix = ["--spool", str(BIN), "--pool", str(self.pool), "--expect-pool", self.scope,
                       "--id", "issue", "--target", "instinct"]
        self.digest = self.spool("bus preview --id issue")["expect"]
        self.submit = [*self.prefix, "submit", "--expect", self.digest, "--confirm", "instinct"]
        self.calls = []
        self.mode = "ok"
        # Only the test engine may reach the operating system.
        runner = patch.object(bus.subprocess, "run", side_effect=self.fake)
        runner.start()
        self.addCleanup(runner.stop)
        available = patch.object(bus, "available", return_value=True)
        available.start()
        self.addCleanup(available.stop)

    def spool(self, cmd, data=None):
        args = cmd.split() if isinstance(cmd, str) else cmd
        process = REAL_RUN([str(BIN), "--pool", str(self.pool), *args], env={}, timeout=10,
                           input=json.dumps(data) if data else "", capture_output=True, text=True, check=True)
        return json.loads(process.stdout)

    def fake(self, argv, **opts):
        if argv[0] == str(BIN):
            if argv[6] not in ("preview", "claim"):
                raise AssertionError("unexpected engine operation")
            out = REAL_RUN(argv, **opts)
            if self.mode == "lost_claim" and argv[6] == "claim":
                raise subprocess.TimeoutExpired(argv, 10)
            if self.mode == "changed_claim" and argv[6] == "claim":
                out.stdout = json.dumps(dict(json.loads(out.stdout), text="changed")).encode()
            return out
        # Read the independent durable state at the simulated OS boundary.
        self.calls.append((argv, opts, self.spool("bus pending --id issue")))
        if self.mode == "timeout":
            raise subprocess.TimeoutExpired(argv, 60, output=b"PRIVATE")
        if self.mode == "offline":
            raise FileNotFoundError("PRIVATE")
        return SimpleNamespace(returncode=int(self.mode == "error"), stdout=b"PRIVATE", stderr=b"PRIVATE")

    def invoke(self, argv, expected_code=0):
        stdout, stderr = io.StringIO(), io.StringIO()
        with redirect_stdout(stdout), redirect_stderr(stderr):
            code = bus.main(argv)
        self.assertEqual(code, expected_code)
        self.assertEqual(stderr.getvalue(), "")
        if argv[-1] != "preview":
            self.assertNotIn("PRIVATE", stdout.getvalue())
        return json.loads(stdout.getvalue())

    def test_preview_is_private_and_submit_pipes_only_exact_body_once(self):
        preview = self.invoke([*self.prefix, "preview"])
        self.assertEqual(preview["expect"], self.digest)
        self.assertEqual(preview["text"], BODY)
        self.assertEqual(preview["shortcut"], "Spool iMessage - instinct")
        self.assertEqual(self.spool("bus status")["deliveries"], [])
        self.assertEqual(self.calls, [])
        with patch.dict(os.environ, {"SPOOL_PRIVATE_TEST": "PRIVATE"}):
            self.assertEqual(self.invoke(self.submit),
                             {"state": "submitted", "id": "issue", "shortcut": "completed"})
        self.assertEqual(len(self.calls), 1)
        argv, opts, pending = self.calls[0]
        self.assertEqual(argv, ["/usr/bin/shortcuts", "run", "Spool iMessage - instinct"])
        self.assertEqual(pending["expect"], self.digest)
        self.assertEqual(pending["text"], BODY)
        self.assertEqual(opts["input"], BODY.encode("utf-8"))
        self.assertEqual(opts["env"], {"PATH": "/usr/bin:/bin"})
        self.assertEqual(opts["cwd"], "/")
        self.assertFalse(opts.get("shell"))
        self.assertEqual(opts["stdout"], subprocess.DEVNULL)
        self.assertEqual(opts["stderr"], subprocess.DEVNULL)
        self.assertEqual(opts["timeout"], 60)
        self.verify_hold()

    def test_mismatches_and_unsupported_os_leave_original_unclaimed(self):
        for index, change in [(5, "0" * 64), (9, "different"), (12, "f" * 64), (14, "other")]:
            argv = self.submit.copy()
            argv[index] = change
            if index == 9:
                argv[14] = change
            self.assertEqual(self.invoke(argv, 2)["state"], "held")
        with patch.object(bus, "available", return_value=False):
            self.assertEqual(self.invoke(self.submit, 2)["reason"], "shortcuts_unavailable")
        self.assertEqual(self.calls, [])
        self.assertEqual(self.spool("bus status")["deliveries"], [])
        self.assertEqual(self.spool("bus preview --id issue")["expect"], self.digest)

    def test_duplicate_operators_racing_cannot_release_twice(self):
        args = SimpleNamespace(action="submit", id="issue", pool=self.pool, spool=BIN,
                               expect_pool=self.scope, expect=self.digest, target="instinct", confirm="instinct")

        def submit(_):
            try:
                return bus.bridge(args)[0]
            except bus.Hold:
                return 2

        with ThreadPoolExecutor(max_workers=2) as executor:
            self.assertEqual(sorted(executor.map(submit, range(2))), [0, 2])
        self.verify_hold()

    def test_withdrawn_sharing_after_review_leaves_no_claim(self):
        revision = self.spool("team status")["revision"]
        self.spool(f"team sharing local --revision {revision}")
        self.assertEqual(self.invoke(self.submit, 2)["reason"], "local_hold")
        self.assertEqual(self.spool("bus status")["deliveries"], [])
        self.assertEqual(self.calls, [])

    def test_changed_pool_after_review_leaves_no_claim(self):
        original = self.pool.read_text()
        changed = json.loads(original)
        changed["groups"]["lab"]["limit"] += 1
        self.pool.write_text(json.dumps(changed))
        self.assertEqual(self.invoke(self.submit, 2)["reason"], "local_hold")
        self.pool.write_text(original)
        self.assertEqual(self.spool("bus status")["deliveries"], [])
        self.assertEqual(self.calls, [])

    def verify_hold(self, attempts=1):
        self.assertTrue(self.invoke(self.submit, 2)["check_local_receipt"])
        self.assertEqual(len(self.calls), attempts)
        state = self.spool("bus status")
        self.assertEqual([d["state"] for d in state["deliveries"]], ["submitted"])
        self.assertNotIn("PRIVATE", json.dumps(state))
        self.assertEqual(state["routes"][0]["state"], "configured")

    def uncertain(self, mode):
        self.mode = mode
        result = self.invoke(self.submit, 2)
        self.assertEqual(result["state"], "submitted")
        self.assertEqual(result["shortcut"], "uncertain")
        self.verify_hold()

    def test_timeout_cannot_replay(self):
        self.uncertain("timeout")

    def test_spawn_failure_cannot_replay(self):
        self.uncertain("offline")

    def test_shortcut_failure_cannot_replay(self):
        self.uncertain("error")

    def test_interrupted_claim_prevents_execution_and_replay(self):
        self.mode = "lost_claim"
        self.assertEqual(self.invoke(self.submit, 2)["state"], "claim_uncertain")
        self.verify_hold(0)

    def test_changed_claim_prevents_execution_and_replay(self):
        self.mode = "changed_claim"
        self.assertEqual(self.invoke(self.submit, 2)["state"], "claim_uncertain")
        self.verify_hold(0)


if __name__ == "__main__":
    unittest.main()
