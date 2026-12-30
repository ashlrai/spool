"""Duet on the web, from a made-up file. No test opens Chrome or claude.ai."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).parent
sys.path.insert(0, str(HERE))

import duet_web  # noqa: E402


class DuetWeb(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name) / "web.json"
        self.path.write_text(json.dumps({"reply": "On it.", "texts": ["Ready."]}))

    def run_web(self, action, text=""):
        out = subprocess.run(
            [sys.executable, "-I", "-S", "-B", HERE / "duet_web.py"],
            check=True,
            input=json.dumps({"action": action, "text": text}).encode(),
            capture_output=True,
            env=dict(os.environ, SPOOL_DUET_WEB=str(self.path)),
        )
        self.assertEqual(out.stderr, b"")
        return json.loads(out.stdout)

    def test_a_talk_writes_once_and_keeps_the_reply(self):
        got = self.run_web("talk", "Please take issue 12.")
        self.assertTrue(got["ok"])
        self.assertEqual(got["reply"], "On it.")
        again = json.loads(self.path.read_text())
        self.assertEqual(again["log"], ["Please take issue 12."])
        read = self.run_web("read")
        self.assertIn("On it.", read["text"])

    def test_a_long_page_is_read_from_its_end(self):
        page = "globalThis.document = {body: {innerText: 'Old. '.repeat(2000) + 'The last answer.'}};"
        script = f"{page} console.log(JSON.stringify({duet_web.SCRIPT_READ.strip()}))"
        out = subprocess.run(["node", "-e", script], check=True, capture_output=True, text=True)
        text = json.loads(out.stdout)
        self.assertEqual(len(text), 4000)
        self.assertTrue(text.endswith("Old. The last answer."))

    def test_needs_input_is_visible_when_reading(self):
        state = json.loads(self.path.read_text())
        state["needs_input"] = True
        self.path.write_text(json.dumps(state))
        self.assertIn("Needs input", self.run_web("read")["text"])


if __name__ == "__main__":
    unittest.main()
