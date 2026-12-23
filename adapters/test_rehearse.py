"""The rehearsal of a tool with a new version. Every tool here is made up."""

import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import rehearse

WORKER = str(Path(__file__).with_name("worker.py").resolve())
# Asks where it was led to and prints what it got, each tool in its own way. The file
# beside it says how it behaves.
TOOL = r"""#!%s
import json, os, pathlib, re, sys, urllib.request
me = pathlib.Path(sys.argv[0]).resolve()
home = pathlib.Path(os.environ["HOME"])
assert home.name.startswith("rehearse-") and "--shell" not in sys.argv
how = (me.parent / "how").read_text()
if me.name == "claude":
    base, path = os.environ["ANTHROPIC_BASE_URL"], "/v1/messages"
elif me.name == "codex":
    base, path = re.search('base_url="([^"]+)/v1"', " ".join(sys.argv))[1], "/v1/responses"
else:
    base, path = re.search('base_url = "([^"]+)/v1"', (home / ".grok/config.toml").read_text())[1], "/v1/chat/completions"
asked = json.dumps(dict(model="made-up", task=sys.stdin.read() + " ".join(sys.argv)))
request = urllib.request.Request(base + path, asked.encode(), {"content-type": "application/json"})
said = ""
for line in urllib.request.urlopen(request).read().decode().splitlines():
    if line.startswith("data: {"):
        event = json.loads(line[6:])
        delta = event.get("delta") or (event.get("choices") or [{}])[0].get("delta") or {}
        said += delta if isinstance(delta, str) else delta.get("text") or delta.get("content") or ""
if how == "other":  # The form is known, but this is no edit.
    said = said.replace("answer.txt", "other.txt")
if how == "silent":
    said = "Something else"
usage = dict(input_tokens=1, output_tokens=2)
if how == "new":
    lines = [dict(type="begin", subtype="room", where=str(home)), dict(type="speech", words=said)]
elif me.name == "codex":
    lines = [dict(type="item.completed", item=dict(type="agent_message", text=said)), dict(type="turn.completed", usage=usage)]
else:
    lines = [dict(type="assistant", message=dict(content=[dict(type="text", text=said)])),
             dict(type="result", subtype="success", is_error=False, result=said, usage=usage)]
for line in lines:
    print(json.dumps(line))
sys.exit(3 if how == "broken" else 0)
""" % sys.executable


@unittest.skipIf(os.name == "nt", "a tool is led to the stand-in by a script of a shell")
class Rehearsal(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.bin = Path(temporary.name).resolve() / "bin"
        self.bin.mkdir()
        for tool in ("claude", "codex", "grok"):
            (self.bin / tool).write_text(TOOL, encoding="utf-8")
            (self.bin / tool).chmod(0o700)
        change = patch.dict(os.environ, PATH=f"{self.bin}:{os.environ['PATH']}")
        change.start()
        self.addCleanup(change.stop)

    def rehearse(self, how, **commands):
        (self.bin / "how").write_text(how)
        said = rehearse.main({name: [sys.executable, "-I", WORKER, *words] for name, words in commands.items()})
        self.assertEqual((said["version"], list(said["workers"])), (1, list(commands)))
        return list(said["workers"].values())

    def test_an_answer_in_the_known_form_is_understood(self):
        remote = "--allow-remote"
        said = self.rehearse(
            "known", codex=["codex", remote], grok=["grok", remote, "--model", "some"],
            glm=["glm", remote, "--model", "some"],
            opus=["claude", remote, "--replace", "--project", "/nowhere", "--shell", "--timeout", "9"])
        self.assertEqual(said, [{"state": "understood"}] * 4)

    def test_a_new_form_is_told_with_its_lines(self):
        said, = self.rehearse("new", opus=["claude", "--allow-remote"])
        self.assertEqual((said["state"], said["kinds"]), ("misread", ["begin/room", "speech"]))
        self.assertTrue(said["stage"])
        self.assertEqual(json.loads(said["lines"][0])["where"], "ROOM")
        self.assertIn(rehearse.MARK, said["lines"][1])

    def test_what_says_nothing_about_the_form_is_unknown(self):
        for how in ("silent", "broken", "other"):
            with self.subTest(how):
                self.assertEqual(self.rehearse(how, opus=["claude", "--allow-remote"]), [{"state": "unknown"}])
        (self.bin / "claude").unlink()
        with patch.object(rehearse.shutil, "which", return_value=None):
            self.assertEqual(self.rehearse("known", opus=["claude", "--allow-remote"]), [{"state": "unknown"}])

    def test_nothing_is_left_behind(self):
        with tempfile.TemporaryDirectory() as room, patch.object(tempfile, "tempdir", room):
            self.rehearse("known", opus=["claude", "--allow-remote"])
            self.assertEqual(os.listdir(room), [])


if __name__ == "__main__":
    unittest.main()
