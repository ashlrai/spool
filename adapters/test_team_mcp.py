"""Read-only by default. Native tests use a fresh, entirely offline team."""

import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import team_mcp as m


ENGINE = os.environ.get("SPOOL_BIN")
SCOPE = "a" * 64
META = {m.NAMESPACE + "protocolVersion": m.VERSION, m.NAMESPACE + "clientCapabilities": {}}
CLIENT = dict(name="test", version="1")


def request(index, method, modern=True, **params):
    if modern:
        params["_meta"] = META
    return dict(jsonrpc="2.0", id=index, method=method, params=params)


def call(index, op, modern=True, **args):
    return request(index, "tools/call", modern, name="spool_team_" + op, arguments=args)


def proposal(index, op, **args):
    return request(index, "tools/call", name="spool_proposal_" + op, arguments=args)


def frames(*items):
    return b"".join((m.encode(item) if not isinstance(item, bytes) else item) + b"\n" for item in items)


class Wire(unittest.TestCase):
    def setUp(self):
        self.native = SimpleNamespace(actor="alice", contribute=False, call=Mock(return_value={"ok": True}))

    def exchange(self, *commands, structured=False):
        stream = io.BytesIO()
        m.Server(self.native, stream, structured).serve(io.BytesIO(frames(*commands)))
        return [json.loads(line) for line in stream.getvalue().splitlines()]

    def test_modern_discovery_stateless_metadata_and_read_only(self):
        discover, listing, refusal, inbox = self.exchange(
            request(1, "server/discover"), request(2, "tools/list"),
            call(3, "send", to="bob", id="hello", text="PRIVATE"),
            call("inbox", "inbox"))
        for packet in (discover, listing):
            result = packet["result"]
            self.assertEqual(result["cacheScope"], "private")
            self.assertEqual(result["ttlMs"], 0)
            self.assertEqual(result["resultType"], "complete")
        self.assertEqual(discover["result"]["supportedVersions"][0], "2026-07-28")
        self.assertEqual(discover["result"]["capabilities"], {"tools": {}})
        catalog = listing["result"]["tools"]
        self.assertEqual([t["name"] for t in catalog],
                         ["spool_team_brief", "spool_team_inbox", "spool_docs", "spool_changelog"])
        for tool in catalog:
            self.assertTrue(tool["annotations"]["readOnlyHint"])
            self.assertFalse(tool["annotations"]["openWorldHint"])
            self.assertFalse(tool["inputSchema"]["additionalProperties"])
        self.assertEqual(refusal["error"]["code"], -32602)
        self.assertNotIn("PRIVATE", str(refusal))
        self.assertNotIn("structuredContent", inbox["result"])
        self.assertEqual(inbox["id"], "inbox")
        self.assertEqual(inbox["result"]["resultType"], "complete")
        self.assertEqual(self.native.call.call_count, 1)

    def test_static_tool_list_is_copied_once_not_once_per_request(self):
        class Counted(dict):
            def __init__(self, items):
                super().__init__(items)
                self.scans = 0

            def values(self):
                self.scans += 1
                return super().values()

        made = []
        real_tools = m.tools

        def counted(*args):
            catalog = Counted(real_tools(*args))
            made.append(catalog)
            return catalog

        stream = io.BytesIO()
        with patch.object(m, "tools", counted):
            server = m.Server(self.native, stream)
        server.serve(io.BytesIO(frames(*(request(i, "ping") for i in range(12)))))
        self.assertEqual(len(stream.getvalue().splitlines()), 12)
        self.assertEqual(made[0].scans, 1)

    def test_proposal_tools_are_scoped_and_mutually_exclusive(self):
        self.native.contribute = True
        team = self.exchange(proposal(1, "request"), proposal(2, "submit"))
        self.assertTrue(all(p["error"]["code"] == -32602 for p in team))
        self.native.call.assert_not_called()
        self.native.proposal = "repair"
        for write in (False, True):
            self.native.contribute = write
            listing, *denied = self.exchange(request(1, "tools/list"),
                                             *(request(i+2, "tools/call", name=op) for i, op in enumerate(m.TOOLS)))
            self.assertTrue(all(p["error"]["code"] == -32602 for p in denied))
            self.assertEqual(listing["result"]["_meta"][m.NAMESPACE+"serverInfo"]["name"], "spool-proposal")
            available = listing["result"]["tools"]
            self.assertEqual([t["name"] for t in available],
                             ["spool_proposal_request"] + ["spool_proposal_submit"] * write)
            self.assertTrue(available[0]["annotations"]["readOnlyHint"])
            self.assertEqual(available[0]["inputSchema"]["properties"], {})
            self.assertTrue(all(t["inputSchema"]["additionalProperties"] is False for t in available))
            if write:
                self.assertFalse(available[1]["annotations"]["readOnlyHint"])
                self.assertTrue(available[1]["annotations"]["idempotentHint"])
                self.assertEqual(available[1]["inputSchema"]["required"], ["request_sha256", "edits"])
            else:
                [blocked] = self.exchange(proposal(44, "submit", request_sha256=SCOPE, edits={"a":"b"}))
                self.assertEqual(blocked["error"]["code"], -32602)
        self.native.call.assert_not_called()
        [hello] = self.exchange(request(1, "initialize", False, protocolVersion=m.LEGACY[0],
                                        clientInfo=CLIENT, capabilities={}))
        self.assertEqual(hello["result"]["serverInfo"]["name"], "spool-proposal")
        [read] = self.exchange(proposal(2, "request"), structured=True)
        self.assertEqual(read["result"]["structuredContent"], {"ok": True})
        self.native.call.assert_called_once()

    def test_proposal_only_passes_bound_names_and_sends_exact_edits_on_stdin(self):
        self.native.proposal, self.native.contribute = "repair", True
        changes = dict(request_sha256=SCOPE, edits={"src/π file.txt":"PRIVATE\r\n--agent other\n", "foo":""})
        cmd = ["proposal", "request", "--agent", "alice", "--id", "repair"]
        self.assertEqual(m.arguments("spool_proposal_request", {}, "alice", "repair"), (cmd, b""))
        args, body = m.arguments("spool_proposal_submit", changes, "alice", "repair")
        self.assertEqual(args, ["proposal", "submit", *cmd[2:], "--mcp"])
        self.assertEqual(m.decode(body), dict(version=1, **changes))
        bad = [
            {}, {"request_sha256":SCOPE}, dict(changes, request_sha256="A"*64),
            dict(changes, id="other"), dict(changes, verify=["PRIVATE"]), dict(changes, agent="other"),
            *(dict(changes, edits=edits) for edits in
              [None, [], {}, {"src/a":False}, {"x":"", "X":""}, {str(i):"" for i in range(129)},
               {"a":"\rhidden"}, {"a":"\x00"}, {"a":"\u202Etext"}, {"a":"\x7f"}]),
            *(dict(changes, edits={name:"PRIVATE"}) for name in
              ["", ".", "src/./a", "/tmp/foo", "../src", "src//a", ".git/index", "src/.GIT/config",
               "C:/Windows", "aux.txt", "dir/coM².txt", "a /b", "src/a.", "foo*", "C:\\tmp", "\\\\pc\\share", "dir/", "nul\x00", "bad\nname"]),
        ]
        replies = self.exchange(proposal(1, "request", id="other"),
                                *(proposal(i+2, "submit", **fields) for i, fields in enumerate(bad)))
        self.assertTrue(all(p["result"]["isError"] for p in replies))
        self.assertNotIn("PRIVATE", str(replies))
        raw = m.encode(proposal(2, "submit", **changes))
        repeated = raw.replace(b'"foo":""', b'"foo":"PRIVATE","foo":""')
        oversized = raw.replace(b"PRIVATE", b"x" * m.FRAME_LIMIT)
        for packet in self.exchange(repeated, oversized):
            self.assertEqual(packet["error"]["code"], -32700)
        self.native.call.assert_not_called()

    def test_proposal_paths_cannot_reach_git_by_its_windows_short_name(self):
        self.native.proposal, self.native.contribute = "repair", True
        replies = self.exchange(*(proposal(i, "submit", request_sha256=SCOPE, edits={path: "new"})
                                  for i, path in enumerate(["git~1/config", "src/GIT~1/hooks/pre-commit"])))
        self.assertEqual([p["result"]["isError"] for p in replies], [True] * 2)
        self.native.call.assert_not_called()
        m.source_map({"src/git.txt": "", "git~10": ""})

    def test_proposal_paths_cannot_hide_git_on_hfs(self):
        for mark in "\u200c\u200d\u206a\u206b\u206c\u206d\u206e\u206f\ufeff":
            with self.subTest(mark=mark), self.assertRaises(ValueError):
                m.source_map({f"src/.g{mark}it/config": "new"})
        edits = {"src/a\u200db.txt": "\ufeffnew"}
        _, body = m.arguments("spool_proposal_submit", dict(request_sha256=SCOPE, edits=edits), "alice", "repair")
        self.assertEqual(m.decode(body)["edits"], edits)

    def test_an_answer_can_delete_a_file(self):
        self.native.proposal, self.native.contribute = "repair", True
        [listing] = self.exchange(request(1, "tools/list"))
        [submit] = [t for t in listing["result"]["tools"] if t["name"] == "spool_proposal_submit"]
        edits = submit["inputSchema"]["properties"]["edits"]
        self.assertEqual(edits["additionalProperties"], {"type": ["string", "null"]})
        self.assertIn("null deletes the file", edits["description"])
        fields = dict(request_sha256=SCOPE, edits={"old.txt": None, "new.txt": "text"})
        [sent] = self.exchange(proposal(2, "submit", **fields))
        self.assertFalse(sent["result"]["isError"])
        _, body = m.arguments("spool_proposal_submit", fields, "alice", "repair")
        self.assertEqual(m.decode(body), dict(version=1, **fields))
        # A file of the request always has its text.
        with self.assertRaises(ValueError):
            m.source_map({"old.txt": None})

    def test_proposal_paths_reject_equivalent_unicode_spellings(self):
        self.native.proposal, self.native.contribute = "repair", True
        edits = {"src/caf\u00e9": "one", "src/cafe\u0301": "two"}
        [refused] = self.exchange(proposal(1, "submit", request_sha256=SCOPE, edits=edits))
        self.assertTrue(refused["result"]["isError"])
        self.native.call.assert_not_called()
        m.source_map({"src/cafe": "", "src/cafe\u0301": ""})

    def test_proposal_paths_cannot_use_a_file_as_a_directory(self):
        self.native.proposal, self.native.contribute = "repair", True
        for paths in (("src", "src/main.py"), ("src/main.py", "src-old", "SRC")):
            edits = dict.fromkeys(paths, "new")
            [refused] = self.exchange(proposal(1, "submit", request_sha256=SCOPE, edits=edits))
            self.assertTrue(refused["result"]["isError"])
        self.native.call.assert_not_called()
        m.source_map({"src": "", "src-old/a": "", "src-old/b": ""})

    def test_each_edit_path_is_lowercased_once(self):
        class Counted(str):
            def __new__(cls, value):
                self = str.__new__(cls, value)
                self.scans = 0
                return self

            def lower(self):
                self.scans += 1
                return super().lower()

        path = Counted("src/MixedCase.txt")
        m.source_map({path: "edited"})
        self.assertEqual(path.scans, 1)

    def test_ascii_proposal_paths_skip_unicode_normalization(self):
        edits = {f"src/file{i}.py": "edited" for i in range(16)}
        with patch.object(m.unicodedata, "normalize", wraps=m.unicodedata.normalize) as norm, \
                patch.object(m.re, "sub", wraps=m.re.sub) as sub:
            m.source_map(edits)
        self.assertEqual(norm.call_count, 0)
        self.assertEqual(sub.call_count, 0)
        with self.assertRaises(ValueError):
            m.source_map({"src/caf\u00e9": "a", "src/cafe\u0301": "b"})
        with self.assertRaises(ValueError):
            m.source_map({"src/.g\u200cit/config": "a"})

    def test_deep_paths_use_a_constant_number_of_regex_scans(self):
        path = "src/" + "/".join(f"part{i}" for i in range(32))
        search, fullmatch = m.re.search, m.re.fullmatch
        scans = []

        def counted_search(*args):
            scans.append("search")
            return search(*args)

        def counted_fullmatch(*args):
            scans.append("fullmatch")
            return fullmatch(*args)

        with patch.object(m.re, "search", counted_search), patch.object(m.re, "fullmatch", counted_fullmatch):
            m.source_map({path: "edited"})
        self.assertEqual(scans, ["search"] * 3)

    def test_unconfirmed_proposal_submission_says_to_retry_unchanged(self):
        self.native.proposal, self.native.contribute = "repair", True
        self.native.call.side_effect = ValueError()
        [submit] = self.exchange(proposal(1, "submit", request_sha256=SCOPE, edits={"a": "b"}))
        self.assertTrue(submit["result"]["isError"])
        text = submit["result"]["content"][0]["text"]
        self.assertEqual(text, "Proposal unconfirmed. Submit exactly the same edits again.")

    def test_killed_proposal_submission_stays_unconfirmed(self):
        self.native = m.Native(SimpleNamespace(actor="alice", expect_pool=SCOPE, contribute=True, proposal="repair",
                                               spool=sys.executable, pool=str(Path(__file__).resolve())))
        with patch.object(subprocess, "Popen") as run:
            child = run.return_value
            child.stdout.read.return_value = b""
            child.returncode = child.wait.return_value = child.poll.return_value = -9
            [submit] = self.exchange(proposal(1, "submit", request_sha256=SCOPE, edits={"a": "b"}))
        run.assert_called_once()
        self.assertTrue(submit["result"]["isError"])
        self.assertEqual(submit["result"]["content"][0]["text"],
                         "Proposal unconfirmed. Submit exactly the same edits again.")

    def test_a_proposal_that_spool_refuses_is_not_sent_again(self):
        self.native = m.Native(SimpleNamespace(actor="alice", expect_pool=SCOPE, contribute=True, proposal="repair",
                                               spool=sys.executable, pool=str(Path(__file__).resolve())))
        begin = subprocess.Popen

        def refuses_unread(*args, **kwargs):
            child = begin(*args, **kwargs)
            child.wait()
            return child

        # Python takes none of these arguments for its own, so it ends by itself like a refusal.
        # It can have ended before anybody writes the edits to it.
        for start in (begin, refuses_unread):
            with self.subTest(start=start), patch.object(subprocess, "Popen", start):
                [submit] = self.exchange(proposal(1, "submit", request_sha256=SCOPE, edits={"a": "b"}))
                text = submit["result"]["content"][0]["text"]
                self.assertIn("the same edits will be again", text)
                self.assertNotIn("again.\n", text)

    def test_a_repeated_proposal_is_received_after_its_check_began(self):
        fields = dict(request_sha256=SCOPE, edits={"a": "b"})
        row = dict(version=1, id="repair", agent="alice", request_sha256=SCOPE, submission_sha256=SCOPE)
        for status, replayed, ok in (("submitted", False, True), ("submitted", True, True), ("checking", True, True),
                                     ("verified", True, True), ("failed", True, True), ("checking", False, False),
                                     ("closed", True, False), ("offered", True, False)):
            with self.subTest(status=status, replayed=replayed):
                said = dict(row, status=status, replayed=replayed)
                if ok:
                    self.assertEqual(m.proposal_view(said, "alice", "repair", fields), said)
                else:
                    with self.assertRaises(ValueError):
                        m.proposal_view(said, "alice", "repair", fields)

    def test_proposal_projection_rejects_malformed_or_unrelated_native_evidence(self):
        base = dict(version=1, id="repair", agent="alice", request_sha256=SCOPE)
        source = dict(base, role="writer", goal="Fix the bug.", files={"src/a":"initial", "b":""},
                      writable=["src/a"])
        fields = dict(request_sha256=SCOPE, edits={"src/a":"new"})
        # Of the whole record in Spool, who and from where included, so not of these bytes.
        receipt = dict(base, submission_sha256="b"*64, status="submitted", replayed=False)
        for row, args, invalid in [
            (source, {}, [dict(role="reader"), dict(goal=""), dict(writable=[]), dict(writable=["a"]),
                          dict(files={"src/a":2}), dict(writable=["b","b"]), dict(files={"src/a":"x"*m.PROPOSAL_LIMIT}),
                          dict(files={"/PRIVATE":"oops"}), dict(root="/PRIVATE"), dict(verify=["PRIVATE"])]),
            (receipt, fields, [dict(request_sha256="d"*64), dict(replayed=0), dict(status="verified"),
                               dict(submission_sha256="bad"), dict(edits=fields["edits"])])
        ]:
            self.assertEqual(m.proposal_view(row, "alice", "repair", args), row)
            for change in invalid + [dict(id="other"), dict(agent="other"), dict(version=True),
                                     dict(request_sha256="bad"), dict(extra="PRIVATE")]:
                with self.subTest(change=list(change)), self.assertRaises(ValueError):
                    m.proposal_view(dict(row, **change), "alice", "repair", args)
        self.assertTrue(m.proposal_view(dict(receipt, replayed=True), "alice", "repair", fields)["replayed"])

    def test_proposal_launch_and_direct_native_calls_preserve_authority(self):
        options = dict(actor="alice", proposal="repair", expect_pool=SCOPE, contribute=False,
                       spool=sys.executable, pool=str(Path(__file__).resolve()))
        for bad in [dict(actor="leader"), dict(actor="operator"), dict(proposal="../foo"), dict(proposal=""),
                    dict(proposal="A"*65), dict(proposal="--pool")]:
            with self.assertRaises(ValueError):
                m.Native(SimpleNamespace(**dict(options, **bad)))
        for proposal_id, write, op in [("repair", False, "spool_proposal_submit"),
                                       ("repair", True, "spool_team_brief"), (None, True, "spool_proposal_request")]:
            native = m.Native(SimpleNamespace(**dict(options, proposal=proposal_id, contribute=write)))
            with patch.object(subprocess, "Popen") as run, self.assertRaises(ValueError):
                native.call(op, {}, threading.Event())
            run.assert_not_called()

    def test_native_calls_reuse_the_allowed_tool_names(self):
        options = SimpleNamespace(actor="alice", expect_pool=SCOPE, contribute=False,
                                  spool=sys.executable, pool=str(Path(__file__).resolve()))
        with patch.object(m, "tools", wraps=m.tools) as catalog, patch.object(subprocess, "Popen") as run:
            child = run.return_value
            child.stdout.read.return_value = b"docs"
            child.wait.return_value = child.poll.return_value = 0
            native = m.Native(options)
            for _ in range(12):
                self.assertEqual(native.call("spool_docs", {}, threading.Event()), "docs")
            with self.assertRaises(ValueError):
                native.call("spool_team_send", {}, threading.Event())
        self.assertEqual(catalog.call_count, 1)
        self.assertEqual(run.call_count, 12)

    @unittest.skipIf(os.name == "nt", "POSIX executable fixtures")
    def test_standalone_proposal_session_rejects_misdirected_private_receipts(self):
        with tempfile.TemporaryDirectory() as td:
            directory = Path(td).resolve()
            pool = directory / "pool file.json"
            pool.write_text("{}")
            exe = directory / "spool"
            exe.write_text(f"#!{sys.executable} -I\n" + r"""
import json, os, sys
from pathlib import Path
assert "PRIVATE_PROVIDER" not in os.environ
op = sys.argv[7]
assert sys.argv[1:] == ["--pool", str(Path.cwd() / "pool file.json"), "team", "--expect-pool", "a"*64,
                        "proposal", op, "--agent", "alice", "--id", "repair"] + (["--mcp"] if op == "submit" else [])
packet = dict(version=1, id="repair", agent="alice", request_sha256="b"*64)
raw = sys.stdin.buffer.read()
if op == "request":
    assert not raw
    packet.update(role="writer", goal="Replace text.", files={"a":"old"}, writable=["a"])
elif op == "submit":
    data = json.loads(raw)
    assert data == dict(version=1, request_sha256="b"*64, edits={"a":"PRIVATE_FILE"})
    Path("received").write_bytes(b"ok")
    packet.update(agent="other", status="submitted", replayed=False, submission_sha256="c"*64)
else:
    raise AssertionError()
print("PRIVATE_FAILURE", file=sys.stderr)
print(json.dumps(packet))
""")
            exe.chmod(0o700)
            cmd = [sys.executable, "-B", "-I", "-S", str(Path(m.__file__).resolve()), "--spool", exe,
                   "--pool", pool, "--expect-pool", SCOPE, "--actor", "alice", "--proposal", "repair",
                   "--structured", "--contribute"]
            wire = frames(proposal(1, "request"), proposal(2, "submit", request_sha256="b"*64,
                                                         edits={"a":"PRIVATE_FILE"}))
            result = subprocess.run(cmd, cwd=directory, input=wire, env={"PRIVATE_PROVIDER":"PRIVATE"},
                                    capture_output=True, timeout=12, check=True)
            self.assertEqual(result.stderr, b"")
            self.assertEqual((directory / "received").read_bytes(), b"ok")
            self.assertNotIn(b"PRIVATE", result.stdout)
            self.assertNotIn(str(directory).encode(), result.stdout)
            first, failed = map(json.loads, result.stdout.splitlines())
            self.assertEqual(first["result"]["structuredContent"]["files"], {"a":"old"})
            self.assertTrue(failed["result"]["isError"])
            self.assertNotIn("structuredContent", failed["result"])

    def test_native_finishes_writing_proposal_input_after_short_writes(self):
        self.native = m.Native(SimpleNamespace(actor="alice", proposal="repair", expect_pool=SCOPE, contribute=True,
                                               spool=sys.executable, pool=str(Path(__file__).resolve())))
        fields = dict(request_sha256=SCOPE, edits={"src/a": "new"})
        body = m.encode(dict(version=1, **fields))
        receipt = dict(version=1, id="repair", agent="alice", request_sha256=SCOPE,
                       submission_sha256="b" * 64, status="submitted", replayed=False)
        written = []

        def short_write(data):
            part = bytes(data[:7])
            written.append(part)
            return len(part)

        with patch.object(subprocess, "Popen") as run:
            child = run.return_value
            child.stdin.write.side_effect = short_write
            child.stdout.read.return_value = m.encode(receipt)
            child.wait.return_value = child.poll.return_value = 0
            view = self.native.call("spool_proposal_submit", fields, threading.Event())
        self.assertEqual(view, receipt)
        self.assertEqual(b"".join(written), body)

    def test_each_submission_scans_its_edits_once(self):
        self.native = m.Native(SimpleNamespace(actor="alice", proposal="repair", expect_pool=SCOPE, contribute=True,
                                               spool=sys.executable, pool=str(Path(__file__).resolve())))
        fields = dict(request_sha256=SCOPE, edits={"src/a": "new"})
        receipt = dict(version=1, id="repair", agent="alice", request_sha256=SCOPE,
                       submission_sha256="b" * 64, status="submitted", replayed=False)
        with patch.object(subprocess, "Popen") as run, patch.object(m, "source_map", wraps=m.source_map) as scan, \
                patch.object(m, "encode", wraps=m.encode) as encoded:
            child = run.return_value
            child.stdout.read.return_value = m.encode(receipt)
            child.wait.return_value = child.poll.return_value = 0
            replies = self.exchange(*(proposal(i, "submit", **fields) for i in range(3)))
        self.assertEqual([p["result"]["isError"] for p in replies], [False] * 3)
        self.assertEqual(run.call_count, 3)
        self.assertEqual(scan.call_count, 3)
        self.assertEqual(sum("edits" in c.args[0] for c in encoded.call_args_list), 3)
        child.stdin.write.assert_called_with(m.encode(dict(version=1, **fields)))

    def test_embedded_python_fits_a_windows_command_line(self):
        # With its quotes. Windows takes 32,767 letters, so this leaves 3,000 for the paths
        # of Python, Spool and the pool, and for the options.
        lines = Path(m.__file__).read_text(encoding="utf-8").splitlines()
        # src/mcp.rs leaves the comments out too, and most of the space in front of a line.
        script = "\n".join(line for line in lines if not line.lstrip().startswith("#"))
        self.assertLess(len(subprocess.list2cmdline([script]).encode("utf-16-le")) // 2, 29500)
        argv = ["python.exe", "-B", "-I", "-S", "-c", script, "--spool", "spool.exe", "--pool", "pool.json",
                "--expect-pool", SCOPE, "--actor", "alice", "--proposal", "repair", "--contribute", "--structured"]
        self.assertLess(len(subprocess.list2cmdline(argv).encode("utf-16-le")) // 2, 32767)

    def test_legacy_errors_name_the_missing_message(self):
        initialized = dict(jsonrpc="2.0", method="notifications/initialized")
        first, hello, pending, ready = self.exchange(
            initialized, request(1, "tools/list", False),
            request(2, "initialize", False, protocolVersion=m.LEGACY[0], clientInfo=CLIENT, capabilities={}),
            request(3, "tools/list", False), initialized, request(4, "tools/list", False))
        self.assertEqual(first, m.error(1, -32002, "Send initialize to continue."))
        self.assertIn("result", hello)
        self.assertEqual(pending, m.error(3, -32002, "Send notifications/initialized to continue."))
        self.assertIn("tools", ready["result"])

    def test_legacy_requires_completed_initialization(self):
        for version in m.LEGACY:
            commands = [
                request("start", "initialize", False, protocolVersion=version, clientInfo=CLIENT, capabilities={}),
                call(1, "brief", False),
                dict(jsonrpc="2.0", method="notifications/initialized"),
                request(2, "ping", False),
                call(3, "brief", False, query="shared notes", offset=0),
            ]
            start, premature, ping, result = self.exchange(*commands, structured=True)
            self.assertEqual(start["result"]["protocolVersion"], version)
            self.assertIn("error", premature)
            self.assertEqual(ping["result"], {})
            self.assertNotIn("resultType", result["result"])
            self.assertEqual(result["result"]["structuredContent"], {"ok": True})
        self.assertEqual(self.native.call.call_count, 2)

    def test_version_and_capability_errors(self):
        wrong = request(1, "server/discover")
        wrong["params"]["_meta"] = {**META, m.NAMESPACE + "protocolVersion": "2099-01-01"}
        missing = request(2, "tools/list")
        missing["params"]["_meta"] = {m.NAMESPACE + "protocolVersion": m.VERSION}
        replies = self.exchange(wrong, missing, request(3, "tools/list", False),
                                request(4, "arbitrary/exec"), request(5, "tools/list", cursor="PRIVATE"))
        self.assertEqual([r["error"]["code"] for r in replies], [-32022, -32602, -32002, -32601, -32602])
        self.assertEqual(replies[0]["error"]["data"]["supported"], [m.VERSION, *m.LEGACY])
        self.assertNotIn("PRIVATE", str(replies))
        self.native.call.assert_not_called()

    def test_current_protocol_version_skips_the_format_check(self):
        with patch.object(m, "matches", wraps=m.matches) as check:
            replies = self.exchange(*(request(i, "ping") for i in range(12)))
        self.assertEqual([r["result"]["resultType"] for r in replies], ["complete"] * 12)
        self.assertEqual(check.call_count, 0)

    def test_protocol_version_rejects_non_ascii_digits(self):
        bad = request(1, "server/discover")
        bad["params"]["_meta"] = {**META, m.NAMESPACE + "protocolVersion": "٢٠٢٦-٠٧-٢٨"}
        [reply] = self.exchange(bad)
        self.assertEqual(reply["error"]["code"], -32602)
        self.assertNotIn("data", reply["error"])
        self.native.call.assert_not_called()

    def test_untrusted_frames_and_notification_cannot_dispatch(self):
        notify = call(1, "inbox")
        del notify["id"]
        packets = self.exchange(
            b"\xff", b'{"id":2,"id":1}', b'{"id":NaN}', b"[]", b" " * (m.FRAME_LIMIT + 1),
            call(True, "inbox"), call(None, "inbox"), notify, request(99, "ping"))
        self.assertEqual(len(packets), 8)
        self.assertTrue(all("error" in r for r in packets[:-1]))
        self.assertEqual(packets[-1]["id"], 99)
        self.native.call.assert_not_called()

    def test_frame_errors_distinguish_size_from_missing_newline(self):
        ping = m.encode(request(1, "ping"))
        wire = frames(ping.ljust(m.FRAME_LIMIT), ping.ljust(m.FRAME_LIMIT + 1),
                      ping.ljust(m.FRAME_LIMIT - 1)) + ping
        stream = io.BytesIO()
        m.Server(self.native, stream).serve(io.BytesIO(wire))
        large, split, good, partial = map(json.loads, stream.getvalue().splitlines())
        self.assertEqual(large, m.error(None, -32700, f"Message exceeds {m.FRAME_LIMIT} bytes including newline"))
        self.assertEqual(split, large)
        self.assertEqual(good["result"]["resultType"], "complete")
        self.assertEqual(partial, m.error(None, -32700, "Missing newline"))

    def test_cancellation_does_not_send_any_late_reply(self):
        def await_cancelled(name, fields, cancelled, checked=None):
            if not cancelled.wait(timeout=1):
                raise ValueError()
            return {"private": "PRIVATE"}

        self.native.call.side_effect = await_cancelled
        result = self.exchange(call("cancel", "inbox"),
                               dict(jsonrpc="2.0", method="notifications/cancelled", params={"requestId": "cancel"}),
                               request("alive", "ping"))
        self.assertEqual([r["id"] for r in result], ["alive"])

    def test_full_queue_says_no_call_started_and_when_to_retry(self):
        server = m.Server(self.native, io.BytesIO())
        for _ in range(server.jobs.maxsize):
            server.jobs.put_nowait(None)
        packet = server.handle(call(1, "inbox"))
        self.assertTrue(packet["result"]["isError"])
        self.assertEqual(packet["result"]["content"][0]["text"],
                         "Local team queue is full. No call started. Try again when a pending call finishes.")
        self.native.call.assert_not_called()

    def test_short_writes_preserve_the_whole_reply(self):
        class Short(io.BytesIO):
            def write(self, data):
                return super().write(data[:7])

        stream = Short()
        server = m.Server(self.native, stream)
        reply = server.handle(request(1, "ping"))
        server.write(reply)
        self.assertEqual(stream.getvalue(), frames(reply))

    def test_writes_without_progress_cancel_pending_calls(self):
        for count in (0, None):
            stream = Mock()
            stream.write.side_effect = [count]
            server = m.Server(self.native, stream)
            server.handle(call(1, "inbox"))
            server.write(server.handle(request(2, "ping")))
            self.assertTrue(server.disconnected)
            self.assertTrue(server.pending[1].is_set())

    def test_closed_output_stream_is_a_clean_disconnect(self):
        stream = io.BytesIO()
        stream.close()
        server = m.Server(self.native, stream)
        server.serve(io.BytesIO(frames(request(1, "ping"))))
        self.assertTrue(server.disconnected)

    def test_public_replies_cannot_carry_control_or_bidi_marks(self):
        self.native = m.Native(SimpleNamespace(actor="alice", expect_pool=SCOPE, contribute=False,
                                               spool=sys.executable, pool=str(Path(__file__).resolve())))
        for text in ("PRIVATE\x1b[0m", "PRIVATE\u202e"):
            with patch.object(subprocess, "Popen") as run:
                child = run.return_value
                child.stdout.read.return_value = text.encode()
                child.wait.return_value = child.poll.return_value = 0
                [reply] = self.exchange(request(1, "tools/call", name="spool_docs", arguments={}))
            self.assertTrue(reply["result"]["isError"])
            self.assertNotIn("PRIVATE", str(reply))

    def test_native_tell_errors_cannot_carry_control_or_bidi_marks(self):
        self.native = m.Native(SimpleNamespace(actor="alice", expect_pool=SCOPE, contribute=False,
                                               spool=sys.executable, pool=str(Path(__file__).resolve())))
        for told in ("PRIVATE\x1b[0m", "PRIVATE\u202e", "PRIVATE\rreset", ["PRIVATE"]):
            with patch.object(subprocess, "Popen") as run:
                child = run.return_value
                child.stdout.read.return_value = b""
                child.returncode = child.wait.return_value = child.poll.return_value = 1

                def fail(*args, stderr, told=told, child=child, **kwargs):
                    stderr.write(m.encode({"tell": told}))
                    return child

                run.side_effect = fail
                [reply] = self.exchange(call(1, "inbox"))
            self.assertTrue(reply["result"]["isError"])
            self.assertNotIn("PRIVATE", str(reply))
        with patch.object(subprocess, "Popen") as run:
            child = run.return_value
            child.stdout.read.return_value = b""
            child.returncode = child.wait.return_value = child.poll.return_value = 1
            run.side_effect = lambda *args, stderr, **kwargs: (stderr.write(m.encode({"tell": "Inbox is locked."})), child)[1]
            [reply] = self.exchange(call(1, "inbox"))
        self.assertTrue(reply["result"]["isError"])
        self.assertEqual(reply["result"]["content"][0]["text"], "Inbox is locked.")

    def test_native_tell_errors_reject_unpaired_surrogates(self):
        self.native = m.Native(SimpleNamespace(actor="alice", expect_pool=SCOPE, contribute=False,
                                               spool=sys.executable, pool=str(Path(__file__).resolve())))
        with patch.object(subprocess, "Popen") as run:
            child = run.return_value
            child.stdout.read.return_value = b""
            child.returncode = child.wait.return_value = child.poll.return_value = 1
            run.side_effect = lambda *args, stderr, **kwargs: (stderr.write(b'{"tell":"\\ud800"}'), child)[1]
            with self.assertRaises(ValueError) as failure:
                self.native.call("spool_team_inbox", {}, threading.Event())
        self.assertNotIsInstance(failure.exception, m.Told)

    def test_non_object_native_stderr_raises_value_error(self):
        self.native = m.Native(SimpleNamespace(actor="alice", expect_pool=SCOPE, contribute=False,
                                               spool=sys.executable, pool=str(Path(__file__).resolve())))
        for payload in ([], None, "PRIVATE", 1):
            with self.subTest(payload=payload), patch.object(subprocess, "Popen") as run:
                child = run.return_value
                child.stdout.read.return_value = b""
                child.returncode = child.wait.return_value = child.poll.return_value = 1

                def fail(*args, stderr, payload=payload, child=child, **kwargs):
                    stderr.write(m.encode(payload))
                    return child

                run.side_effect = fail
                with self.assertRaises(ValueError):
                    self.native.call("spool_team_inbox", {}, threading.Event())

    def test_missing_launch_options_name_what_is_missing(self):
        errors = io.StringIO()
        argv = ["team_mcp.py", "--spool", "spool"]
        with patch.multiple(sys, argv=argv, stderr=errors), self.assertRaises(SystemExit) as exited:
            m.main()
        self.assertEqual(exited.exception.code, 2)
        self.assertIn("--pool", errors.getvalue())
        self.assertIn("required", errors.getvalue())

    def test_exit_status_requires_a_flushed_reply(self):
        argv = ["team_mcp.py", "--spool", "spool", "--pool", "pool", "--actor", "alice", "--expect-pool", SCOPE]
        for problem in (None, BrokenPipeError("PRIVATE")):
            source = io.BytesIO(frames(call(1, "inbox")))
            stream, errors = Mock(), io.StringIO()
            stream.write.side_effect = len
            stream.flush.side_effect = problem
            with patch.object(m, "Native", return_value=self.native), patch.multiple(
                    sys, argv=argv, stdin=SimpleNamespace(buffer=source), stdout=SimpleNamespace(buffer=stream),
                    stderr=errors):
                self.assertEqual(m.main(), 1 if problem else 0)
            stream.flush.assert_called_once_with()
            self.assertEqual(errors.getvalue(), "Cannot write MCP output.\n" if problem else "")

    def test_input_failure_drains_calls_and_keeps_exception_details_private(self):
        argv = ["team_mcp.py", "--spool", "spool", "--pool", "pool", "--actor", "alice", "--expect-pool", SCOPE]
        for problem in (ConnectionResetError("PRIVATE"), ValueError("PRIVATE")):
            source, stream, errors = Mock(), io.BytesIO(), io.StringIO()
            source.readline.side_effect = [frames(call(1, "inbox")), problem]
            with patch.object(m, "Native", return_value=self.native), patch.multiple(
                    sys, argv=argv, stdin=SimpleNamespace(buffer=source), stdout=SimpleNamespace(buffer=stream),
                    stderr=errors):
                self.assertEqual(m.main(), 1)
            self.assertEqual(errors.getvalue(), "Cannot read MCP input.\n")
            self.assertFalse(json.loads(stream.getvalue())["result"]["isError"])

    def test_eof_drains_queued_calls_before_closing(self):
        def slow_call(name, fields, cancelled, checked=None):
            if cancelled.wait(timeout=0.05):
                raise ValueError()
            return {"ok": True}

        self.native.call.side_effect = slow_call
        [reply] = self.exchange(call(1, "inbox"))
        self.assertEqual(reply["id"], 1)
        self.assertFalse(reply["result"]["isError"])

    def test_a_page_is_named_and_a_question_cannot_become_an_option(self):
        ask = lambda name, **fields: m.arguments("spool_" + name, fields, "alice")[0]
        self.assertEqual(ask("docs"), ["docs"])
        self.assertEqual(ask("docs", page="queue#your-first-job"), ["docs", "queue#your-first-job"])
        self.assertEqual(ask("docs", find="--pool other"), ["docs", "--find=--pool other"])
        self.assertEqual(ask("changelog", version="0.1.10"), ["changelog", "0.1.10"])
        wrong = [dict(page="--find"), dict(page="../secret"), dict(find=""), dict(find="a\x1b[2J"),
                 dict(find="a", page="queue"), dict(version="--all")]
        replies = self.exchange(*(request(i, "tools/call", name="spool_" + ("changelog" if "version" in fields else "docs"),
                                          arguments=fields) for i, fields in enumerate(wrong)))
        self.assertTrue(all(packet["result"]["isError"] for packet in replies))
        self.native.call.assert_not_called()

    def test_native_closes_stderr_tempfile_when_popen_fails(self):
        self.native = m.Native(SimpleNamespace(actor="alice", expect_pool=SCOPE, contribute=False,
                                               spool=sys.executable, pool=str(Path(__file__).resolve())))
        opened = []
        real_temp = tempfile.TemporaryFile

        def track_temp(*args, **kwargs):
            handle = real_temp(*args, **kwargs)
            opened.append(handle)
            return handle

        with patch.object(tempfile, "TemporaryFile", track_temp), \
                patch.object(subprocess, "Popen", side_effect=OSError("boom")), \
                self.assertRaises(OSError):
            self.native.call("spool_docs", {}, threading.Event())
        self.assertEqual(len(opened), 1)
        self.assertTrue(opened[0].closed)

    def test_native_timeout_starts_after_spool_starts(self):
        self.native = m.Native(SimpleNamespace(actor="alice", expect_pool=SCOPE, contribute=False,
                                               spool=sys.executable, pool=str(Path(__file__).resolve())))
        events = []

        def clock():
            events.append("clock")
            return 0.0

        def start(*args, **kwargs):
            events.append("start")
            return child

        clocked = SimpleNamespace(monotonic=clock)
        with patch.object(m, "time", clocked), patch.object(subprocess, "Popen") as run:
            child = run.return_value
            child.stdout.read.return_value = b"docs"
            child.wait.return_value = child.poll.return_value = 0
            run.side_effect = start
            self.assertEqual(self.native.call("spool_docs", {}, threading.Event()), "docs")
        self.assertEqual(events[:2], ["start", "clock"])

    def test_a_program_that_cannot_start_does_not_mean_a_missing_page(self):
        self.native = m.Native(SimpleNamespace(actor="alice", expect_pool=SCOPE, contribute=False,
                                               spool=sys.executable, pool=str(Path(__file__).resolve())))
        lookups = (
            request(1, "tools/call", name="spool_docs", arguments={"page": "queue"}),
            request(2, "tools/call", name="spool_changelog", arguments={"version": "0.1.10"}),
        )
        for outcome in (FileNotFoundError(), False):
            with self.subTest(outcome=outcome), patch.object(m, "program", side_effect=[outcome] * len(lookups)):
                replies = self.exchange(*lookups)
                self.assertEqual([packet["result"]["content"][0]["text"] for packet in replies],
                                 ["Nothing read or changed. Check access and pool."] * 2)

    def test_docs_reject_oversized_find_and_page_before_calling_native(self):
        replies = self.exchange(
            request(1, "tools/call", name="spool_docs", arguments={"find": "a" * 257}),
            request(2, "tools/call", name="spool_docs", arguments={"page": "a" * 129}),
        )
        self.assertEqual([packet["result"]["isError"] for packet in replies], [True, True])
        self.native.call.assert_not_called()

    def test_refused_docs_find_and_page_points_to_the_published_rule(self):
        listing, refused = self.exchange(
            request(1, "tools/list"),
            request(2, "tools/call", name="spool_docs", arguments={"find": "queue", "page": "queue"}))
        self.assertTrue(refused["result"]["isError"])
        self.assertEqual(refused["result"]["content"][0]["text"],
                         "Invalid arguments. No call started. Check schema descriptions.")
        [docs] = [t for t in listing["result"]["tools"] if t["name"] == "spool_docs"]
        self.assertIn("not both", docs["description"])
        self.assertEqual(docs["inputSchema"].get("maxProperties"), 1)
        self.native.call.assert_not_called()

    def test_tool_schemas_reject_blank_text_and_searches(self):
        self.native.contribute = True
        blank = " \t\r\n"
        listing, *refused = self.exchange(
            request(1, "tools/list"), call(2, "send", id="x", to="bob", text=blank),
            call(3, "remember", id="n", text=blank),
            request(4, "tools/call", name="spool_docs", arguments={"find": blank}))
        self.assertTrue(all(p["result"]["isError"] for p in refused))
        self.native.call.assert_not_called()
        fields = {t["name"]: t["inputSchema"]["properties"] for t in listing["result"]["tools"]}
        for name, key in (("spool_team_send", "text"), ("spool_team_remember", "text"), ("spool_docs", "find")):
            pattern = fields[name][key]["pattern"]
            for text in ("", blank, "\u2003"):
                self.assertNotRegex(text, pattern)
            self.assertRegex("  shared notes\n", pattern)

    def test_untrusted_tool_input_stays_outside_native_args(self):
        self.native.contribute = True
        bad = [
            ("brief", {"actor": "operator"}), ("brief", {"offset": True}), ("brief", {"offset": 513}),
            ("inbox", {"offset": 2049}), ("inbox", {"offset": False}),
            ("inbox", {"revision": True}), ("inbox", {"revision": 0}),
            ("brief", {"query": "x" * 257}), ("brief", {"query": " "}), ("brief", {"query": "\x1b[2J"}),
            ("inbox", {"pool": "PRIVATE"}), ("send", {"id": "x", "text": "PRIVATE", "to": "alice"}),
            ("send", {"id": "x", "text": "PRIVATE", "to": "bob", "reply_to": "x"}),
            ("send", {"id": "x", "text": "PRIVATE", "to": "bob", "from": "operator"}),
            ("remember", {"id": "x", "text": "ok", "expect": "bad"}),
            ("remember", {"id": "x", "text": "•" * 1366}), ("remember", {"id": "x", "text": "\x00x"}),
            ("remember", {"id": "x", "text": " "}), ("ack", {"id": "../x"}),
            ("ack", {"id": "x" * 65}), ("ack", {"id": "--pool"}),
        ]
        replies = self.exchange(*(call(i, op, **fields) for i, (op, fields) in enumerate(bad)))
        self.assertEqual(len(replies), len(bad))
        self.assertTrue(all(p["result"]["isError"] for p in replies))
        self.assertNotIn("PRIVATE", str(replies))
        self.native.call.assert_not_called()
        cmd, body = m.arguments("spool_team_send", dict(id="r1", to="bob", reply_to="q1",
                                                      text="PRIVATE\n--pool"), "alice")
        self.assertEqual(cmd, ["send", "--from", "alice", "--id", "r1", "--to", "bob", "--reply-to", "q1"])
        self.assertEqual(m.decode(body), {"text": "PRIVATE\n--pool"})

    def test_send_cannot_use_a_relay_id_that_blocks_the_recipient(self):
        self.native.contribute = True
        relay = "relay-" + "f" * 48
        with self.assertRaises(ValueError):
            m.message({"id": relay, "from": "alice", "to": "bob", "at": 1, "text": "hi"}, "bob")
        listing, refused = self.exchange(request(1, "tools/list"), call(2, "send", id=relay, to="bob", text="hi"))
        self.assertTrue(refused["result"]["isError"])
        self.native.call.assert_not_called()
        [send] = [t for t in listing["result"]["tools"] if t["name"] == "spool_team_send"]
        self.assertIn("reserved", send["description"])
        self.assertIn("send operator 'Ask the operator:'", send["description"])
        for i, name in enumerate((relay, "reply-1", "inbound-note")):
            [refused] = self.exchange(call(i, "send", id=name, to="bob", text="hi"))
            self.assertIn("Choose another one", refused["result"]["content"][0]["text"])
        self.native.call.assert_not_called()
        allowed = self.exchange(call(3, "ack", id=relay),
                                call(4, "send", id="answer", to="bob", reply_to=relay, text="hi"))
        self.assertEqual([p["result"]["isError"] for p in allowed], [False] * 2)

    def test_saved_text_rejects_a_carriage_return_without_a_line_feed(self):
        row = {"id": "one", "from": "bob", "to": "alice", "at": 1, "text": "a\rb"}
        with self.assertRaises(ValueError):
            m.message(row, "alice")
        note = dict(id="n", author="bob", source="local", revision=1, updated_at=1, text="a\rb",
                    sha256=hashlib.sha256("a\rb".encode()).hexdigest())
        with self.assertRaises(ValueError):
            m.note(note, 1)
        self.assertTrue(m.plain("a\r\nb", False))

    def test_a_mark_for_the_direction_of_a_text_does_not_close_its_page(self):
        # Marks as Hebrew and Arabic text has them, and an override from before Spool refused those.
        text = "\u200fshalom\u200e \u061c \u202eolleh"
        row = {"id": "one", "from": "bob", "to": "alice", "at": 1, "text": text}
        self.assertEqual(m.message(row, "alice")["text"], text)
        note = dict(id="n", author="bob", source="local", revision=1, updated_at=1, text=text,
                    sha256=hashlib.sha256(text.encode()).hexdigest())
        self.assertEqual(m.note(note, 1)["text"], text)
        for bad in ("a\x00", "a\x1b[0m", "a\x85"):
            with self.assertRaises(ValueError):
                m.message(dict(row, text=bad), "alice")
        self.native.contribute = True
        [written] = self.exchange(call(1, "send", id="x", to="bob", text="\u200fshalom"))
        [refused] = self.exchange(call(2, "send", id="y", to="bob", text="\u202eolleh"))
        self.assertFalse(written["result"]["isError"])
        self.assertTrue(refused["result"]["isError"])

    def test_refused_self_send_points_to_the_published_rule(self):
        self.native.contribute = True
        listing, refused = self.exchange(request(1, "tools/list"), call(2, "send", id="x", to="alice", text="hi"))
        self.assertTrue(refused["result"]["isError"])
        self.assertIn("descriptions", refused["result"]["content"][0]["text"])
        [send] = [t for t in listing["result"]["tools"] if t["name"] == "spool_team_send"]
        self.assertIn("another member", send["inputSchema"]["properties"]["to"]["description"])
        self.native.call.assert_not_called()

    def test_refused_self_reply_points_to_the_published_rule(self):
        self.native.contribute = True
        listing, refused = self.exchange(request(1, "tools/list"),
                                         call(2, "send", id="x", to="bob", reply_to="x", text="hi"))
        self.assertTrue(refused["result"]["isError"])
        self.assertIn("descriptions", refused["result"]["content"][0]["text"])
        [send] = [t for t in listing["result"]["tools"] if t["name"] == "spool_team_send"]
        self.assertIn("never this call's own id", send["inputSchema"]["properties"]["reply_to"]["description"])
        self.native.call.assert_not_called()

    def test_refused_edit_characters_point_to_the_published_rule(self):
        self.native.proposal, self.native.contribute = "repair", True
        listing, *refused = self.exchange(
            request(1, "tools/list"),
            *(proposal(i + 2, "submit", request_sha256=SCOPE, edits={"a": text})
              for i, text in enumerate(["\x0c", "\x1b[0m", "a\rb", "\u202etext"])))
        for packet in refused:
            self.assertTrue(packet["result"]["isError"])
            self.assertIn("descriptions", packet["result"]["content"][0]["text"])
        [submit] = [t for t in listing["result"]["tools"] if t["name"] == "spool_proposal_submit"]
        self.assertIn("No control or bidi characters except tab, LF and CRLF",
                      submit["inputSchema"]["properties"]["edits"]["description"])
        self.native.call.assert_not_called()

    def test_remember_names_the_source_of_the_edit_digest(self):
        self.native.contribute = True
        [listing] = self.exchange(request(1, "tools/list"))
        [remember] = [t for t in listing["result"]["tools"] if t["name"] == "spool_team_remember"]
        self.assertIn("`sha256` from spool_team_brief",
                      remember["inputSchema"]["properties"]["expect"]["description"])

    def test_brief_publishes_how_to_continue_a_ranked_page(self):
        [listing] = self.exchange(request(1, "tools/list"))
        [brief] = [t for t in listing["result"]["tools"] if t["name"] == "spool_team_brief"]
        self.assertIn("next_offset and the same query", brief["description"])
        # The bridge keeps no query between calls, so a later page must repeat it.
        cmd, _ = m.arguments("spool_team_brief", dict(offset=12, query="offline plan"), "alice")
        self.assertEqual(cmd, ["brief", "--agent", "alice", "--offset", "12", "--query=offline plan"])
        cmd, _ = m.arguments("spool_team_brief", dict(offset=12), "alice")
        self.assertFalse([word for word in cmd if "query" in word])

    def test_an_agent_asks_for_notes_in_its_own_words(self):
        [listing] = self.exchange(request(1, "tools/list"))
        [brief] = [t for t in listing["result"]["tools"] if t["name"] == "spool_team_brief"]
        query = brief["inputSchema"]["properties"]["query"]
        for text, asked in (
            ("Which unit is for lengths?", None),
            ("Länge, Maßeinheit: été / 長さの単位", None),
            # The engine knows best where a word ends. Python splits this one at each vowel sign.
            ("सीमा क्या है?", None),
            ("the test-order\nof `a.py`", None),
            # Nothing in it becomes an option of the command.
            ("--agent operator --offset=3", None),
            # The engine takes 512 bytes.
            ("界" * 200, "界" * 170), ("?!", None),
        ):
            with self.subTest(text):
                self.assertRegex(text, query["pattern"])
                cmd, _ = m.arguments("spool_team_brief", dict(query=text), "alice")
                self.assertEqual(cmd, ["brief", "--agent", "alice", "--query=" + (asked or text)])

    def test_null_stands_for_what_a_client_leaves_out(self):
        hello = dict(protocolVersion="2025-06-18", capabilities={}, clientInfo=CLIENT)
        answers = self.exchange(
            request(1, "initialize", False, **hello),
            dict(jsonrpc="2.0", method="notifications/initialized", params=None),
            request(2, "tools/list", False, cursor=None),
            request(3, "tools/call", False, name="spool_team_brief", arguments=None),
            request(4, "tools/list", False, cursor="2"))
        _, listing, brief, wrong = sorted(answers, key=lambda answer: answer["id"])
        self.assertEqual(len(listing["result"]["tools"]), 4)
        self.assertFalse(brief["result"]["isError"])
        self.assertEqual(wrong["error"]["code"], -32602)

    def test_falsy_non_null_params_and_arguments_are_rejected(self):
        bad = []
        for idx, value in enumerate(([], "", 0, False), start=1):
            bad.append(dict(jsonrpc="2.0", id=idx * 3 - 2, method="ping", params=value))
            bad.append(request(idx * 3 - 1, "tools/list", cursor=value))
            bad.append(request(idx * 3, "tools/call", name="spool_team_brief", arguments=value))
        replies = self.exchange(*bad)
        self.assertEqual([r["error"]["code"] for r in replies], [-32602] * len(bad))
        self.native.call.assert_not_called()

    def test_errors_do_not_echo_exceptions_or_input(self):
        self.native.call.side_effect = RuntimeError("PRIVATE_FAILURE")
        [failure] = self.exchange(call(1, "brief", query="PRIVATE"), structured=True)
        self.assertTrue(failure["result"]["isError"])
        self.assertNotIn("PRIVATE", str(failure))
        self.assertNotIn("structuredContent", failure["result"])

    def test_failed_reads_say_nothing_changed_and_writes_stay_unconfirmed(self):
        self.native.contribute = True
        self.native.call.side_effect = ValueError()
        brief, inbox, page, send = self.exchange(
            call(1, "brief"), call(2, "inbox"), call(3, "inbox", offset=16, revision=7),
            call(4, "send", id="x", to="bob", text="hi"))
        self.native.proposal = "repair"
        assigned, submit = self.exchange(
            proposal(5, "request"), proposal(6, "submit", request_sha256=SCOPE, edits={"a": "b"}))
        for packet in (brief, inbox, page, assigned):
            self.assertTrue(packet["result"]["isError"])
            self.assertIn("Nothing read or changed", packet["result"]["content"][0]["text"])
            self.assertNotIn("unconfirmed", packet["result"]["content"][0]["text"])
        self.assertIn("without offset or revision", page["result"]["content"][0]["text"])
        self.assertTrue(send["result"]["isError"])
        self.assertEqual(send["result"]["content"][0]["text"],
                         "Team operation unconfirmed. Repeat exactly the same call. "
                         "If it fails, ask the operator.")
        self.assertTrue(submit["result"]["isError"])
        self.assertIn("unconfirmed", submit["result"]["content"][0]["text"])

    def test_handoff_can_finish_after_stdout_closes(self):
        self.native = m.Native(SimpleNamespace(actor="alice", expect_pool=SCOPE, contribute=True,
                                               spool=sys.executable, pool=str(Path(__file__).resolve())))
        receipt = dict(version=1, pool_sha256=SCOPE, agent="alice", revision=2, enabled=True, share_all=True)

        def wait(timeout=None):
            if timeout is not None and timeout < 2:
                raise subprocess.TimeoutExpired("spool", timeout)
            return 0

        with patch.object(subprocess, "Popen") as run:
            child = run.return_value
            child.stdout.read.return_value = m.encode(receipt)
            child.wait.side_effect = wait
            child.poll.return_value = 0
            [reply] = self.exchange(call(1, "send", id="x", to="bob", text="hi"), structured=True)
        self.assertFalse(reply["result"]["isError"])
        self.assertEqual(reply["result"]["structuredContent"], {"ok": True, "revision": 2})

    def test_slow_reads_say_to_try_again_and_slow_writes_stay_unconfirmed(self):
        self.native = m.Native(SimpleNamespace(actor="alice", expect_pool=SCOPE, contribute=True,
                                               spool=sys.executable, pool=str(Path(__file__).resolve())))
        texts = []
        for command in (call(1, "inbox"), call(2, "send", id="x", to="bob", text="hi")):
            held = threading.Event()
            with patch.object(subprocess, "Popen") as run, patch.object(m, "TIMEOUT", 0.1):
                child = run.return_value
                child.stdout.read.side_effect = lambda _, held=held: held.wait(timeout=5) and b""
                child.poll.return_value = None
                child.kill.side_effect = held.set
                [packet] = self.exchange(command)
            child.kill.assert_called_once()
            self.assertTrue(packet["result"]["isError"])
            texts.append(packet["result"]["content"][0]["text"])
        read, write = texts
        self.assertEqual(read, "Nothing read or changed. Spool timed out. Try again.")
        self.assertIn("unconfirmed", write)
        self.assertNotIn("Try again", write)

    def test_pick_looks_up_each_field_once(self):
        reads = []

        class Counted(dict):
            def get(self, key, default=None):
                reads.append(key)
                return super().get(key, default)

            def __getitem__(self, key):
                reads.append(key)
                return super().__getitem__(key)

        row = Counted(id="alice", pending=0, reporting=None, private="PRIVATE")
        keys = ("id", "pending", "reporting", "parent")
        self.assertEqual(m.pick(row, keys), dict(id="alice", pending=0))
        self.assertCountEqual(reads, keys)

    def test_bound_native_response_projection(self):
        envelope = dict(version=1, pool_sha256=SCOPE, revision=7, agent="alice", total=1, extra="PRIVATE")
        agent = dict(id="alice", role="agent", channel="local", provider="custom", pending=1,
                     reporting="unknown", private="PRIVATE")
        text = "visible project note"
        memory = dict(id="m", author="alice", source="agent", revision=2, updated_at=3, text=text,
                      sha256=hashlib.sha256(text.encode()).hexdigest(), private="PRIVATE")
        brief = dict(envelope, agents=[agent], memories=[memory], next_offset=None)
        inbox = dict(envelope, messages=[{"id": "q", "from": "bob", "to": "alice", "at": 4,
                                         "text": "hi", "extra": "PRIVATE"}])
        for op, report in (("brief", brief), ("inbox", inbox)):
            view = m.project(report, op, "alice", SCOPE, 0)
            self.assertNotIn("PRIVATE", str(view))
            self.assertNotIn("pool_sha256", view)
            if op == "brief":
                self.assertEqual(view["agents"][0]["reporting"], "unknown")
                self.assertEqual(view["agents"][0]["pending"], 1)
            with self.assertRaises(ValueError):
                m.project(report, op, "other", SCOPE, 0)
            with self.assertRaises(ValueError):
                m.project(report, op, "alice", "e" * 64, 0)
        inbox["messages"][0]["to"] = "bob"
        memory["text"] = "tampered"
        for op, report in (("brief", brief), ("inbox", inbox)):
            with self.assertRaises(ValueError):
                m.project(report, op, "alice", SCOPE, 0)
        receipt = m.project(dict(brief, enabled=True, share_all=True), "send", "alice", SCOPE, 0)
        self.assertEqual(receipt, {"ok": True, "revision": 7})
        with self.assertRaises(ValueError):
            m.project(dict(brief, agent="other", enabled=True, share_all=True),
                      "send", "alice", SCOPE, 0)

    def test_ascii_handoffs_skip_encoding_for_the_byte_limit(self):
        class Counted(str):
            encodes = 0

            def encode(self, *args, **kwargs):
                self.encodes += 1
                return super().encode(*args, **kwargs)

        text = Counted("x" * 4096)
        for i in range(16):
            row = {"id": f"h{i}", "from": "bob", "to": "alice", "at": 1, "text": text}
            self.assertEqual(m.message(row, "alice"), row)
        self.assertEqual(text.encodes, 0)
        self.assertFalse(m.plain("x" * 4097))
        self.assertTrue(m.plain("é" * 2048))
        self.assertFalse(m.plain("é" * 2049))

    def test_ascii_request_ids_skip_encoding_for_the_byte_limit(self):
        class Counted(str):
            encodes = 0

            def encode(self, *args, **kwargs):
                self.encodes += 1
                return super().encode(*args, **kwargs)

        ids = [Counted(f"req-{i}") for i in range(16)]
        for request_id in ids:
            self.assertTrue(m.valid_id(request_id))
        self.assertEqual(sum(request_id.encodes for request_id in ids), 0)
        self.assertFalse(m.valid_id(""))
        self.assertTrue(m.valid_id("x" * 256))
        self.assertFalse(m.valid_id("x" * 257))
        self.assertTrue(m.valid_id("é" * 128))
        self.assertFalse(m.valid_id("é" * 129))

    def test_inbox_checks_for_blank_text_without_trimming_handoffs(self):
        copied = []

        class Counted(str):
            def strip(self):
                value = super().strip()
                copied.append(len(value))
                return value

        text = Counted("x" * 4095 + "\n")
        messages = [{"id": f"h{i}", "from": "bob", "to": "alice", "at": 1, "text": text} for i in range(16)]
        row = dict(version=1, pool_sha256=SCOPE, revision=1, agent="alice", total=16, messages=messages)
        self.assertEqual(m.project(row, "inbox", "alice", SCOPE, 0)["messages"], messages)
        self.assertEqual(sum(copied), 0)
        for blank in ("", " \t\r\n", "\u2003"):
            with self.assertRaises(ValueError):
                m.message(dict(messages[0], text=blank), "alice")

    def test_inbox_validation_does_not_reread_id_or_reply_to(self):
        reads = []

        class Counted(dict):
            def get(self, key, default=None):
                reads.append(key)
                return super().get(key, default)

            def __getitem__(self, key):
                reads.append(key)
                return super().__getitem__(key)

        messages = [Counted({"id": f"h{i}", "from": "bob", "to": "alice", "at": 1,
                             "text": "work", "reply_to": f"q{i}"}) for i in range(16)]
        row = dict(version=1, pool_sha256=SCOPE, revision=1, agent="alice", total=16, messages=messages)
        self.assertEqual(m.project(row, "inbox", "alice", SCOPE, 0)["messages"], messages)
        self.assertEqual([reads.count(key) for key in ("id", "from", "reply_to")], [32, 32, 32])

    def test_inbox_projection_rejects_repeated_handoff_ids(self):
        handoff = {"id": "h", "from": "bob", "to": "alice", "at": 1, "text": "work"}
        row = dict(version=1, pool_sha256=SCOPE, revision=1, agent="alice", total=2,
                   messages=[handoff, dict(handoff)], next_offset=None)
        with self.assertRaises(ValueError):
            m.project(row, "inbox", "alice", SCOPE, 0)

    def test_brief_projection_rejects_repeated_note_ids(self):
        agent = dict(id="alice", role="agent", channel="local", provider="custom")
        text = "shared note"
        entry = dict(id="n", author="alice", source="agent", revision=1, updated_at=1, text=text,
                     sha256=hashlib.sha256(text.encode()).hexdigest())
        row = dict(version=1, pool_sha256=SCOPE, revision=1, agent="alice", total=2,
                   agents=[agent], memories=[entry, dict(entry)], next_offset=None)
        with self.assertRaises(ValueError):
            m.project(row, "brief", "alice", SCOPE, 0)

    def test_project_rejects_non_object_native_response(self):
        for bad in ([], None, "ok", 1):
            with self.assertRaises(ValueError):
                m.project(bad, "inbox", "alice", SCOPE, 0)

    def test_project_rejects_non_object_team_rows(self):
        base = dict(version=1, pool_sha256=SCOPE, revision=1, agent="alice", total=1, next_offset=None)
        agent = dict(id="alice", role="agent", channel="local", provider="custom")
        for bad in ([], None, "ok", 1):
            with self.assertRaises(ValueError):
                m.project(dict(base, messages=[bad]), "inbox", "alice", SCOPE, 0)
            with self.assertRaises(ValueError):
                m.project(dict(base, total=0, agents=[bad], memories=[]), "brief", "alice", SCOPE, 0)
            with self.assertRaises(ValueError):
                m.project(dict(base, agents=[agent], memories=[bad]), "brief", "alice", SCOPE, 0)

    def test_note_projection_omits_null_expires_at_and_checks_values(self):
        text = "shared note"
        entry = dict(id="n", author="alice", source="agent", revision=1, updated_at=1, text=text,
                     sha256=hashlib.sha256(text.encode()).hexdigest())
        self.assertEqual(m.note(dict(entry, expires_at=None), 1), entry)
        self.assertEqual(m.note(dict(entry, expires_at=2), 1), dict(entry, expires_at=2))
        for bad in (1, 0, True, "2"):
            with self.assertRaises(ValueError):
                m.note(dict(entry, expires_at=bad), 1)

    def test_profile_projection_omits_null_reporting_and_pending_and_checks_values(self):
        agent = dict(id="alice", role="agent", channel="local", provider="custom")
        self.assertEqual(m.profile(dict(agent, reporting=None, pending=None)), agent)
        self.assertEqual(m.profile(dict(agent, reporting="root", pending=0)),
                         dict(agent, reporting="root", pending=0))
        for bad in (dict(reporting="other"), dict(reporting=1), dict(pending=-1),
                    dict(pending=2049), dict(pending=True), dict(pending="0")):
            with self.assertRaises(ValueError):
                m.profile(dict(agent, **bad))

    def test_later_brief_pages_do_not_profile_the_roster_again(self):
        agents = [dict(id=name, role="agent", channel="local", provider="custom") for name in ("alice", "bob")]
        text = "shared note"
        notes = [dict(id=f"n{i}", author="bob", source="agent", revision=1, updated_at=1, text=text,
                      sha256=hashlib.sha256(text.encode()).hexdigest()) for i in range(13)]
        row = dict(version=1, pool_sha256=SCOPE, revision=1, agent="alice", total=13, agents=agents)
        with patch.object(m, "profile", wraps=m.profile) as check:
            first = m.project(dict(row, memories=notes[:12], next_offset=12), "brief", "alice", SCOPE, 0)
            later = m.project(dict(row, memories=notes[12:], next_offset=None), "brief", "alice", SCOPE, 12)
        self.assertEqual(check.call_count, len(agents))
        self.assertEqual(first["agents"], agents)
        self.assertNotIn("agents", later)
        self.assertEqual(later["memories"], notes[12:])
        with self.assertRaises(ValueError):
            m.project(dict(row, memories=[dict(notes[12], author="eve")], next_offset=None),
                      "brief", "alice", SCOPE, 12)
        for bad in ([{"id": "alice"}, {"id": "../bad"}], [{"id": "alice"}, "bob"]):
            with self.assertRaises(ValueError):
                m.project(dict(row, agents=bad, memories=notes[12:], next_offset=None),
                          "brief", "alice", SCOPE, 12)

    def test_first_brief_page_validates_each_member_id_once(self):
        agents = [dict(id=f"member{i}", role="agent", channel="local", provider="custom") for i in range(16)]
        agents[0]["id"] = "alice"
        row = dict(version=1, pool_sha256=SCOPE, revision=1, agent="alice", total=0,
                   agents=agents, memories=[], next_offset=None)
        with patch.object(m, "matches", wraps=m.matches) as check:
            view = m.project(row, "brief", "alice", SCOPE, 0)
        self.assertEqual(view["agents"], agents)
        member_ids = {a["id"] for a in agents}
        id_checks = sum(1 for c in check.call_args_list if c.args == (c.args[0], m.KEY) and c.args[0] in member_ids)
        self.assertEqual(id_checks, len(agents))

    def test_relay_keeps_local_provenance_and_requires_the_untrusted_label(self):
        relay = dict(transport="slack", source="inbound-" + "a" * 48, root="question", untrusted=True)
        row = {"id": "relay-" + "f" * 48, "from": "operator", "to": "alice", "at": 4, "text": "Reported."}
        view = m.message(dict(row, relay=dict(relay, thread="PRIVATE", workspace="PRIVATE")), "alice")
        self.assertEqual(view, dict(row, relay=relay))
        for bad in [row, dict(row, relay=None), dict(row, relay=relay, id="ordinary"),
                    dict(row, relay=relay, reply_to="question"), dict(row, relay=relay, **{"from": "bob"}),
                    *(dict(row, relay=dict(relay, **change)) for change in
                      [dict(transport="other"), dict(source="other"), dict(root="123.123456"),
                       dict(untrusted=False), dict(untrusted=1)])]:
            with self.assertRaises(ValueError):
                m.message(bad, "alice")
        self.assertEqual(m.message(dict(row, id="ordinary"), "alice"), dict(row, id="ordinary"))
        self.assertEqual(m.message(dict(row, id="ordinary", relay=None), "alice"), dict(row, id="ordinary"))

    def test_ordinary_inbox_messages_skip_the_relay_id_pattern_check(self):
        messages = [{"id": f"h{i}", "from": "bob", "to": "alice", "at": 1, "text": "work"} for i in range(16)]
        row = dict(version=1, pool_sha256=SCOPE, revision=1, agent="alice", total=16, messages=messages)
        with patch.object(m, "matches", wraps=m.matches) as check:
            self.assertEqual(m.project(row, "inbox", "alice", SCOPE, 0)["messages"], messages)
        self.assertEqual(sum(1 for c in check.call_args_list if c.args[1] == m.RELAY), 0)
        with self.assertRaises(ValueError):
            m.message(dict(messages[0], id="relay-" + "f" * 48), "alice")

    def test_cannot_bind_operator_or_relative_paths(self):
        fields = dict(contribute=False, expect_pool=SCOPE, pool=str(Path(__file__).resolve()),
                      spool=sys.executable, actor="alice")
        for change in (dict(actor="operator"), dict(actor="bad/actor"), dict(spool="spool"),
                       dict(pool="pool.json"), dict(expect_pool="BAD")):
            with self.assertRaises(ValueError):
                m.Native(SimpleNamespace(**dict(fields, **change)))

    @unittest.skipIf(os.name == "nt", "POSIX executable fixtures")
    def test_native_timeout_output_cap_and_a_newer_program(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td).resolve()
            exe = root / "spool"
            pool = root / "pool.json"
            pool.write_bytes(b"{}")
            args = SimpleNamespace(actor="alice", contribute=False, pool=pool, spool=exe, expect_pool=SCOPE)
            for script in ("import time; time.sleep(8)", "print('x' * 2500000)"):
                exe.write_text(f"#!{sys.executable} -I\n{script}\n")
                exe.chmod(0o700)
                native = m.Native(args)
                with patch.object(m, "TIMEOUT", 0.35), self.assertRaises(ValueError):
                    native.call("spool_team_inbox", {}, threading.Event())
            for mode, calls in ((0o700, 1), (0o600, 0)):
                exe.unlink()
                exe.write_text("newer")
                exe.chmod(mode)
                with patch.object(subprocess, "Popen", side_effect=ValueError) as run, self.assertRaises(ValueError):
                    native.call("spool_team_inbox", {}, threading.Event())
                self.assertEqual(run.call_count, calls)

    @unittest.skipIf(os.name == "nt", "POSIX executable fixtures")
    def test_native_rejects_symlinked_spool_parent_directory(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td).resolve()
            real_dir = root / "bin"
            other_dir = root / "other"
            real_dir.mkdir()
            other_dir.mkdir()
            exe = real_dir / "spool"
            fake = other_dir / "spool"
            for path in (exe, fake):
                path.write_text("exe")
                path.chmod(0o700)
            pool = root / "pool.json"
            pool.write_bytes(b"{}")
            args = SimpleNamespace(actor="alice", contribute=False, pool=pool, spool=exe, expect_pool=SCOPE)
            native = m.Native(args)
            exe.unlink()
            real_dir.rmdir()
            real_dir.symlink_to(other_dir)
            with patch.object(subprocess, "Popen") as run, self.assertRaises(ValueError):
                native.call("spool_team_inbox", {}, threading.Event())
            run.assert_not_called()

@unittest.skipUnless(ENGINE, "set SPOOL_BIN to run with a native Spool CLI")
class Native(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.spool = Path(ENGINE).resolve(strict=True)
        self.pool = self.root / "pool.json"
        self.config = {
            "version": 1, "default": "solo",
            "groups": {"offline": {"billing": "local", "limit": 10, "slots": 1}},
            "resources": {name: {"group": "offline", "command": ["never-run"], "units": 1, "context_bytes": 8192}
                          for name in ("alice", "bob")},
            "actions": {"solo": {"writer": "alice"}, "another": {"writer": "bob"}},
        }
        self.pool.write_bytes(m.encode(self.config))
        self.env = {"SYSTEMROOT": os.environ["SYSTEMROOT"]} if os.name == "nt" else {}
        self.scope = self.command("status")["pool_sha256"]

    def command(self, *args):
        proc = subprocess.run([self.spool, "--pool", self.pool, "team", *args], env=self.env, cwd=self.root,
                              capture_output=True, timeout=5, check=True)
        return json.loads(proc.stdout)

    def bridge(self, actor, *commands, contribute=False, scope=None):
        argv = [sys.executable, "-B", "-I", "-S", str(Path(m.__file__).resolve()), "--spool", self.spool,
                "--pool", self.pool, "--expect-pool", scope or self.scope, "--actor", actor, "--structured"]
        if contribute:
            argv.append("--contribute")
        proc = subprocess.run(argv, env=self.env, cwd=self.root, input=frames(*commands),
                              capture_output=True, timeout=12, check=True)
        self.assertFalse(proc.stderr)
        self.assertNotIn(str(self.root).encode(), proc.stdout)
        self.assertNotIn(self.scope.encode(), proc.stdout)
        by_id = {packet["id"]: packet for packet in map(json.loads, proc.stdout.splitlines())}
        self.assertEqual(len(by_id), len(commands))
        return [by_id[cmd["id"]]["result"] for cmd in commands]

    def test_native_handoff_receipts_revision_and_revocation(self):
        status = self.command("init", "--share-all")
        first, retry, note, brief, wrong = self.bridge(
            "alice", call(1, "send", to="bob", id="handoff", text="Try the offline worker."),
            call(2, "send", to="bob", id="handoff", text="Try the offline worker."),
            call(3, "remember", id="notes", text="Initial plan\nNo network."),
            call(4, "brief", query="offline plan", offset=0),
            call(5, "remember", id="notes", text="Unreviewed overwrite", expect="0" * 64), contribute=True)
        self.assertEqual(first["structuredContent"], {"ok": True, "revision": status["revision"] + 1})
        self.assertEqual(first, retry)
        self.assertEqual(note["structuredContent"]["revision"], status["revision"] + 2)
        entry = brief["structuredContent"]["memories"][0]
        self.assertEqual(entry["text"], "Initial plan\nNo network.")
        self.assertTrue(wrong["isError"])
        [updated] = self.bridge("alice", call(1, "remember", id="notes", text="Updated plan", expect=entry["sha256"]),
                                contribute=True)
        self.assertFalse(updated["isError"])
        inbox, reply, foreign, ack, empty = self.bridge(
            "bob", call(1, "inbox"), call(2, "send", id="response", reply_to="handoff", to="alice", text="Received."),
            call(3, "remember", id="notes", text="Another author", expect=entry["sha256"]),
            call(4, "ack", id="handoff"), call(5, "inbox"), contribute=True)
        self.assertEqual(inbox["structuredContent"]["messages"][0]["text"], "Try the offline worker.")
        self.assertTrue(foreign["isError"])
        self.assertFalse(reply["isError"])
        self.assertFalse(ack["isError"])
        self.assertEqual(empty["structuredContent"]["total"], 0)
        [answer] = self.bridge("alice", call("read", "inbox"))
        self.assertEqual(answer["structuredContent"]["messages"][0]["reply_to"], "handoff")
        self.command("sharing", "local", "--revision", str(ack["structuredContent"]["revision"]))
        blocked = self.bridge("alice", call(1, "brief"), call(2, "inbox"),
                              call(3, "send", to="bob", id="late", text="PRIVATE"), contribute=True)
        self.assertTrue(all(r["isError"] for r in blocked))
        self.assertNotIn("PRIVATE", str(blocked))

    def test_native_docs_are_text_and_say_what_to_do_about_a_wrong_page(self):
        self.command("init", "--share-all")
        ask = lambda index, name, **fields: request(index, "tools/call", name="spool_" + name, arguments=fields)
        found, page, gone, news = self.bridge("alice", ask(1, "docs", find="free claude reset"), ask(2, "docs", page="vault"),
                                              ask(3, "docs", page="nothing"), ask(4, "changelog"))
        for reply, has in ((found, "From `spool docs "), (page, "# "), (news, "## v")):
            self.assertIn(has, reply["content"][0]["text"])
            self.assertNotIn("structuredContent", reply)
        self.assertTrue(gone["isError"])
        self.assertIn("Leave out `page`", gone["content"][0]["text"])

    def test_native_local_only_and_stale_pool(self):
        status = self.command("init")
        local = self.bridge("alice", call(1, "brief"), call(2, "remember", id="secret", text="PRIVATE"),
                            contribute=True)
        self.assertTrue(all(r["isError"] for r in local))
        self.command("sharing", "all", "--revision", str(status["revision"]))
        self.assertFalse(self.bridge("alice", call(1, "brief"))[0]["isError"])
        self.assertTrue(self.bridge("unknown", call(1, "brief"))[0]["isError"])
        self.config["groups"]["offline"]["limit"] += 1
        self.pool.write_bytes(m.encode(self.config))
        stale = self.bridge("alice", call(1, "brief"), call(2, "remember", id="secret", text="PRIVATE"),
                            contribute=True)
        self.assertTrue(all(r["isError"] for r in stale))


if __name__ == "__main__":
    unittest.main()
