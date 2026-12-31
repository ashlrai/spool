#!/usr/bin/env python3
"""Read or write Claude Duet on the web, without the Mac desktop app.

Standard input is {"action":"talk"|"read","text":"..."}. A test points
SPOOL_DUET_WEB at a JSON file. Otherwise this talks to Chrome's remote
debugging port, where a signed-in tab of claude.ai/duet must already be open.
The address of that page never leaves as a credential: only the reply text.
"""
import json
import os
from pathlib import Path
import re
import socket
import sys
import time
import urllib.request

# The start of the address. Any page can have these words further back in its own.
PAGE = re.compile(r"https://claude\.ai/duet(?=[/?#]|$)")
LONG = 4000
TICK = 0.2
# So long can the page take to see the new words, and to let them go once Send was pressed.
READY, GONE = 5, 15
NO_TAB = "Open Chrome with remote debugging and a signed-in claude.ai/duet tab"
BEGUN = ("Claude Duet on the web has a message that somebody began to write. Spool leaves it alone. "
         "Send or delete it, then Spool can write there.")
NOT_SENT = ("The page of Claude Duet did not take the message, so it was not sent. "
            "See there whether a limit is reached.")


def file_desk(path, action, text):
    path = Path(path)
    state = json.loads(path.read_text()) if path.exists() else {
        "reply": "On it.",
        "texts": ["Ready."],
        "needs_input": False,
        "log": [],
    }
    if action == "talk":
        if state.get("field") not in (None, "", text):
            raise OSError(BEGUN)
        if state.get("off"):
            raise OSError(NOT_SENT)
        if state.get("lost"):
            return {"ok": True, "sent": None}
        state.setdefault("log", []).append(text)
        state.setdefault("texts", []).append(text)
        reply = state.get("reply", "On it.")
        if reply:
            state["texts"].append(reply)
        path.write_text(json.dumps(state))
        return {"ok": True, "sent": True, "reply": reply, "text": "\n".join(state["texts"])}
    body = "\n".join(state.get("texts") or [])
    if state.get("needs_input"):
        body = (body + "\nNeeds input").strip()
    return {"ok": True, "text": body, "reply": state.get("reply")}


def chrome_tabs(port):
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/json/list", timeout=5) as got:
            return json.loads(got.read().decode())
    except (OSError, ValueError):
        return []  # No Chrome is there, and that is as good as no tab.


def ws_connect(url):
    # ws://127.0.0.1:port/devtools/page/ID
    rest = url.split("://", 1)[1]
    host, path = rest.split("/", 1)
    name, port = host.split(":")
    sock = socket.create_connection((name, int(port)), 5)
    key = "dGhlIHNhbXBsZSBub25jZQ=="
    sock.sendall(
        f"GET /{path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\n"
        f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n"
        f"Sec-WebSocket-Version: 13\r\n\r\n".encode()
    )
    buf = b""
    while b"\r\n\r\n" not in buf:
        chunk = sock.recv(4096)
        if not chunk:
            raise OSError("Chrome closed the debugging connection")
        buf += chunk
    return sock


def ws_send(sock, payload):
    data = payload.encode()
    header = bytearray([0x81])
    n = len(data)
    mask = b"\x11\x22\x33\x44"
    if n < 126:
        header.append(0x80 | n)
    elif n < 65536:
        header.append(0x80 | 126)
        header.extend(n.to_bytes(2, "big"))
    else:
        header.append(0x80 | 127)
        header.extend(n.to_bytes(8, "big"))
    header.extend(mask)
    masked = bytes(b ^ mask[i % 4] for i, b in enumerate(data))
    sock.sendall(header + masked)


def ws_recv(sock):
    def read(n):
        buf = b""
        while len(buf) < n:
            chunk = sock.recv(n - len(buf))
            if not chunk:
                raise OSError("Chrome closed the debugging connection")
            buf += chunk
        return buf

    header = read(2)
    n = header[1] & 0x7F
    if n == 126:
        n = int.from_bytes(read(2), "big")
    elif n == 127:
        n = int.from_bytes(read(8), "big")
    if header[1] & 0x80:
        mask = read(4)
        data = bytes(b ^ mask[i % 4] for i, b in enumerate(read(n)))
    else:
        data = read(n)
    return data.decode()


def cdp(sock, n, method, params=None):
    ws_send(sock, json.dumps({"id": n, "method": method, "params": params or {}}))
    while True:
        msg = json.loads(ws_recv(sock))
        if msg.get("id") == n:
            if "error" in msg:
                raise OSError(msg["error"].get("message", "Chrome refused"))
            return msg.get("result") or {}


SCRIPT_READ = """
(() => {
  const text = (document.body && document.body.innerText) || "";
  // What was said last stands at the end.
  return text.slice(-4000);
})()
"""

# One step in the field: what it held before, and whether the step was done. Each looks and acts
# in one go, so nothing that a person types comes in between.
SCRIPT_FIELD = """
((step, text, last) => {
  const fields = [...document.querySelectorAll('[contenteditable="true"],textarea')]
    .filter(el => el.offsetParent !== null);
  const field = fields.find(el => /message|ask|chat|prompt/i.test(
    (el.getAttribute('aria-label') || el.getAttribute('placeholder') || el.innerText || '')
  )) || fields[0];
  if (!field) return [null, false];
  const value = field.tagName === 'TEXTAREA' ? 'value' : 'innerText';
  // A field can change the spaces and lines of what is written there, and hold a letter that nobody sees.
  const words = text => text.replace(/[\\u200b-\\u200d\\ufeff]/g, '').split(/\\s+/).filter(Boolean).join(' ');
  const put = text => {
    field.focus();
    field[value] = text;
    field.dispatchEvent(new Event('input', {bubbles:true}));
    return true;
  };
  const press = () => {
    const send = [...document.querySelectorAll('button')].find(b =>
      /^send$/i.test((b.innerText || b.getAttribute('aria-label') || '').trim()));
    const off = send && (send.disabled || send.getAttribute('aria-disabled') === 'true');
    // Some pages show Send only once they have seen the words, and some have none.
    if (off || !send && !last) return false;
    if (send) send.click();
    else field.dispatchEvent(new KeyboardEvent('keydown', {key:'Enter', bubbles:true}));
    return true;
  };
  let held = words(field[value] || '');
  // Some show their own name while they are empty.
  if (['aria-label', 'placeholder'].some(name => held === words(field.getAttribute(name) || ''))) held = '';
  const own = held === words(text);
  if (step === 'write') return [held, (own || !held) && put(text)];
  if (step === 'press') return [held, own && !!held && press()];
  if (step === 'back') return [held, own && put('')];
  return [held, false];
})
"""


def ticks(seconds):
    """Wait a little each time, and say when it is the last."""
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        time.sleep(TICK)
        yield time.monotonic() >= end


def talk(page, text):
    """Write it and press Send. Only a field that is empty again says that it went out. None means
    that nobody knows."""
    held, done = page("write", text)
    if held is None:
        raise OSError("The page of Claude Duet has no field to write in")
    if not done:
        raise OSError(BEGUN)
    own, pressed = "", False
    try:
        for last in ticks(READY):
            # The page may show the words in its own way.
            own = own or page("look")[0] or ""
            pressed = page("press", own, last)[1]
            if pressed:
                break
        for _ in ticks(GONE if pressed else 0):
            if page("look")[0] == "":
                return True
        taken = page("back", own)[1]
    except (OSError, ValueError):
        return None
    if pressed and not taken:
        return None
    raise OSError(NOT_SENT)


def chrome_desk(action, text):
    tabs = chrome_tabs(os.environ.get("SPOOL_CHROME_DEBUG", "9222"))
    tab = next((t for t in tabs if PAGE.match(t.get("url") or "")), None)
    if not tab or not tab.get("webSocketDebuggerUrl"):
        raise OSError(NO_TAB)
    sock = ws_connect(tab["webSocketDebuggerUrl"])
    try:
        cdp(sock, 1, "Runtime.enable")

        def run(script):
            result = cdp(sock, 2, "Runtime.evaluate", {"expression": script, "returnByValue": True})
            return (result.get("result") or {}).get("value")

        if action == "talk":
            def page(step, text="", last=False):
                return run(f"({SCRIPT_FIELD})({json.dumps(step)},{json.dumps(text)},{json.dumps(last)})") or [None, False]

            return {"ok": True, "sent": talk(page, text)}
        body = (run(SCRIPT_READ) or "")[:LONG]
        return {"ok": True, "text": body, "reply": body}
    finally:
        sock.close()


def main():
    ask = json.load(sys.stdin)
    action = ask.get("action") or "read"
    text = (ask.get("text") or "")[:LONG]
    try:
        fake = os.environ.get("SPOOL_DUET_WEB")
        out = file_desk(fake, action, text) if fake else chrome_desk(action, text)
    except (OSError, ValueError, KeyError, json.JSONDecodeError) as error:
        out = {"ok": False, "why": str(error) or type(error).__name__}
    json.dump(out, sys.stdout)


if __name__ == "__main__":
    main()
