"""Let a program use a key it never holds.

The program calls http://127.0.0.1:PORT/api.example.com/... with a stand-in
where the key belongs. This swaps the stand-in for the key, only in headers
and only on the way to a host the key is meant for. If an answer quotes the
key, the name goes back instead. Nothing here is logged or written down.

Reads one line of JSON, prints its port, and ends when its input closes.
"""

import base64
import binascii
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import re
import ssl
import sys
import threading

CHUNK = 64 * 1024
# These describe one connection, not the message (RFC 9110, 7.6.1). Without
# Accept-Encoding the answer arrives as plain bytes, where a key can be seen.
HOP = {
    "accept-encoding", "connection", "content-length", "expect", "host", "keep-alive",
    "proxy-authenticate", "proxy-authorization", "proxy-connection", "te", "trailer",
    "transfer-encoding", "upgrade",
}
LOCAL = re.compile(r"(?:127\.0\.0\.1|localhost)(?::[0-9]{1,5})?")


class Refused(Exception):
    def __init__(self, status, why):
        super().__init__(why)
        self.status = status


def trust():
    """Verify every certificate, without SSLKEYLOGFILE."""
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.load_default_certs()
    # Python from python.org comes to a Mac with no root certificates. Use the
    # set that macOS itself maintains, so a fresh computer can connect.
    if (
        sys.platform == "darwin"
        and not context.cert_store_stats()["x509_ca"]
        and not ssl.get_default_verify_paths().capath
    ):
        context.load_verify_locations("/etc/ssl/cert.pem")
    return context


def connect(host, timeout=600):
    """Agents wait a long time for a model. Only this computer goes without TLS."""
    if LOCAL.fullmatch(host):
        return http.client.HTTPConnection(host, timeout=timeout)
    return http.client.HTTPSConnection(host, timeout=timeout, context=trust())


class Scrub:
    """Replace keys in a stream. Only an ending that may start a key waits."""

    def __init__(self, keys):
        self.keys = [(k["secret"].encode(), f"[{k['name']}]".encode()) for k in keys]
        self.rest = b""

    def feed(self, data, last=False):
        data = self.rest + data
        for secret, name in self.keys:
            data = data.replace(secret, name)
        wait = 0
        if not last:
            for secret, _ in self.keys:
                ends = range(min(len(secret) - 1, len(data)), wait, -1)
                wait = next((n for n in ends if data.endswith(secret[:n])), wait)
        self.rest = data[len(data) - wait:]
        return data[:len(data) - wait]


def unlock(keys, host, headers):
    """The headers with every stand-in replaced, and the keys that were used."""
    used, out = [], []

    def swap(text):
        for k in keys:
            if k["ticket"] in text:
                if host not in k["hosts"]:
                    raise Refused(403, f"{k['name']} may not go to {host}")
                text = text.replace(k["ticket"], k["secret"])
                used.append(k)
        return text

    for name, value in headers:
        scheme, _, rest = value.partition(" ")
        if name.lower() == "authorization" and scheme.lower() == "basic":
            # Git and Stripe send the key as half of a name and password.
            try:
                pair = base64.b64decode(rest.strip(), validate=True).decode()
            except (binascii.Error, UnicodeDecodeError):
                raise Refused(400, "the Authorization header is not valid") from None
            value = f"{scheme} {base64.b64encode(swap(pair).encode()).decode()}"
        else:
            value = swap(value)
        out.append((name, value))
    if not used:
        raise Refused(401, "send the stand-in from the environment where the key belongs")
    return out, used


class Door(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    keys = ()

    def log_message(self, *_):
        pass

    def body(self):
        if "chunked" in self.headers.get("Transfer-Encoding", "").lower():
            while size := int(self.rfile.readline(100).split(b";")[0], 16):
                while size:
                    data = self.rfile.read(min(size, CHUNK))
                    if not data:
                        raise ConnectionError
                    size -= len(data)
                    yield data
                self.rfile.readline(100)
            while self.rfile.readline(CHUNK).strip():
                pass
            return
        left = int(self.headers.get("Content-Length") or 0)
        while left > 0:
            data = self.rfile.read(min(left, CHUNK))
            if not data:
                raise ConnectionError
            left -= len(data)
            yield data

    def say(self, status, why):
        data = json.dumps({"error": f"Spool vault: {why}"}).encode()
        self.close_connection = True
        self.send_response_only(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    def forward(self):
        self.started = False
        try:
            self.through()
        except Refused as error:
            self.say(error.status, str(error))
        except (OSError, ValueError, http.client.HTTPException):
            # The reason could quote a header, so only the host is named.
            self.close_connection = True
            if not self.started:
                self.say(502, "the service could not be reached")

    def through(self):
        # A web page must not reach this by pointing its own name here.
        port = self.server.server_address[1]
        if self.headers.get("Host") not in (f"127.0.0.1:{port}", f"localhost:{port}"):
            raise Refused(400, "unexpected Host header")
        if self.headers.get("Upgrade"):
            raise Refused(501, "WebSockets are not supported")
        host, slash, rest = self.path[1:].partition("/")
        host = host.lower()
        if not any(host in k["hosts"] for k in self.keys):
            raise Refused(404, "start the path with a host that one of these keys may go to")
        drop = HOP | {n.strip().lower() for n in self.headers.get("Connection", "").split(",")}
        kept = [(n, v) for n, v in self.headers.items() if n.lower() not in drop]
        headers, used = unlock(self.keys, host, kept)
        chunked = "chunked" in self.headers.get("Transfer-Encoding", "").lower()
        length = self.headers.get("Content-Length")
        upstream = connect(host)
        try:
            upstream.putrequest(
                self.command, slash + rest or "/", skip_host=True, skip_accept_encoding=True)
            upstream.putheader("Host", host)
            for name, value in headers:
                upstream.putheader(name, value)
            if chunked:
                upstream.putheader("Transfer-Encoding", "chunked")
            elif length:
                upstream.putheader("Content-Length", str(int(length)))
            upstream.endheaders()
            for data in self.body():
                upstream.send(b"%x\r\n%s\r\n" % (len(data), data) if chunked else data)
            if chunked:
                upstream.send(b"0\r\n\r\n")
            self.back(upstream.getresponse(), host, used)
        finally:
            upstream.close()

    def back(self, answer, host, used):
        clean = lambda text: Scrub(used).feed(text.encode("latin-1", "replace"), True).decode("latin-1")
        empty = self.command == "HEAD" or answer.status in (204, 304)
        stream = not empty and self.request_version != "HTTP/1.0"
        self.started = True
        self.send_response_only(answer.status, clean(answer.reason or ""))
        for name, value in answer.getheaders():
            if name.lower() in HOP:
                continue
            if name.lower() == "location":
                # Stay on this path while the service only moves the page.
                here = f"http://127.0.0.1:{self.server.server_address[1]}/{host}"
                value = re.sub(rf"^https?://{re.escape(host)}(?=/|$)", here, value, flags=re.I)
            self.send_header(name, clean(value))
        if stream:
            self.send_header("Transfer-Encoding", "chunked")
        elif empty and answer.getheader("Content-Length"):
            self.send_header("Content-Length", answer.getheader("Content-Length"))
        elif not empty:
            self.close_connection = True
        self.end_headers()
        if empty:
            return
        scrub = Scrub(used)
        while True:
            data = answer.read1(CHUNK)
            out = scrub.feed(data, not data)
            if out:
                self.wfile.write(b"%x\r\n%s\r\n" % (len(out), out) if stream else out)
                self.wfile.flush()
            if not data:
                break
        if stream:
            self.wfile.write(b"0\r\n\r\n")

    do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = do_HEAD = do_OPTIONS = forward


class Server(ThreadingHTTPServer):
    daemon_threads = True
    # Someone else on this computer must not be able to take the port over.
    allow_reuse_address = False

    def handle_error(self, *_):
        pass


def serve(keys):
    return Server(("127.0.0.1", 0), type("Keys", (Door,), {"keys": tuple(keys)}))


def main():
    server = serve(json.loads(sys.stdin.readline())["keys"])
    threading.Thread(target=server.serve_forever, daemon=True).start()
    print(server.server_address[1], flush=True)
    sys.stdin.read()


if __name__ == "__main__":
    main()
