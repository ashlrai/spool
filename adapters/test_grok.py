"""Synthetic Grok Build command and model list. No live requests."""

from contextlib import redirect_stderr, redirect_stdout
import concurrent.futures
import io
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

import grok


PRIVATE = "SYNTHETIC_PRIVATE_VALUE"
MODEL = "grok-4.7"


class GrokTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        environment = patch.dict(
            os.environ,
            {grok.KEY: PRIVATE, "HOME": str(self.root), "PATH": str(self.root)},
            clear=True,
        )
        environment.start()
        self.addCleanup(environment.stop)
        network = patch(
            "grok.http.client.HTTPSConnection", side_effect=AssertionError("unexpected network")
        )
        self.network = network.start()
        self.addCleanup(network.stop)

    def invoke(self, args, expected=0):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            code = grok.main([str(arg) for arg in args])
        self.assertEqual(err.getvalue(), "")
        self.assertNotIn(PRIVATE, out.getvalue())
        self.assertEqual(code, expected, out.getvalue()[:180])
        return json.loads(out.getvalue())

    def reply(self, status, items=()):
        """A connection that gives this answer once."""
        reply = Mock(status=status, length=None)
        reply.getheader.side_effect = lambda h, default="": (
            "application/json" if h == "Content-Type" else default
        )
        reply.read.return_value = json.dumps({"items": items}).encode()

        class Headers:
            def get_all(self, name, default=None):
                value = reply.getheader(name, None)
                if value is None:
                    return default
                return [value]

        reply.headers = Headers()
        client = Mock()
        client.getresponse.return_value = reply
        self.network.side_effect = [client]
        return client

    def test_unknown_words_are_not_repeated_and_ask_nobody(self):
        for args in [[], ["plan"], ["status"], ["cloud", PRIVATE], ["--key", PRIVATE]]:
            self.assertEqual(self.invoke(args, 1), {"state": "arguments", "version": 1})
        self.network.assert_not_called()

    def test_help_requests_stay_inside_the_constant_json_interface(self):
        for args in [["--help"], ["inventory", "--help"], ["cloud", "--help"]]:
            out = io.StringIO()
            with redirect_stdout(out):
                try:
                    code = grok.main(args)
                except SystemExit:
                    self.fail("help request bypassed the JSON response")
            self.assertEqual(code, 1)
            self.assertEqual(json.loads(out.getvalue()), {"state": "arguments", "version": 1})
        self.network.assert_not_called()

    def test_dry_inventory_and_missing_build_key_are_distinct(self):
        os.environ.pop(grok.KEY)
        os.environ["XAI_API_KEY"] = PRIVATE
        with patch("grok.shutil.which", return_value=None):
            row = self.invoke(["inventory"])
            self.assertEqual(
                (row["cli"], row["usage"], row["cloud_key"]), ("missing", "offline", False)
            )
            self.assertEqual(self.invoke(["inventory", "--usage"])["usage"], "missing")
        self.assertEqual(self.invoke(["cloud"])["state"], "missing")
        self.network.assert_not_called()

    def test_isolated_stdin_invocation_and_no_session_usage_arguments(self):
        if os.name == "nt":
            self.skipTest("test executable uses a Unix shebang")
        exe = self.root / "grok"
        exe.write_text(
            "#!"
            + sys.executable
            + """
import json,os,sys
assert not set(os.environ)&{'GROK_BUILD_API_KEY','XAI_API_KEY','CLOAK','NODE_OPTIONS'}
commands={
 ("--version",):"grok 1.0.116 (d45bc0d81417)",
 ("--help",):"  usage    Print your plan's usage limit",
 ("usage","--help"):"  --json   Print plan JSON",
 ("usage","--json"):json.dumps({"private":"SYNTHETIC_PRIVATE_VALUE","used_percent":0}),
}
assert sys.argv[1]=="--no-auto-update"
print("SYNTHETIC_PRIVATE_VALUE",file=sys.stderr)
print(commands[tuple(sys.argv[2:])])
"""
        )
        exe.chmod(0o700)
        result = subprocess.run(
            [sys.executable, "-I", "-S", "-", "inventory", "--usage"],
            input=Path(__file__).with_name("runtime.py").read_bytes()
            + b"\n"
            + Path(grok.__file__).read_bytes(),
            capture_output=True,
            check=True,
            env=dict(os.environ, XAI_API_KEY=PRIVATE, CLOAK=PRIVATE),
            cwd=self.root,
            timeout=10,
        )
        self.assertNotIn(PRIVATE.encode(), result.stdout + result.stderr)
        self.assertEqual(result.stderr, b"")
        value = json.loads(result.stdout)
        self.assertEqual(value["cli_version"], "1.0.116")
        self.assertEqual(value["usage"], "unrecognized")
        self.assertTrue(value["cloud_key"])
        self.assertIsNone(value["used_percent"])
        self.assertIsNone(value["reset_at"])

    def test_older_cli_never_treats_usage_as_a_prompt(self):
        with (
            patch("grok.shutil.which", return_value=str(self.root / "grok.exe")),
            patch("grok.local_command", return_value=b"grok 1.0.0") as run,
            patch("grok.local_scan", return_value=False) as scan,
        ):
            self.assertEqual(self.invoke(["inventory", "--usage"])["usage"], "unsupported")
            self.assertEqual(run.call_count, 1)
            scan.assert_called_once()

    def test_relative_path_entries_are_not_searched_or_inherited(self):
        name = "grok.exe" if grok.WINDOWS else "grok"
        exe = self.root / name
        exe.write_text("")
        exe.chmod(0o700)
        os.environ["PATH"] = os.pathsep.join(["", ".", "rel", str(self.root)])
        with patch("grok.local_command", return_value=b"grok 1.0.0") as run:
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "ok")
        self.assertEqual(run.call_args.args[3]["PATH"], str(self.root))

    def test_unsearched_path_entries_are_not_inherited(self):
        name = "grok.exe" if grok.WINDOWS else "grok"
        binary_dir = self.root / "bin"
        binary_dir.mkdir()
        other = self.root / "other"
        other.mkdir()
        os.environ["PATH"] = os.pathsep.join([str(binary_dir), str(other)])
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        with (
            patch("grok.shutil.which", return_value=str(binary_dir / name)),
            patch("grok.local_command", return_value=b"grok 1.0.0") as run,
        ):
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "ok")
        self.assertEqual(run.call_args.args[3]["PATH"], str(binary_dir))

    def test_cli_created_files_have_private_permissions(self):
        if grok.WINDOWS:
            self.skipTest("Unix file permissions")
        exe = self.root / "grok"
        exe.write_text(
            "#!" + sys.executable + "\n"
            "from pathlib import Path\n"
            "Path('usage-cache').write_text('private')\n"
        )
        exe.chmod(0o700)
        previous = os.umask(0)
        try:
            grok.local_command(
                str(exe), (), str(self.root), {}, time.monotonic() + 5
            )
        finally:
            os.umask(previous)
        self.assertEqual((self.root / "usage-cache").stat().st_mode & 0o777, 0o600)

    def test_cli_temporary_files_stay_in_the_private_directory(self):
        name = "grok.exe" if grok.WINDOWS else "grok"
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.local_command", return_value=b"grok 1.0.0") as run,
        ):
            result = self.invoke(["inventory"])
        env = run.call_args.args[3]
        self.assertEqual(result["cli"], "ok")
        self.assertEqual(env["TMPDIR"], run.call_args.args[2])
        if grok.WINDOWS:
            self.assertEqual(
                (env["TEMP"], env["TMP"]), (env["TMPDIR"], env["TMPDIR"])
            )

    def test_harmless_noncanonical_path_entries_are_normalized_and_searched(self):
        name = "grok.exe" if grok.WINDOWS else "grok"
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        os.environ["PATH"] = str(self.root) + os.sep
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)) as which,
            patch("grok.local_command", return_value=b"grok 1.0.0") as run,
        ):
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "ok")
        which.assert_called_once_with(str(self.root / name))
        self.assertEqual(run.call_args.args[3]["PATH"], str(self.root))

    def test_unnormalized_path_entries_are_not_searched_or_inherited(self):
        name = "grok.exe" if grok.WINDOWS else "grok"
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        unsafe = os.path.join(str(self.root), "..", "other")
        os.environ["PATH"] = os.pathsep.join([unsafe, str(self.root)])
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)) as which,
            patch("grok.local_command", return_value=b"grok 1.0.0") as run,
        ):
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "ok")
        which.assert_called_once_with(str(self.root / name))
        self.assertEqual(run.call_args.args[3]["PATH"], str(self.root))

    def test_duplicate_path_entries_are_searched_once(self):
        os.environ["PATH"] = os.pathsep.join([str(self.root), str(self.root)])
        with patch("grok.shutil.which", return_value=None) as which:
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "missing")
        self.assertEqual(which.call_count, 1)

    def test_duplicate_path_entries_are_normalized_once(self):
        os.environ["PATH"] = os.pathsep.join([str(self.root)] * 100)
        with (
            patch("grok.shutil.which", return_value=None) as which,
            patch("grok.os.path.normpath", wraps=os.path.normpath) as normpath,
        ):
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "missing")
        self.assertEqual(which.call_count, 1)
        self.assertEqual(normpath.call_count, 1)

    def test_path_normalization_stops_at_the_first_command(self):
        entries = [str(self.root / f"bin-{index}") for index in range(100)]
        os.environ["PATH"] = os.pathsep.join(entries)
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=os.path.join(entries[0], name)) as which,
            patch("grok.os.path.normpath", wraps=os.path.normpath) as normpath,
            patch("grok.local_command", return_value=b"grok 1.0.0"),
        ):
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "ok")
        which.assert_called_once_with(os.path.join(entries[0], name))
        normalized = [call.args[0] for call in normpath.call_args_list if call.args[0] in entries]
        self.assertEqual(normalized, entries[:1])

    def test_plain_path_entries_skip_path_parsing(self):
        os.environ["PATH"] = os.pathsep.join(
            str(self.root / f"bin-{index}") for index in range(100)
        )
        with (
            patch("grok.shutil.which", return_value=None),
            patch("grok.Path", wraps=Path) as path,
        ):
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "missing")
        path.assert_not_called()

    def test_equivalent_noncanonical_path_entries_are_searched_once(self):
        os.environ["PATH"] = os.pathsep.join(
            [str(self.root) + os.sep * count for count in range(1, 20)]
        )
        with patch("grok.shutil.which", return_value=None) as which:
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "missing")
        self.assertEqual(which.call_count, 1)

    def test_a_working_directory_match_never_shadows_absolute_path_entries(self):
        name = "grok.exe" if grok.WINDOWS else "grok"
        exe = self.root / name
        exe.write_text("")
        exe.chmod(0o700)
        working = self.root / "working"
        working.mkdir()
        shadow = working / name
        shadow.write_text("")
        shadow.chmod(0o700)
        os.environ["PATH"] = str(self.root)

        def prepend_working_directory(command, path=None):
            if os.path.dirname(command):
                if os.path.isfile(command) and os.access(command, os.X_OK):
                    return command
                return None
            for entry in [os.curdir] + path.split(os.pathsep):
                candidate = os.path.join(entry, command)
                if os.path.isfile(candidate) and os.access(candidate, os.X_OK):
                    return candidate
            return None

        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(working)
        with (
            patch("grok.shutil.which", side_effect=prepend_working_directory),
            patch("grok.local_command", return_value=b"grok 1.0.0"),
        ):
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "ok")

    def test_help_probes_never_keep_a_whole_transcript(self):
        class Pipe(io.BytesIO):
            def __init__(self, raw):
                super().__init__(raw)
                self.lengths = []

            def read(self, size=-1):
                chunk = super().read(size)
                self.lengths.append(len(chunk))
                return chunk

            def read1(self, size=-1):
                return self.read(size)

        padding = b"x" * (48 * 1024) + b"\n"
        payloads = {
            ("--version",): b"grok 1.0.0",
            ("--help",): padding + b"  usage    Show the plan\n",
            ("usage", "--help"): padding + b"  --json   Print plan JSON\n",
            ("usage", "--json"): b"{}",
        }
        children = []

        def spawn(command, **kwargs):
            child = Mock()
            child.stdout = Pipe(payloads[tuple(command[2:])])
            child.wait.return_value = 0
            children.append(child)
            return child

        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", side_effect=spawn),
            patch("grok.stop_child"),
        ):
            self.assertEqual(self.invoke(["inventory", "--usage"])["usage"], "unrecognized")
        self.assertEqual(len(children), 4)
        lengths = children[1].stdout.lengths + children[2].stdout.lengths
        self.assertLessEqual(max(lengths) * 32, 128 * 1024)

    def test_capability_exposes_only_exact_numeric_first_party_ids(self):
        names = [PRIVATE, "composer-latest", "claude-4.6-sonnet-thinking", MODEL, "composer-2.5"]
        client = self.reply(200, [{"id": name, "displayName": PRIVATE} for name in names])
        result = self.invoke(["cloud"])
        self.assertEqual(result["models"], ["composer-2.5", MODEL])
        self.assertEqual(result["billing"], "unknown")
        self.assertEqual(self.network.call_args.args, (grok.BUILD,))
        self.assertEqual(client.request.call_args.args, ("GET", "/v1/models"))

    def test_malformed_model_rows_are_reported_as_invalid_response(self):
        client = self.reply(200, [{}])
        self.assertEqual(self.invoke(["cloud"])["state"], "invalid_response")
        client.request.assert_called_once()

    def test_known_cloud_response_length_bounds_the_read(self):
        client = self.reply(200, [{"id": MODEL}])
        response = client.getresponse.return_value
        response.length = len(response.read.return_value)
        result = self.invoke(["cloud"])
        self.assertEqual((result["state"], result["models"]), ("ok", [MODEL]))
        response.read.assert_called_once_with(response.length + 1)
        self.assertLess((response.length + 1) * 10, grok.LIMIT + 1)

    def test_declared_cloud_length_bounds_reads_without_response_length(self):
        client = self.reply(200, [{"id": MODEL}])
        response = client.getresponse.return_value
        length = len(response.read.return_value)
        response.getheader.side_effect = lambda h, default="": (
            str(length) if h == "Content-Length" else
            "application/json" if h == "Content-Type" else default
        )
        result = self.invoke(["cloud"])
        self.assertEqual((result["state"], result["models"]), ("ok", [MODEL]))
        response.read.assert_called_once_with(length + 1)
        self.assertLess(response.read.call_args.args[0] * 10, grok.LIMIT + 1)

    def test_transfer_encoding_is_read_once_with_a_declared_length(self):
        client = self.reply(200, [{"id": MODEL}])
        response = client.getresponse.return_value
        length = str(len(response.read.return_value))
        response.getheader.side_effect = lambda h, default="": (
            length if h == "Content-Length" else
            "application/json" if h == "Content-Type" else default
        )
        result = self.invoke(["cloud"])
        self.assertEqual((result["state"], result["models"]), ("ok", [MODEL]))
        reads = [
            call for call in response.getheader.call_args_list
            if call.args[0] == "Transfer-Encoding"
        ]
        self.assertEqual(len(reads), 1)

    def test_content_length_is_stripped_once_for_each_cloud_reply(self):
        strips = [0]

        class Length(str):
            def strip(self):
                strips[0] += 1
                return super().strip()

        client = self.reply(200, [{"id": MODEL}])
        response = client.getresponse.return_value
        length = Length(str(len(response.read.return_value)))
        response.getheader.side_effect = lambda h, default="": (
            length if h == "Content-Length" else
            "application/json" if h == "Content-Type" else default
        )
        self.assertEqual(self.invoke(["cloud"])["state"], "ok")
        self.assertEqual(strips[0], 1)

    def test_declared_length_must_match_the_received_body(self):
        client = self.reply(200, [{"id": MODEL}])
        response = client.getresponse.return_value
        response.getheader.side_effect = lambda h, default="": (
            str(len(response.read.return_value) + 1) if h == "Content-Length" else
            "application/json" if h == "Content-Type" else default
        )
        self.assertEqual(self.invoke(["cloud"])["state"], "invalid_response")
        response.read.assert_called_once()
        client.close.assert_called_once()

    def test_duplicate_content_lengths_are_rejected_before_reading(self):
        client = self.reply(200, [{"id": MODEL}])
        response = client.getresponse.return_value
        first = str(len(response.read.return_value))
        second = str(len(response.read.return_value) + 1)
        response.headers.get_all = Mock(
            side_effect=lambda name, default=None: (
                [first, second] if name == "Content-Length" else
                ["application/json"] if name == "Content-Type" else default
            )
        )
        response.getheader.side_effect = lambda h, default="": (
            first if h == "Content-Length" else
            "application/json" if h == "Content-Type" else default
        )
        self.assertEqual(self.invoke(["cloud"])["state"], "invalid_response")
        response.read.assert_not_called()
        client.close.assert_called_once()

    def test_overlong_content_length_is_rejected_before_reading(self):
        client = self.reply(200, [{"id": MODEL}])
        response = client.getresponse.return_value
        response.getheader.side_effect = lambda h, default="": (
            "1" * 5000 if h == "Content-Length" else
            "application/json" if h == "Content-Type" else default
        )
        self.assertEqual(self.invoke(["cloud"])["state"], "invalid_response")
        response.read.assert_not_called()

    def test_unsupported_transfer_encoding_is_rejected_before_reading(self):
        for encoding in ("gzip", "identity", "gzip, chunked"):
            client = self.reply(200, [{"id": MODEL}])
            response = client.getresponse.return_value
            response.getheader.side_effect = lambda h, default="": (
                encoding if h == "Transfer-Encoding" else
                "application/json" if h == "Content-Type" else default
            )
            self.assertEqual(self.invoke(["cloud"])["state"], "invalid_response")
            response.read.assert_not_called()
            client.close.assert_called_once()

    def test_duplicate_transfer_encodings_are_rejected_before_reading(self):
        client = self.reply(200, [{"id": MODEL}])
        response = client.getresponse.return_value
        response.headers.get_all = Mock(
            side_effect=lambda name, default=None: (
                ["chunked", "gzip"] if name == "Transfer-Encoding" else
                ["application/json"] if name == "Content-Type" else default
            )
        )
        response.getheader.side_effect = lambda h, default="": (
            "chunked" if h == "Transfer-Encoding" else
            "application/json" if h == "Content-Type" else default
        )
        self.assertEqual(self.invoke(["cloud"])["state"], "invalid_response")
        response.read.assert_not_called()
        client.close.assert_called_once()

    def test_conflicting_http_framing_is_rejected_before_reading(self):
        client = self.reply(200, [{"id": MODEL}])
        response = client.getresponse.return_value
        response.getheader.side_effect = lambda h, default="": (
            str(len(response.read.return_value)) if h == "Content-Length" else
            "chunked" if h == "Transfer-Encoding" else
            "application/json" if h == "Content-Type" else default
        )
        self.assertEqual(self.invoke(["cloud"])["state"], "invalid_response")
        response.read.assert_not_called()
        client.close.assert_called_once()

    def test_conflicting_response_and_declared_lengths_are_rejected_before_reading(self):
        client = self.reply(200, [{"id": MODEL}])
        response = client.getresponse.return_value
        response.length = len(response.read.return_value)
        response.getheader.side_effect = lambda h, default="": (
            str(response.length + 1) if h == "Content-Length" else
            "application/json" if h == "Content-Type" else default
        )
        self.assertEqual(self.invoke(["cloud"])["state"], "invalid_response")
        response.read.assert_not_called()
        client.close.assert_called_once()

    def test_malformed_content_length_is_rejected_before_reading(self):
        client = self.reply(200, [{"id": MODEL}])
        response = client.getresponse.return_value
        response.getheader.side_effect = {
            "Content-Type": "application/json",
            "Content-Length": "unknown",
        }.get
        self.assertEqual(self.invoke(["cloud"])["state"], "invalid_response")
        response.read.assert_not_called()

    def test_oversized_declared_length_is_rejected_before_reading(self):
        client = self.reply(200, [{"id": MODEL}])
        response = client.getresponse.return_value
        response.getheader.side_effect = lambda h, default="": (
            str(grok.LIMIT + 1) if h == "Content-Length" else
            "application/json" if h == "Content-Type" else default
        )
        self.assertEqual(self.invoke(["cloud"])["state"], "invalid_response")
        response.read.assert_not_called()

    def test_multiple_content_types_are_rejected_as_invalid_response(self):
        client = self.reply(200, [{"id": MODEL}])
        client.getresponse.return_value.getheader.side_effect = lambda h, default="": (
            "application/json; charset=utf-8, text/html" if h == "Content-Type" else default
        )
        self.assertEqual(self.invoke(["cloud"])["state"], "invalid_response")
        client.getresponse.return_value.read.assert_not_called()

    def test_duplicate_content_types_are_rejected_before_reading(self):
        client = self.reply(200, [{"id": MODEL}])
        response = client.getresponse.return_value
        response.headers.get_all = Mock(
            side_effect=lambda name, default=None: (
                ["application/json", "text/html"] if name == "Content-Type" else default
            )
        )
        response.getheader.side_effect = lambda h, default="": (
            "application/json" if h == "Content-Type" else default
        )
        self.assertEqual(self.invoke(["cloud"])["state"], "invalid_response")
        response.read.assert_not_called()
        client.close.assert_called_once()

    def test_identity_content_encoding_is_case_insensitive(self):
        client = self.reply(200, [{"id": MODEL}])

        def header(name, default=""):
            if name == "Content-Encoding":
                return "Identity"
            if name == "Content-Type":
                return "application/json"
            return default

        client.getresponse.return_value.getheader.side_effect = header
        result = self.invoke(["cloud"])
        self.assertEqual((result["state"], result["models"]), ("ok", [MODEL]))

    def test_a_cloud_key_removed_after_metadata_is_reported_as_missing(self):
        metadata = grok.metadata

        def snapshot():
            info = metadata()
            os.environ.pop(grok.KEY)
            return info

        with patch("grok.metadata", side_effect=snapshot):
            result = self.invoke(["cloud"])
        self.assertEqual((result["state"], result["models"]), ("missing", []))
        self.network.assert_not_called()

    def test_an_invalid_build_key_is_named_without_a_request(self):
        os.environ[grok.KEY] = "key with space"
        row = self.invoke(["cloud"])
        self.assertEqual((row["state"], row["cloud_key"]), ("invalid_key", True))
        self.network.assert_not_called()

    def test_whitespace_around_the_build_key_is_not_part_of_it(self):
        os.environ[grok.KEY] = " " + PRIVATE + "\r\n"
        client = self.reply(200, [{"id": MODEL}])
        self.assertEqual(self.invoke(["cloud"])["state"], "ok")
        sent = client.request.call_args.kwargs["headers"]
        self.assertEqual(sent["Authorization"], "Bearer " + PRIVATE)
        os.environ[grok.KEY] = "\r\n"
        result = self.invoke(["cloud"])
        self.assertEqual((result["state"], result["cloud_key"]), ("missing", False))

    def test_each_refusal_has_its_own_name_and_is_not_read(self):
        for status, expected in [
            (307, "failed"),
            (401, "unauthorized"),
            (403, "forbidden"),
            (408, "timeout"),
            (429, "rate_limited"),
            (500, "failed"),
            (504, "timeout"),
        ]:
            client = self.reply(status)
            self.assertEqual(self.invoke(["cloud"])["state"], expected)
            client.request.assert_called_once()
            client.getresponse.return_value.read.assert_not_called()

    def test_duplicate_keys_oversized_output_and_impossible_numbers_rejected(self):
        for raw in [
            b'{"items":[],"items":[]}',
            b'{"n":NaN}',
            b'{"n":' + b"1" * 25 + b"}",
            b" " * grok.LIMIT + b"{}",
        ]:
            with self.assertRaises(grok.Problem):
                grok.decode(raw)

    def test_complete_plan_word_survives_a_later_split_prefix(self):
        for scanner, word in ((grok.UsageScan, b"usage"), (grok.JsonScan, b"--json")):
            scan = scanner()
            scan.feed(b"  " + word + b"    plan plan")
            scan.feed(b"ning\n")
            self.assertTrue(scan.done())
            self.assertTrue(scan.end())

    def test_plan_prefix_does_not_launch_usage(self):
        split = grok.UsageScan()
        split.feed(b"  usage    plan")
        split.feed(b"ning\n")
        self.assertFalse(split.end())
        owned = grok.UsageScan()
        owned.feed(b"  usage    Print your plan's usage limit")
        self.assertTrue(owned.end())
        planted = grok.UsageScan()
        planted.feed(b"  usage    preplan\n")
        self.assertFalse(planted.end())
        whole = grok.UsageScan()
        whole.feed(b"  usage    Show the plan\n")
        self.assertTrue(whole.end())
        prefix = grok.JsonScan()
        prefix.feed(b"  --json   Print planning JSON\n")
        self.assertFalse(prefix.end())
        exact = grok.JsonScan()
        exact.feed(b"  --json   Print plan JSON\n")
        self.assertTrue(exact.end())
        payloads = {
            ("--version",): b"grok 1.0.0",
            ("--help",): b"  usage    Show planning\n",
            ("usage", "--help"): b"  --json   Print plan JSON\n",
            ("usage", "--json"): b"{}",
        }
        seen = []

        def spawn(command, **kwargs):
            seen.append(tuple(command[2:]))
            child = Mock()
            child.stdout = io.BytesIO(payloads[tuple(command[2:])])
            child.wait.return_value = 0
            return child

        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", side_effect=spawn),
            patch("grok.stop_child"),
        ):
            self.assertEqual(self.invoke(["inventory", "--usage"])["usage"], "unsupported")
        self.assertEqual(seen, [("--version",), ("--help",)])

    def test_help_scans_stop_after_finding_a_match(self):
        class Counted:
            def __init__(self, data):
                self.data = data
                self.steps = 0

            def __len__(self):
                return len(self.data)

            def find(self, needle, at=0):
                return self.data.find(needle, at)

            def __getitem__(self, at):
                self.steps += 1
                return self.data[at]

            def __iter__(self):
                for byte in self.data:
                    self.steps += 1
                    yield byte

        tail = b"x" * 4096
        usage_head = Counted(b"  usage    Show the plan\n" + tail)
        usage_tail = Counted(tail)
        usage = grok.UsageScan()
        usage.feed(usage_head)
        usage.feed(usage_tail)
        self.assertTrue(usage.end())
        self.assertLess(usage_head.steps, 32)
        self.assertEqual(usage_tail.steps, 0)

        json_head = Counted(b"  --json   Print plan JSON\n" + tail)
        json_tail = Counted(tail)
        json_scan = grok.JsonScan()
        json_scan.feed(json_head)
        json_scan.feed(json_tail)
        self.assertTrue(json_scan.end())
        self.assertLess(json_head.steps, 32)
        self.assertEqual(json_tail.steps, 0)

    def test_rejected_help_lines_are_jumped_not_walked(self):
        class Counted:
            # Counts each byte the scanner touches, by index or by iteration.
            def __init__(self, data):
                self.data = data
                self.steps = 0

            def __len__(self):
                return len(self.data)

            def find(self, needle, at=0):
                return self.data.find(needle, at)

            def __getitem__(self, at):
                self.steps += 1
                return self.data[at]

            def __iter__(self):
                for byte in self.data:
                    self.steps += 1
                    yield byte

        # A deep help: noise lines, then the plan line at the very end.
        line = b"  --verbose    Log every tool call with its input and output\n"
        noise = line * 2048
        walked = Counted(noise + b"  usage    Show the plan\n")
        scan = grok.UsageScan()
        scan.feed(walked)
        self.assertTrue(scan.done())
        self.assertLess(walked.steps * 10, len(noise))

    def test_long_help_words_are_jumped_not_walked(self):
        description = (b"x" * 31 + b" ") * 64 + b"plan"
        line = b"  usage    " + description + b"\n"
        scan = grok.UsageScan()
        with patch("grok.plan_step", wraps=grok.plan_step) as step:
            scan.feed(line[:24])
            scan.feed(line[24:])
        self.assertTrue(scan.end())
        self.assertLess(step.call_count * 10, len(description))

    def test_help_punctuation_gaps_are_jumped_not_walked(self):
        description = b"." * 2048 + b"plan"
        line = b"  usage    " + description + b"\n"
        scan = grok.UsageScan()
        with patch("grok.plan_step", wraps=grok.plan_step) as step:
            scan.feed(line[:24])
            scan.feed(line[24:])
        self.assertTrue(scan.end())
        self.assertLess(step.call_count * 10, len(description))

    def test_help_wide_column_gaps_are_jumped_not_walked(self):
        steps = [0]

        class Counted(bytes):
            def __getitem__(self, at):
                steps[0] += 1
                return super().__getitem__(at)

        padding = b" " * 4096
        line = Counted(b"  usage" + padding + b"plan\n")
        scan = grok.UsageScan()
        scan.feed(line)
        self.assertTrue(scan.end())
        self.assertLess(steps[0] * 10, len(padding))

    def test_help_wide_indentation_is_jumped_not_walked(self):
        steps = [0]

        class Counted(bytes):
            def __getitem__(self, at):
                steps[0] += 1
                return super().__getitem__(at)

        padding = b" " * 4096
        scan = grok.UsageScan()
        scan.feed(Counted(padding))
        scan.feed(Counted(b"usage    Show the plan\n"))
        self.assertTrue(scan.end())
        self.assertLess(steps[0] * 10, len(padding))

    def test_help_non_matching_lines_are_skipped_in_one_scan(self):
        steps = [0]

        class Counted(bytes):
            def __getitem__(self, at):
                steps[0] += 1
                return super().__getitem__(at)

        noise = b"  --verbose    Log every tool call\n" * 2048
        scan = grok.UsageScan()
        scan.feed(Counted(noise + b"  usage    Show the plan\n"))
        self.assertTrue(scan.done())
        self.assertLess(steps[0] * 10, 2048)

        steps[0] = 0
        split = grok.JsonScan()
        split.feed(Counted(noise + b"  --js"))
        split.feed(Counted(b"on   Print plan JSON\n"))
        self.assertTrue(split.done())
        self.assertLess(steps[0] * 10, 2048)

    def test_help_short_words_are_matched_without_walking_each_byte(self):
        description = (b"p " * 1024) + b"plan"
        line = b"  usage    " + description + b"\n"
        scan = grok.UsageScan()
        with patch("grok.plan_step", wraps=grok.plan_step) as step:
            scan.feed(line)
        self.assertTrue(scan.end())
        self.assertLess(step.call_count * 10, len(description))

    def test_help_short_words_without_newline_are_not_walked_byte_by_byte(self):
        description = (b"p " * 1024) + b"plan"
        scan = grok.UsageScan()
        with patch("grok.plan_step", wraps=grok.plan_step) as step:
            scan.feed(b"  usage    " + description)
        self.assertFalse(scan.done())
        self.assertTrue(scan.end())
        self.assertLess(step.call_count * 10, len(description))
        split = grok.UsageScan()
        split.feed(b"  usage    " + (b"p " * 1024) + b"pla")
        split.feed(b"n\n")
        self.assertTrue(split.done())

    def test_rejected_usage_lines_are_skipped_without_plan_scans(self):
        copies = 2048
        noise = b"  usage    Show the limit\n" * copies
        scan = grok.UsageScan()
        with patch("grok.PLAN_WORD", wraps=grok.PLAN_WORD) as word:
            scan.feed(noise + b"  usage    Show the plan\n")
        self.assertTrue(scan.done())
        self.assertLess(word.call_count * 10, copies)

    def test_help_tail_matches_are_not_scanned_again(self):
        for scanner, word in ((grok.UsageScan, b"usage"), (grok.JsonScan, b"--json")):
            scan = scanner()
            with (
                patch("grok.PLAN_WORD", wraps=grok.PLAN_WORD) as match,
                patch("grok.plan_step", wraps=grok.plan_step) as step,
            ):
                scan.feed(b"  " + word + b"    " + b"text " * 1024 + b"plan")
            self.assertTrue(scan.end())
            self.assertFalse(scan.done())
            match.assert_not_called()
            step.assert_not_called()
            scan.feed(b"ning\n")
            self.assertFalse(scan.end())
            scan.feed(b"  " + word + b"    plan\n")
            self.assertTrue(scan.done())

    def test_embedded_plan_at_the_chunk_tail_is_not_a_word(self):
        scan = grok.UsageScan()
        scan.feed(b"  usage    " + b"x" * 64 + b"plan ")
        self.assertFalse(scan.end())

    def test_help_fast_path_resets_at_newline_without_extra_token_scan(self):
        scan = grok.UsageScan()
        with patch("grok.TOKEN_START", wraps=grok.TOKEN_START) as start:
            scan.feed(b"  usage    p.\n  other    plan\n")
        self.assertFalse(scan.end())
        start.assert_not_called()
        multi = grok.UsageScan()
        multi.feed(b"  usage    p..\n  other    plan\n")
        self.assertFalse(multi.end())

    def test_help_probes_stop_reading_at_the_flag_line(self):
        class Pipe(io.BytesIO):
            def __init__(self, raw):
                super().__init__(raw)
                self.reads = 0

            def read(self, size=-1):
                self.reads += 1
                return super().read(size)

            def read1(self, size=-1):
                return self.read(size)

        # The flag line comes first, so one chunk holds all the evidence.
        payloads = {
            ("--version",): b"grok 1.0.0",
            ("--help",): b"  usage    Show the plan\n" + b"x" * (120 * 1024),
            ("usage", "--help"): b"  --json   Print plan JSON\n" + b"x" * (120 * 1024),
            ("usage", "--json"): b"{}",
        }
        children = []

        def spawn(command, **kwargs):
            child = Mock()
            child.stdout = Pipe(payloads[tuple(command[2:])])
            child.wait.return_value = 0
            children.append(child)
            return child

        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", side_effect=spawn),
            patch("grok.stop_child"),
        ):
            self.assertEqual(self.invoke(["inventory", "--usage"])["usage"], "unrecognized")
        self.assertEqual(len(children), 4)
        self.assertEqual([children[1].stdout.reads, children[2].stdout.reads], [1, 1])

    def test_help_scans_do_not_wait_for_a_full_chunk(self):
        class Pipe(io.BytesIO):
            def read(self, size=-1):
                time.sleep(1)
                return super().read(size)

            def read1(self, size=-1):
                return super().read(size)

        child = Mock()
        child.stdout = Pipe(b"  usage    Show the plan\n")
        child.wait.return_value = 0
        deadline = time.monotonic() + 0.5
        with (
            patch("grok.subprocess.Popen", return_value=child),
            patch("grok.stop_child"),
        ):
            scan = grok.UsageScan()
            self.assertTrue(
                grok.local_scan("grok", (), str(self.root), {}, deadline, scan)
            )

    def test_json_help_plan_scan_starts_at_the_flag_line(self):
        noise = b"  --verbose  Make noise\n" * 128
        scan = grok.JsonScan()
        with patch("grok.plan_step", wraps=grok.plan_step) as step:
            scan.feed(noise + b"  --json   Print plan JSON\n")
        self.assertTrue(scan.end())
        self.assertLess(step.call_count, 32)

    def test_capitalized_plan_in_help_output_is_recognized(self):
        usage = grok.UsageScan()
        usage.feed(b"  usage    Plan usage\n")
        self.assertTrue(usage.end())
        prefix = grok.UsageScan()
        prefix.feed(b"  usage    Planning\n")
        self.assertFalse(prefix.end())
        json_scan = grok.JsonScan()
        json_scan.feed(b"  --json   Print Plan JSON\n")
        self.assertTrue(json_scan.end())

    def test_oversized_help_scan_is_named_oversized(self):
        child = Mock()
        child.stdout = io.BytesIO(b"x" * (128 * 1024 + 1))
        child.wait.return_value = 0
        deadline = time.monotonic() + 5
        with (
            patch("grok.subprocess.Popen", return_value=child),
            patch("grok.stop_child"),
        ):
            with self.assertRaises(grok.Problem) as caught:
                grok.local_scan(
                    "grok", (), str(self.root), {}, deadline, grok.UsageScan()
                )
        self.assertEqual(str(caught.exception), "oversized")

    def test_oversized_help_output_is_rejected_even_at_match_boundary(self):
        line = b"  usage    Show the plan\n"
        padding = b"x" * (128 * 1024 - len(line)) + b"\n"
        payloads = {
            ("--version",): b"grok 1.0.0",
            ("--help",): padding + line,
            ("usage", "--help"): b"  --json   Print plan JSON\n",
            ("usage", "--json"): b"{}",
        }
        seen = []

        def spawn(command, **kwargs):
            seen.append(tuple(command[2:]))
            child = Mock()
            child.stdout = io.BytesIO(payloads[tuple(command[2:])])
            child.wait.return_value = 0
            return child

        name = "grok.exe" if grok.WINDOWS else "grok"
        with patch("grok.shutil.which", return_value=str(self.root / name)):
            with patch("grok.subprocess.Popen", side_effect=spawn):
                with patch("grok.stop_child"):
                    result = self.invoke(["inventory", "--usage"])
        self.assertEqual((result["cli"], result["usage"]), ("ok", "invalid_response"))
        self.assertEqual(seen, [("--version",), ("--help",)])

    def test_a_failed_help_probe_is_reported_as_unsupported(self):
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        payloads = {
            ("--version",): b"grok 1.0.0",
            ("--help",): b"no usage command\n",
        }

        def spawn(command, **kwargs):
            child = Mock()
            child.stdout = io.BytesIO(payloads[tuple(command[2:])])
            child.wait.return_value = 0 if command[2] == "--version" else 1
            return child

        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", side_effect=spawn),
            patch("grok.stop_child"),
        ):
            result = self.invoke(["inventory", "--usage"])
        self.assertEqual((result["cli"], result["usage"]), ("ok", "unsupported"))

    def test_failed_usage_probe_is_reported_as_invalid_response(self):
        name = "grok.exe" if grok.WINDOWS else "grok"
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.local_command", return_value=b"grok 1.0.0"),
            patch("grok.local_scan", side_effect=grok.Problem("invalid_response")),
        ):
            result = self.invoke(["inventory", "--usage"])
        self.assertEqual((result["cli"], result["usage"]), ("ok", "invalid_response"))

    def test_a_failed_usage_command_is_not_reported_as_a_bad_reply(self):
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        outputs = [(b"grok 1.0.0", 0), (b"", 1)]

        def spawn(command, **kwargs):
            raw, status = outputs.pop(0)
            child = Mock()
            child.stdout = io.BytesIO(raw)
            child.wait.return_value = status
            return child

        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", side_effect=spawn),
            patch("grok.local_scan", return_value=True),
            patch("grok.stop_child"),
        ):
            result = self.invoke(["inventory", "--usage"])
        self.assertEqual((result["cli"], result["usage"]), ("ok", "failed"))

    def test_probe_leftovers_do_not_reach_the_signed_in_command(self):
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        seen = []

        def spawn(command, cwd, env, **kwargs):
            seen.append(os.listdir(cwd))
            Path(env["HOME"], "left-behind").write_text("")
            child = Mock()
            child.stdout = io.BytesIO(b"grok 1.0.0" if command[2] == "--version" else b"{}")
            child.wait.return_value = 0
            return child

        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", side_effect=spawn),
            patch("grok.local_scan", return_value=True),
            patch("grok.stop_child"),
        ):
            result = self.invoke(["inventory", "--usage"])
        self.assertEqual(result["usage"], "unrecognized")
        self.assertEqual(seen, [[], []])

    def test_malformed_usage_json_is_reported_as_invalid_response(self):
        name = "grok.exe" if grok.WINDOWS else "grok"
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.local_command", side_effect=[b"grok 1.0.0", b"{broken"]),
            patch("grok.local_scan", return_value=True),
        ):
            result = self.invoke(["inventory", "--usage"])
        self.assertEqual((result["cli"], result["usage"]), ("ok", "invalid_response"))

    def test_a_failed_version_probe_is_reported_as_unsupported(self):
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)

        def spawn(command, **kwargs):
            child = Mock()
            child.stdout = io.BytesIO(b"grok 1.0.0\n")
            child.wait.return_value = 1
            return child

        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", side_effect=spawn),
            patch("grok.stop_child"),
        ):
            dry = self.invoke(["inventory"])
            full = self.invoke(["inventory", "--usage"])
        self.assertEqual((dry["cli"], dry["usage"]), ("unsupported", "offline"))
        self.assertEqual((full["cli"], full["usage"]), ("unsupported", "unsupported"))

    def test_oversized_version_output_is_reported_as_unsupported(self):
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        name = "grok.exe" if grok.WINDOWS else "grok"

        def spawn(command, **kwargs):
            child = Mock()
            child.stdout = io.BytesIO(b"x" * (128 * 1024 + 1))
            child.wait.return_value = 0
            return child

        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", side_effect=spawn),
            patch("grok.stop_child"),
        ):
            dry = self.invoke(["inventory"])
            full = self.invoke(["inventory", "--usage"])
        self.assertEqual((dry["cli"], dry["usage"]), ("unsupported", "offline"))
        self.assertEqual((full["cli"], full["usage"]), ("unsupported", "unsupported"))

    def test_oversized_usage_json_is_reported_as_invalid_response(self):
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        outputs = [b"grok 1.0.0", b" " * (128 * 1024) + b"{}"]

        def spawn(command, **kwargs):
            child = Mock()
            child.stdout = io.BytesIO(outputs.pop(0))
            child.wait.return_value = 0
            return child

        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", side_effect=spawn),
            patch("grok.local_scan", return_value=True),
            patch("grok.stop_child"),
        ):
            result = self.invoke(["inventory", "--usage"])
        self.assertEqual((result["cli"], result["usage"]), ("ok", "invalid_response"))

    def test_usage_probe_rejects_a_home_that_is_not_a_directory(self):
        file_home = self.root / "file-home"
        file_home.write_text("")
        os.environ["HOME"] = str(file_home)
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.local_command", return_value=b"grok 1.0.0") as run,
            patch("grok.local_scan", return_value=True),
        ):
            result = self.invoke(["inventory", "--usage"])
        self.assertEqual((result["cli"], result["usage"]), ("ok", "missing_home"))
        run.assert_called_once()

    def test_usage_probe_rejects_an_unnormalized_home(self):
        sub = self.root / "sub"
        sub.mkdir()
        os.environ["HOME"] = os.path.join(str(sub), os.pardir)
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.local_command", return_value=b"grok 1.0.0") as run,
            patch("grok.local_scan", return_value=True),
        ):
            result = self.invoke(["inventory", "--usage"])
        self.assertEqual((result["cli"], result["usage"]), ("ok", "missing_home"))
        run.assert_called_once()

    def test_usage_probe_reports_a_missing_home(self):
        os.environ.pop("HOME")
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.local_command", return_value=b"grok 1.0.0") as run,
            patch("grok.local_scan", return_value=True),
        ):
            result = self.invoke(["inventory", "--usage"])
        self.assertEqual((result["cli"], result["usage"]), ("ok", "missing_home"))
        run.assert_called_once()

    def test_missing_home_skips_usage_help_probes(self):
        os.environ.pop("HOME")
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.local_command", return_value=b"grok 1.0.0") as run,
            patch("grok.local_scan", return_value=True) as scan,
        ):
            result = self.invoke(["inventory", "--usage"])
        self.assertEqual((result["cli"], result["usage"]), ("ok", "missing_home"))
        run.assert_called_once()
        scan.assert_not_called()

    def test_a_plain_home_skips_path_parsing(self):
        if grok.WINDOWS:
            self.skipTest("the SYSTEMROOT check parses a path")
        with (
            patch("grok.shutil.which", return_value=str(self.root / "grok")),
            patch("grok.local_command", side_effect=[b"grok 1.0.0", b"{}"]),
            patch("grok.local_scan", return_value=True),
            patch("grok.Path", wraps=Path) as path,
        ):
            result = self.invoke(["inventory", "--usage"])
        self.assertEqual(result["usage"], "unrecognized")
        path.assert_not_called()

    def test_userprofile_outranks_home_on_windows(self):
        shadow = self.root / "shadow"
        shadow.mkdir()
        os.environ["HOME"] = str(shadow)
        os.environ["USERPROFILE"] = str(self.root)
        os.environ["SYSTEMROOT"] = str(self.root)
        with (
            patch.object(grok, "WINDOWS", True),
            patch("grok.shutil.which", return_value=str(self.root / "grok.exe")),
            patch("grok.local_command", side_effect=[b"grok 1.0.0", b"{}"]) as run,
            patch("grok.local_scan", return_value=True),
        ):
            result = self.invoke(["inventory", "--usage"])
        self.assertEqual(result["usage"], "unrecognized")
        env = run.call_args.args[3]
        self.assertEqual(
            (env["HOME"], env["USERPROFILE"]), (str(self.root), str(self.root))
        )

    def test_relative_home_on_windows_falls_back_to_userprofile(self):
        os.environ["HOME"] = "relative"
        os.environ["USERPROFILE"] = str(self.root)
        os.environ["SYSTEMROOT"] = str(self.root)
        with (
            patch.object(grok, "WINDOWS", True),
            patch("grok.shutil.which", return_value=str(self.root / "grok.exe")),
            patch("grok.local_command", side_effect=[b"grok 1.0.0", b"{}"]) as run,
            patch("grok.local_scan", return_value=True),
        ):
            result = self.invoke(["inventory", "--usage"])
        self.assertEqual(result["usage"], "unrecognized")
        env = run.call_args.args[3]
        self.assertEqual((env["HOME"], env["USERPROFILE"]), (str(self.root), str(self.root)))

    def test_unnormalized_systemroot_on_windows_is_rejected(self):
        child = self.root / "child"
        child.mkdir()
        os.environ["SYSTEMROOT"] = os.path.join(str(child), os.pardir)
        with (
            patch.object(grok, "WINDOWS", True),
            patch("grok.shutil.which", return_value=str(self.root / "grok.exe")),
            patch("grok.local_command", return_value=b"grok 1.0.0") as run,
        ):
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "missing_systemroot")
        run.assert_not_called()

    def test_relative_systemroot_on_windows_is_rejected(self):
        os.environ["SYSTEMROOT"] = "relative"
        with (
            patch.object(grok, "WINDOWS", True),
            patch("grok.shutil.which", return_value=str(self.root / "grok.exe")),
            patch("grok.local_command", return_value=b"grok 1.0.0") as run,
        ):
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "missing_systemroot")
        run.assert_not_called()

    def test_non_directory_systemroot_on_windows_is_rejected(self):
        file_root = self.root / "systemroot-file"
        file_root.write_text("")
        os.environ["SYSTEMROOT"] = str(file_root)
        with (
            patch.object(grok, "WINDOWS", True),
            patch("grok.shutil.which", return_value=str(self.root / "grok.exe")),
            patch("grok.local_command", return_value=b"grok 1.0.0") as run,
        ):
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "missing_systemroot")
        run.assert_not_called()

    def test_missing_systemroot_on_windows_is_named(self):
        os.environ.pop("SYSTEMROOT", None)
        with (
            patch.object(grok, "WINDOWS", True),
            patch("grok.shutil.which", return_value=str(self.root / "grok.exe")),
            patch("grok.local_command", return_value=b"grok 1.0.0") as run,
        ):
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "missing_systemroot")
        run.assert_not_called()

    def test_prose_that_starts_with_usage_is_not_the_usage_command(self):
        prose = grok.UsageScan()
        prose.feed(b"      usage of your plan counts against the weekly limit\n")
        self.assertFalse(prose.end())
        tabbed = grok.UsageScan()
        tabbed.feed(b"  usage\tShow the plan\n")
        self.assertTrue(tabbed.end())

    def test_a_cli_that_cannot_be_launched_is_missing(self):
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", side_effect=FileNotFoundError()),
        ):
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "missing")

    def test_a_cli_without_execute_permission_is_missing(self):
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", side_effect=PermissionError()),
        ):
            result = self.invoke(["inventory"])
        self.assertEqual(result["cli"], "missing")

    def test_a_cli_launch_timeout_is_reported_as_timeout(self):
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", side_effect=TimeoutError()),
        ):
            dry = self.invoke(["inventory"])
            full = self.invoke(["inventory", "--usage"])
        self.assertEqual((dry["cli"], dry["usage"]), ("timeout", "offline"))
        self.assertEqual((full["cli"], full["usage"]), ("timeout", "timeout"))

    def test_a_broken_cli_output_pipe_is_reported_as_unsupported(self):
        class Pipe(io.BytesIO):
            def read(self, size=-1):
                raise OSError("broken output pipe")

        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        name = "grok.exe" if grok.WINDOWS else "grok"

        def spawn(command, **kwargs):
            child = Mock()
            child.stdout = Pipe()
            return child

        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", side_effect=spawn),
            patch("grok.stop_child") as stop,
        ):
            dry = self.invoke(["inventory"])
            full = self.invoke(["inventory", "--usage"])
        self.assertEqual((dry["cli"], dry["usage"]), ("unsupported", "offline"))
        self.assertEqual((full["cli"], full["usage"]), ("unsupported", "unsupported"))
        self.assertEqual(stop.call_count, 2)

    def test_a_cli_with_a_bad_executable_format_is_unsupported(self):
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", side_effect=OSError("exec format error")),
        ):
            dry = self.invoke(["inventory"])
            full = self.invoke(["inventory", "--usage"])
        self.assertEqual((dry["cli"], dry["usage"]), ("unsupported", "offline"))
        self.assertEqual((full["cli"], full["usage"]), ("unsupported", "unsupported"))

    def test_a_windows_cli_resolving_outside_exe_is_unsupported(self):
        os.environ["SYSTEMROOT"] = str(self.root)
        with (
            patch.object(grok, "WINDOWS", True),
            patch("grok.shutil.which", return_value=str(self.root / "grok.exe")),
            patch("grok.os.path.realpath", return_value=str(self.root / "grok.cmd")),
            patch("grok.local_command", return_value=b"grok 1.0.0") as run,
        ):
            dry = self.invoke(["inventory"])
            full = self.invoke(["inventory", "--usage"])
        self.assertEqual((dry["cli"], dry["usage"]), ("unsupported", "offline"))
        self.assertEqual((full["cli"], full["usage"]), ("unsupported", "unsupported"))
        run.assert_not_called()

    def test_a_cli_that_disappears_during_usage_clears_cli_version(self):
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        name = "grok.exe" if grok.WINDOWS else "grok"
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.local_command", return_value=b"grok 1.0.0"),
            patch("grok.subprocess.Popen", side_effect=FileNotFoundError()),
        ):
            result = self.invoke(["inventory", "--usage"])
        self.assertEqual(
            (result["cli"], result["cli_version"], result["usage"]),
            ("missing", None, "missing"),
        )

    def test_local_probes_allow_the_remaining_deadline_for_exit(self):
        def wait(timeout):
            if timeout <= 1:
                raise subprocess.TimeoutExpired("grok", timeout)
            return 0

        with patch("grok.stop_child"):
            for scan in (None, grok.UsageScan()):
                child = Mock()
                child.stdout = io.BytesIO(b"no matching help\n")
                child.wait.side_effect = wait
                with patch("grok.subprocess.Popen", return_value=child):
                    deadline = time.monotonic() + 5
                    if scan is None:
                        self.assertEqual(
                            grok.local_command("grok", (), str(self.root), {}, deadline),
                            b"no matching help\n",
                        )
                    else:
                        self.assertFalse(
                            grok.local_scan("grok", (), str(self.root), {}, deadline, scan)
                        )

    def test_an_expired_deadline_does_not_start_background_work(self):
        with patch("grok.background") as background:
            for seconds in (0, -1):
                with self.assertRaises(concurrent.futures.TimeoutError):
                    grok.bounded(Mock(), seconds)
        background.assert_not_called()

    def test_a_stalled_local_cli_is_reported_as_timeout(self):
        if grok.WINDOWS:
            os.environ["SYSTEMROOT"] = str(self.root)
        name = "grok.exe" if grok.WINDOWS else "grok"
        child = Mock()
        child.stdout = io.BytesIO(b"")
        future = Mock()
        future.result.side_effect = concurrent.futures.TimeoutError()
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", return_value=child),
            patch("grok.background", return_value=future),
            patch("grok.stop_child"),
        ):
            dry = self.invoke(["inventory"])
            self.assertEqual((dry["cli"], dry["usage"]), ("timeout", "offline"))
            full = self.invoke(["inventory", "--usage"])
            self.assertEqual((full["cli"], full["usage"]), ("timeout", "timeout"))
        with (
            patch("grok.shutil.which", return_value=str(self.root / name)),
            patch("grok.subprocess.Popen", return_value=child),
            patch(
                "grok.background",
                side_effect=[Mock(result=Mock(return_value=b"grok 1.0.0")), future],
            ),
            patch("grok.local_scan", return_value=True),
            patch("grok.stop_child"),
        ):
            usage = self.invoke(["inventory", "--usage"])
            self.assertEqual((usage["cli"], usage["usage"]), ("ok", "timeout"))

    def test_cloud_decoder_value_errors_are_invalid_responses(self):
        client = self.reply(200, [{"id": MODEL}])
        with patch("grok.decode", side_effect=ValueError("bad input")):
            self.assertEqual(
                self.invoke(["cloud"])["state"], "invalid_response"
            )
        client.request.assert_called_once()

    def test_duplicate_cloud_model_prefixes_are_checked_once(self):
        checks = []

        class Model(str):
            def startswith(self, prefixes):
                checks.append(self)
                return super().startswith(prefixes)

        items = [{"id": Model(MODEL)} for _ in range(100)]
        with patch("grok.exchange", return_value={"items": items}):
            result = self.invoke(["cloud"])
        self.assertEqual((result["state"], result["models"]), ("ok", [MODEL]))
        self.assertEqual(len(checks), 1)
        self.network.assert_not_called()

    def test_duplicate_cloud_models_are_matched_once(self):
        client = self.reply(200, [{"id": MODEL}] * 100)
        with patch("grok.re.fullmatch", wraps=grok.re.fullmatch) as match:
            result = self.invoke(["cloud"])
        self.assertEqual((result["state"], result["models"]), ("ok", [MODEL]))
        self.assertLess(match.call_count, 10)
        client.request.assert_called_once()

    def test_unrelated_cloud_model_prefixes_skip_the_model_regex(self):
        items = [{"id": f"other-{index}"} for index in range(100)]
        client = self.reply(200, items)
        with patch("grok.re.fullmatch", wraps=grok.re.fullmatch) as match:
            result = self.invoke(["cloud"])
        self.assertEqual((result["state"], result["models"]), ("ok", []))
        uses = [call for call in match.call_args_list if call.args[0] == grok.MODEL]
        self.assertEqual(len(uses), 0)
        client.request.assert_called_once()

    def test_unrelated_cloud_models_keep_no_deduplication_entries(self):
        retained = []

        def tracked_set():
            values = set()
            retained.append(values)
            return values

        client = self.reply(200, [{"id": f"other-{index}"} for index in range(100)])
        with patch("grok.set", side_effect=tracked_set, create=True):
            result = self.invoke(["cloud"])
        self.assertEqual((result["state"], result["models"]), ("ok", []))
        self.assertEqual(len(retained), 2)
        self.assertEqual(sum(len(values) for values in retained), 0)
        client.request.assert_called_once()

    def test_duplicate_unmatched_cloud_models_are_scanned_once(self):
        client = self.reply(200, [{"id": "claude-4.6-sonnet-thinking"}] * 100)
        with patch("grok.re.fullmatch", wraps=grok.re.fullmatch) as match:
            result = self.invoke(["cloud"])
        self.assertEqual((result["state"], result["models"]), ("ok", []))
        self.assertLess(match.call_count, 10)
        client.request.assert_called_once()

    def test_excess_cloud_models_stop_scanning_at_the_limit(self):
        items = [{"id": f"grok-{index}"} for index in range(1, 513)]
        client = self.reply(200, items)
        with patch("grok.re.fullmatch", wraps=grok.re.fullmatch) as match:
            result = self.invoke(["cloud"])
        self.assertEqual((result["state"], result["models"]), ("invalid_response", []))
        self.assertLess(match.call_count, 200)
        client.request.assert_called_once()

    def test_a_stalled_cloud_connection_is_reported_as_timeout(self):
        for error in (TimeoutError(), concurrent.futures.TimeoutError()):
            future = Mock()
            future.result.side_effect = error
            with patch("grok.background", return_value=future):
                self.assertEqual(self.invoke(["cloud"])["state"], "timeout")

    def test_a_socket_timeout_is_reported_as_timeout(self):
        class LegacySocketTimeout(OSError):
            pass

        for timeout_type in (socket.timeout, LegacySocketTimeout):
            client = self.reply(200, [{"id": MODEL}])
            client.request.side_effect = timeout_type("timed out")
            with patch.object(grok.socket, "timeout", timeout_type):
                self.assertEqual(self.invoke(["cloud"])["state"], "timeout")

    def test_a_closed_cloud_connection_is_reported_as_offline(self):
        client = self.reply(200, [{"id": MODEL}])
        client.request.side_effect = OSError("unreachable")
        self.assertEqual(self.invoke(["cloud"])["state"], "offline")

    def test_truncated_cloud_http_response_is_reported_as_invalid_response(self):
        client = self.reply(200, [{"id": MODEL}])
        client.getresponse.return_value.read.side_effect = (
            grok.http.client.IncompleteRead(b"{")
        )
        self.assertEqual(self.invoke(["cloud"])["state"], "invalid_response")

    def test_an_interrupted_write_returns_an_error_without_a_traceback(self):
        class Pipe(io.StringIO):
            def write(self, text):
                raise BrokenPipeError("closed")

        os.environ.pop(grok.KEY)
        err = io.StringIO()
        pipe = Pipe()
        with redirect_stdout(pipe), redirect_stderr(err):
            self.assertEqual(grok.main(["cloud"]), 1)
        self.assertEqual(err.getvalue(), "")
        self.assertTrue(pipe.closed)


if __name__ == "__main__":
    unittest.main()
