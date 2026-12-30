"""Duet on the web, from a made-up file or a made-up Chrome. No test opens a real one or claude.ai."""
import io
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest import mock

HERE = Path(__file__).parent
sys.path.insert(0, str(HERE))

import duet_web  # noqa: E402

# A page with a field and a Send button, as little of it as the script looks at. `send` says how
# the button is: on, off, late (it sees the words a moment later), stuck (a press does nothing) or none.
PAGE = r"""
const S = JSON.parse(process.argv[1]), sent = [];
class Part {
  constructor(tag, names, text) {Object.assign(this, {tagName: tag, names, offsetParent: {}, innerText: text})}
  getAttribute(name) {return this.names[name] ?? null}
  focus() {}
  dispatchEvent(event) {
    if (event.type === 'input' && S.send === 'late') setTimeout(() => {send.disabled = !field.innerText}, 300);
    if (event.key === 'Enter' && S.send === 'none') go();
  }
  click() {if (!this.disabled && S.send !== 'stuck') go()}
}
const go = () => {sent.push(field.innerText); field.innerText = ''};
const field = new Part('DIV', {'aria-label': 'Message Duet'}, S.field || '');
const send = new Part('BUTTON', {}, 'Send');
send.disabled = ['off', 'late'].includes(S.send);
globalThis.Event = class {constructor(type, more) {Object.assign(this, {type}, more)}};
globalThis.KeyboardEvent = Event;
globalThis.document = {body: {innerText: 'Ready.'},
  querySelectorAll: what => what === 'button' ? (S.send === 'none' ? [] : [send]) : [field]};
require('readline').createInterface({input: process.stdin}).on('line', line => {
  const value = line === '"end"' ? {sent, field: field.innerText} : (0, eval)(JSON.parse(line));
  console.log(JSON.stringify(value));
});
"""


class Chrome:
    """Its debugging port. Every tab shows the same page, and `used` holds which ones were asked."""

    def __init__(self, urls, **page):
        self.urls, self.used, self.dies = urls, [], page.pop("dies", False)
        self.page = subprocess.Popen(["node", "-e", PAGE, json.dumps(page)], text=True,
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.door = socket.create_server(("127.0.0.1", 0))
        self.port = self.door.getsockname()[1]
        threading.Thread(target=self.serve, daemon=True).start()

    def eval(self, script):
        self.page.stdin.write(json.dumps(script) + "\n")
        self.page.stdin.flush()
        return json.loads(self.page.stdout.readline())

    def close(self):
        end = self.eval("end")
        self.door.close()
        self.page.communicate()
        return end

    def serve(self):
        while True:
            try:
                sock, _ = self.door.accept()
            except OSError:
                return
            with sock, sock.makefile("rb") as read:
                path = read.readline().split()[1].decode()
                while read.readline().strip():
                    pass
                if path == "/json/list":
                    tabs = [{"url": url, "webSocketDebuggerUrl": f"ws://127.0.0.1:{self.port}/tab/{n}"}
                            for n, url in enumerate(self.urls)]
                    body = json.dumps(tabs).encode()
                    sock.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n" % len(body) + body)
                    continue
                self.used.append(int(path.rsplit("/", 1)[1]))
                sock.sendall(b"HTTP/1.1 101 Switching Protocols\r\n\r\n")
                self.talk(sock, read)

    def talk(self, sock, read):
        while head := read.read(2):
            size = head[1] & 127
            if size > 125:
                size = int.from_bytes(read.read(2 if size == 126 else 8), "big")
            mask = read.read(4)
            ask = json.loads(bytes(b ^ mask[n % 4] for n, b in enumerate(read.read(size))))
            result = {}
            if ask["method"] == "Runtime.evaluate":
                result = {"result": {"value": self.eval(ask["params"]["expression"])}}
                if self.dies and '"press"' in ask["params"]["expression"]:
                    return
            body = json.dumps({"id": ask["id"], "result": result}).encode()
            head = bytes([129, len(body)]) if len(body) < 126 else b"\x81\x7e" + len(body).to_bytes(2, "big")
            sock.sendall(head + body)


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


class DuetInChrome(unittest.TestCase):
    TAB = "https://claude.ai/duet/chat/1"
    TEXT = "Please take issue 12.\n\nIt is a small one."

    def ask(self, chrome, action="talk"):
        """What Spool hears, without the long waits for a page that never lets go."""
        ask, out = json.dumps({"action": action, "text": self.TEXT}), io.StringIO()
        port = {"SPOOL_CHROME_DEBUG": str(chrome.port), "SPOOL_DUET_WEB": ""}
        with mock.patch.dict(os.environ, port), mock.patch.multiple(duet_web, READY=1, GONE=1), \
                mock.patch("sys.stdin", io.StringIO(ask)), mock.patch("sys.stdout", out):
            duet_web.main()
        return json.loads(out.getvalue())

    def talk(self, **page):
        chrome = Chrome([self.TAB], **page)
        return self.ask(chrome), chrome.close()

    def test_a_message_went_out_once_the_field_is_empty_again(self):
        # The field can hold a letter that nobody sees, or show its own name.
        for page in ({"send": "on"}, {"send": "late"}, {"send": "none"}, {"send": "on", "field": "\ufeff\n"},
                     {"send": "on", "field": "Message Duet"}):
            said, end = self.talk(**page)
            self.assertEqual((said["ok"], said["sent"]), (True, True), page)
            self.assertEqual(end, {"sent": [self.TEXT], "field": ""}, page)

    def test_what_a_person_began_to_write_stays_as_it_is(self):
        for way in ("on", "off"):
            said, end = self.talk(send=way, field="Dear all, half a page")
            self.assertFalse(said["ok"])
            self.assertIn("somebody began to write", said["why"])
            self.assertEqual(end, {"sent": [], "field": "Dear all, half a page"})

    def test_a_message_that_the_page_did_not_take_is_taken_back_and_was_not_sent(self):
        for way in ("off", "stuck"):
            said, end = self.talk(send=way)
            self.assertFalse(said["ok"], way)
            self.assertIn("not sent", said["why"])
            self.assertEqual(end, {"sent": [], "field": ""}, way)
        # What Spool left there before is its own.
        said, end = self.talk(send="on", field=self.TEXT.replace("\n", " "))
        self.assertEqual((said["sent"], end["sent"]), (True, [self.TEXT]))

    def test_nobody_knows_what_came_of_it_if_chrome_ends_at_send(self):
        chrome = Chrome([self.TAB], send="on", dies=True)
        self.assertEqual(self.ask(chrome), {"ok": True, "sent": None})
        self.assertEqual(chrome.close()["sent"], [self.TEXT])

    def test_only_a_tab_of_duet_gets_the_message(self):
        others = ["https://example.com/new?about=https://claude.ai/duet", "http://claude.ai/duet",
                  "https://claude.ai.example.com/duet", "https://example.com/claude.ai/duet",
                  "https://claude.ai/duets", "https://claude.ai/chat/1#claude.ai/duet"]
        chrome = Chrome(others + [self.TAB], send="on")
        self.assertTrue(self.ask(chrome)["ok"])
        self.assertEqual(chrome.used, [len(others)])
        chrome.close()
        chrome = Chrome(others, send="on")
        for action in ("talk", "read"):
            said = self.ask(chrome, action)
            self.assertFalse(said["ok"])
            self.assertIn("signed-in claude.ai/duet tab", said["why"])
        self.assertEqual((chrome.used, chrome.close()["sent"]), ([], []))
        # The same words help when there is no Chrome at all.
        self.assertEqual(self.ask(chrome), said)


if __name__ == "__main__":
    unittest.main()
