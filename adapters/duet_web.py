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
import socket
import sys
import urllib.request

PAGE = "claude.ai/duet"
LONG = 4000


def file_desk(path, action, text):
    path = Path(path)
    state = json.loads(path.read_text()) if path.exists() else {
        "reply": "On it.",
        "texts": ["Ready."],
        "needs_input": False,
        "log": [],
    }
    if action == "talk":
        state.setdefault("log", []).append(text)
        state.setdefault("texts", []).append(text)
        reply = state.get("reply", "On it.")
        if reply:
            state["texts"].append(reply)
        path.write_text(json.dumps(state))
        return {"ok": True, "reply": reply, "text": "\n".join(state["texts"])}
    body = "\n".join(state.get("texts") or [])
    if state.get("needs_input"):
        body = (body + "\nNeeds input").strip()
    return {"ok": True, "text": body, "reply": state.get("reply")}


def chrome_tabs(port):
    with urllib.request.urlopen(f"http://127.0.0.1:{port}/json/list", timeout=5) as got:
        return json.loads(got.read().decode())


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

SCRIPT_TALK = """
((message) => {
  const fields = [...document.querySelectorAll('[contenteditable="true"],textarea')]
    .filter(el => el.offsetParent !== null);
  const field = fields.find(el => /message|ask|chat|prompt/i.test(
    (el.getAttribute('aria-label') || el.getAttribute('placeholder') || el.innerText || '')
  )) || fields[0];
  if (!field) return {ok:false, why:'no field'};
  field.focus();
  if (field.tagName === 'TEXTAREA') field.value = message;
  else field.innerText = message;
  field.dispatchEvent(new Event('input', {bubbles:true}));
  const send = [...document.querySelectorAll('button')].find(b =>
    /^send$/i.test((b.innerText || b.getAttribute('aria-label') || '').trim()));
  if (send) send.click();
  else field.dispatchEvent(new KeyboardEvent('keydown', {key:'Enter', bubbles:true}));
  return {ok:true};
})
"""


def chrome_desk(action, text):
    port = os.environ.get("SPOOL_CHROME_DEBUG", "9222")
    tabs = chrome_tabs(port)
    tab = next((t for t in tabs if PAGE in (t.get("url") or "")), None)
    if not tab or not tab.get("webSocketDebuggerUrl"):
        raise OSError("Open Chrome with remote debugging and a signed-in claude.ai/duet tab")
    sock = ws_connect(tab["webSocketDebuggerUrl"])
    try:
        cdp(sock, 1, "Runtime.enable")
        if action == "talk":
            expr = f"({SCRIPT_TALK})({json.dumps(text)})"
            result = cdp(sock, 2, "Runtime.evaluate", {
                "expression": expr, "returnByValue": True, "awaitPromise": False,
            })
            said = (result.get("result") or {}).get("value") or {}
            if not said.get("ok"):
                raise OSError(said.get("why") or "Duet web had no place to write")
        result = cdp(sock, 3, "Runtime.evaluate", {
            "expression": SCRIPT_READ, "returnByValue": True,
        })
        body = ((result.get("result") or {}).get("value") or "")[:LONG]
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
        out = {"ok": False, "why": type(error).__name__}
    json.dump(out, sys.stdout)


if __name__ == "__main__":
    main()
