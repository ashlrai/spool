"""Let a program use a key it never holds.

The program calls http://127.0.0.1:PORT/api.example.com/... with a stand-in
where the key belongs. This swaps the stand-in for the key, only in headers
and only on the way to a host the key is meant for. If an answer quotes the
key, the name goes back instead. Nothing here is logged or written down but
the time each key was last used.

Reads one line of JSON, prints its port, and ends when its input closes.
"""

import base64
import binascii
import functools
import heapq
import html
import http.client
from http.server import BaseHTTPRequestHandler
import json
from pathlib import Path
import re
import select
import socket
import socketserver
import ssl
import sys
import threading

CHUNK = 64 * 1024
# These describe one connection, not the message (RFC 9110, 7.6.1). The answer
# is asked for as plain bytes instead, where a key can be seen.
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


@functools.cache  # Reading every root certificate again for each request is slow.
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


def forms(secret):
    """The key itself, and the encodings a careless program often prints."""
    pct = lambda fmt: "".join(chr(b) if bytes((b,)).isalnum() or chr(b) in "-_.~" else fmt % b for b in secret).encode()
    encoded = base64.b64encode(secret)
    urlsafe = encoded.replace(b"+", b"-").replace(b"/", b"_")
    text = secret.decode()
    found = {secret, secret.hex().encode(), secret.hex().upper().encode(),
             json.dumps(text)[1:-1].encode(),
             json.dumps(text, ensure_ascii=False)[1:-1].encode(),
             html.escape(text).encode(), html.escape(text, quote=False).encode(),
             encoded, encoded.rstrip(b"="), urlsafe, urlsafe.rstrip(b"="),
             pct("%%%02X"), pct("%%%02x")}
    # http.client sends header values as Latin-1.
    if not text.isascii() and all(ord(c) < 256 for c in text):
        found.add(text.encode("latin-1"))
        found.add(json.dumps(text, ensure_ascii=False)[1:-1].encode("latin-1"))
        found.add(html.escape(text).encode("latin-1"))
        found.add(html.escape(text, quote=False).encode("latin-1"))
    return [form for form in found if form]


@functools.lru_cache(maxsize=128)
def table(pairs):
    """Every encoding of these keys. A reply used to rebuild this for each header."""
    markers = {name: f"[{json.dumps(name)[1:-1]}]".encode() for name, _ in pairs}
    entries = [(form, markers[name]) for name, secret in pairs for form in forms(secret.encode())]
    entries.sort(key=lambda item: len(item[0]), reverse=True)
    return tuple(entries)


class Whole:
    """Replace overlapping forms longest first."""

    def __init__(self, entries):
        forms = tuple(dict.fromkeys(form for form, _ in entries))
        self.rank = {form: n for n, form in enumerate(forms)}
        self.search = re.compile(
            b"(?=(" + b"|".join(re.escape(form) for form in forms) + b"))"
        ).finditer

    def spans(self, data):
        found = []
        for hit in self.search(data):
            start = hit.start()
            form = hit[1]
            found.append((self.rank[form], start, start + len(form), form))
        # Keep matches in byte order so feed can walk back from a partial key.
        return found

    def sub(self, replace, data, spans):
        if not spans:
            return data
        if len(spans) == 1:
            _, start, end, form = spans[0]
            return b"".join((data[:start], replace(form), data[end:]))
        out, at = [], 0
        for start, end, form in self.choose(spans):
            out += [data[at:start], replace(form)]
            at = end
        out.append(data[at:])
        return b"".join(out)

    def choose(self, spans):
        # Spans come in byte order. Check the furthest end so far and the
        # next start. A shorter fallback can only shrink a span.
        chosen, pending, right = [], [], 0
        for i, span in enumerate(spans):
            _, start, end, form = span
            if start < right or (i + 1 < len(spans) and spans[i + 1][1] < end):
                pending.append(span)
            else:
                chosen.append((start, end, form))
            right = max(right, end)
        if not pending:
            return chosen
        lo = pending[0][1]
        used = bytearray(max(end for _, _, end, _ in pending) - lo)
        heapq.heapify(pending)
        while pending:
            _, start, end, form = heapq.heappop(pending)
            free = used.find(b"\x01", start - lo, end - lo)
            if free < 0:
                used[start - lo:end - lo] = b"\x01" * (end - start)
                chosen.append((start, end, form))
                continue
            for stop in range(free + lo, start, -1):
                piece = form[:stop - start]
                if piece in self.rank:
                    heapq.heappush(pending, (self.rank[piece], start, stop, piece))
                    break
        return sorted(chosen)


@functools.lru_cache(maxsize=128)
def passes(entries):
    """The two searches over a chunk, however many forms. A reply used to go over each
    chunk once per form, and compare its ending with the start of every form."""
    whole = Whole(entries)
    prefixes = dict.fromkeys(form[:n] for form, _ in entries for n in range(len(form) - 1, 0, -1))
    part = re.compile(b"(?:" + b"|".join(map(re.escape, prefixes)) + b")\\Z")
    used = frozenset(b"".join(part for item in entries for part in item))
    # A form that two keys share keeps the name of the first, as before.
    return whole, part, dict(reversed(entries)), used


class Scrub:
    """Replace keys in a stream. Only an ending that may start a key waits."""

    def __init__(self, keys, extra=()):
        entries = table(tuple((k["name"], k["secret"]) for k in keys))
        if extra:
            more = table(tuple((k["name"], k["secret"]) for k in extra))
            entries = tuple(sorted((*entries, *more), key=lambda item: len(item[0]), reverse=True))
        self.keys = entries
        self.whole, self.part, self.names, self.used = passes(entries)
        # No ending longer than the longest form minus one can start a form.
        self.cut = len(entries[0][0]) - 1 if entries else 0
        self.rest = b""

    def feed(self, data, last=False):
        # No key, so nothing is held back or replaced.
        if not self.keys:
            return data
        data = self.rest + data
        stop = len(data)
        spans = self.whole.spans(data)
        if not last:
            found = self.part.search(data, max(0, stop - self.cut))
            if found:
                start = found.start()
                for _, begin, end, _ in reversed(spans):
                    if begin < start < end:
                        start = begin
                stop = start
        self.rest = data[stop:]
        spans = [span for span in spans if span[2] <= stop]
        return self.whole.sub(lambda form: self.names[form], data[:stop], spans)


@functools.lru_cache(maxsize=128)
def tickets(standins):
    """One search for every stand-in, however many keys."""
    unique = tuple(sorted(dict.fromkeys(standin for standin in standins if standin), key=len, reverse=True))
    return re.compile("|".join(re.escape(standin) for standin in unique) or "(?!)").sub


def prepare(keys):
    """The stand-ins for these keys, and one search for them all."""
    standins = {}
    for key in keys:
        standins.setdefault(key["ticket"], key)
    letters = {letter for standin in standins for letter in standin}
    boundary = next((chr(n) for n in range(sys.maxunicode + 1) if chr(n) not in letters), None)
    return standins, tickets(tuple(standins)), boundary


def unlock(keys, host, headers, prepared=None, used_keys=None):
    """The headers with every stand-in replaced, and the pairs that hold a key."""
    used, pairs, out = [], [], []
    if prepared is None:
        prepared = prepare(keys)
    standins, scan, boundary = prepared

    units = []
    for name, value in headers:
        scheme, _, rest = value.partition(" ")
        basic = name.lower() == "authorization" and scheme.lower() == "basic"
        if basic:
            # Git and Stripe send the key as half of a name and password.
            try:
                value = base64.b64decode(rest.strip(), validate=True).decode()
            except (binascii.Error, UnicodeDecodeError):
                raise Refused(400, "the Basic Authorization header is not valid UTF-8 base64; base64-encode the UTF-8 credentials after Basic") from None
        units.append((name, value, scheme, basic))

    last = [None] * len(units)
    checked = set()

    def use(hit, n):
        key = standins[hit[0]]
        if hit[0] not in checked:
            checked.add(hit[0])
            if host not in key["hosts"]:
                allowed = ", ".join(sorted(key["hosts"]))
                why = f"{key['name']} may only go to {allowed}, not {host}" if allowed else f"{key['name']} has no allowed hosts"
                raise Refused(403, why)
        used.append(key)
        last[n] = key
        return key["secret"]

    texts = [text for _, text, _, _ in units]
    if boundary is None or len(texts) < 2:
        values = [scan(lambda hit, n=n: use(hit, n), text) for n, text in enumerate(texts)]
    else:
        ends, widths, at = [], [], 0
        for text in texts:
            widths.append(len(text))
            ends.append(at + len(text))
            at += len(text) + 1
        index = 0

        def swap(hit):
            nonlocal index
            while hit.start() >= ends[index]:
                index += 1
            secret = use(hit, index)
            widths[index] += len(secret) - (hit.end() - hit.start())
            return secret

        joined = scan(swap, boundary.join(texts))
        values, at = [], 0
        for width in widths:
            values.append(joined[at:at + width])
            at += width + 1

    for n, (name, _, scheme, basic) in enumerate(units):
        value = values[n]
        if basic:
            value = base64.b64encode(value.encode()).decode()
            if last[n]:
                pairs.append({**last[n], "secret": value})
            value = f"{scheme} {value}"
        out.append((name, value))
    if not used:
        names = ", ".join(sorted({k["name"] for k in keys if host in k["hosts"]}))
        standin = f"the stand-in for {names}" if names else "the stand-in"
        why = (
            "no stand-in found in the request headers. "
            f"Read {standin} from the environment and put it in the header where the key belongs"
        )
        raise Refused(401, why)
    if used_keys is not None:
        used_keys.extend(used)
    return out, pairs


class Door(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    keys = ()
    allowed_hosts = frozenset()

    def log_message(self, *_):
        pass

    def take(self, size):
        while size:
            data = self.rfile.read(min(size, CHUNK))
            if not data:
                raise Refused(400, "the upload ended before it was complete")
            size -= len(data)
            yield data

    def body(self, chunked):
        if not chunked:
            yield from self.take(int(self.headers.get("Content-Length") or 0))
            return
        bad = Refused(400, "the chunked body is not valid")
        while True:
            line = self.rfile.readline(100)
            raw = line.split(b";")[0].strip()
            if not line.endswith(b"\r\n") or not re.fullmatch(rb"[0-9a-fA-F]+", raw):
                raise bad
            size = int(raw, 16)
            if not size:
                break
            yield from self.take(size)
            if self.rfile.readline(100) != b"\r\n":
                raise bad
        while (line := self.rfile.readline(CHUNK)) != b"\r\n":
            if not line.endswith(b"\r\n"):
                raise bad

    def say(self, status, why):
        data = json.dumps({"error": f"Spool vault: {why}"}).encode()
        self.close_connection = True
        self.send_response_only(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        if status == 401:
            # Git asks without a password first, and sends it only after this.
            self.send_header("WWW-Authenticate", 'Basic realm="Spool vault"')
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)
        # A client that is still sending would see a broken connection, not this.
        self.connection.shutdown(socket.SHUT_WR)
        self.connection.settimeout(2)
        while self.rfile.read1(CHUNK):
            pass

    def forward(self):
        self.started = False
        self.host = None
        try:
            self.through()
        except Refused as error:
            self.say(error.status, str(error))
        except (OSError, ValueError, http.client.HTTPException) as error:
            # The reason could quote a header, so only the host is named.
            self.close_connection = True
            if self.started:
                return
            who = self.host or "the service"
            if isinstance(error, socket.timeout):
                # The request may have arrived, so asking again could repeat work.
                self.say(504, f"{who} took too long, and may still have acted on the request; check whether it acted before trying again")
            else:
                self.say(502, f"{who} could not be reached; check the network or service status before trying again")

    def through(self):
        # A web page must not reach this by pointing its own name here.
        port = self.server.server_address[1]
        if self.command == "CONNECT":
            raise Refused(501, f"CONNECT is not supported; call http://127.0.0.1:{port}/api.example.com/v1/x with the stand-in instead")
        fields = []
        watched = ("host", "upgrade", "connection", "transfer-encoding", "content-length")
        found = {name: [] for name in watched}
        for name, value in self.headers.raw_items():
            fields.append((name, value))
            lower = name.lower()
            if lower in found:
                found[lower].append(value)
        hosts = found["host"]
        if len(hosts) != 1 or hosts[0].lower() not in (f"127.0.0.1:{port}", f"localhost:{port}"):
            raise Refused(400, f"send one Host header set to 127.0.0.1:{port} or localhost:{port}")
        if any("websocket" in v.lower() for v in found["upgrade"]):
            raise Refused(501, "WebSockets are not supported")
        # A query may follow the host at once, as in a rewritten Location.
        host, rest = re.match(r"([^/?]*)/?(.*)", self.path[1:]).groups()
        host = host.lower()
        if host not in self.allowed_hosts:
            allowed = ", ".join(sorted(self.allowed_hosts))
            why = f"start the path with an allowed host: {allowed}" if allowed else "no keys are available"
            raise Refused(404, why)
        self.host = host
        # In a part of an answer, half a key would pass unseen.
        drop = HOP | {"range"} | {n.strip().lower() for v in found["connection"] for n in v.split(",")}
        kept = [(n, v) for n, v in fields if n.lower() not in drop]
        if any("\r" in v or "\n" in v for _, v in kept):
            raise Refused(400, "a request header is folded over more than one line")
        if any(not re.fullmatch(r"[!#$%&'*+\-.^_`|~0-9A-Za-z]+", n) for n, _ in kept):
            raise Refused(400, "a request header name is not valid")
        if any(c < " " or c == "\x7f" for c in rest):
            raise Refused(400, "the request path contains control characters")
        # Some clients send letters outside ASCII as they are.
        path = "/" + re.sub(r"[^\x00-\x7f]", lambda c: f"%{ord(c[0]):02X}", rest)
        transfer = found["transfer-encoding"]
        codings = [
            n.strip().lower()
            for v in transfer
            for n in v.split(",")
            if n.strip()
        ]
        if (
            (transfer and not codings)
            or any(n not in ("identity", "chunked") for n in codings)
            or codings.count("chunked") > 1
            or (codings and codings[-1] != "chunked")
        ):
            raise Refused(400, "the Transfer-Encoding header is not valid")
        chunked = "chunked" in codings
        lengths = [v.strip(" \t") for v in found["content-length"]]
        if len(set(lengths)) > 1 or any(not re.fullmatch(r"[0-9]+", v) for v in lengths):
            raise Refused(400, "the Content-Length header is not valid")
        if lengths and codings:
            raise Refused(400, "the request cannot have both Content-Length and Transfer-Encoding")
        # The keys are noted only after they are sent.
        used = []
        headers, pairs = unlock(self.keys, host, kept, self.prepared, used)
        def send_head(conn):
            conn.putrequest(self.command, path, skip_host=True)
            conn.putheader("Host", host)
            for name, value in headers:
                conn.putheader(name, value)
            if chunked:
                conn.putheader("Transfer-Encoding", "chunked")
            elif lengths:
                conn.putheader("Content-Length", str(int(lengths[0])))
            try:
                conn.endheaders()
            except ssl.SSLCertVerificationError as error:
                why = f"the certificate of {host} was not accepted ({error.verify_message}), so nothing was sent"
                fix = "check this computer's clock, root certificates and any proxy before trying again"
                raise Refused(502, f"{why}; {fix}") from None

        upstream = self.server.borrow(host)
        reused = upstream.sock is not None
        keep = False
        try:
            try:
                send_head(upstream)
            except socket.timeout:
                raise
            except OSError as error:
                # Even a fresh connection can fail after sending a whole POST.
                if not reused and upstream.sock is None:
                    raise
                if self.command not in ("GET", "HEAD", "OPTIONS", "PUT", "DELETE"):
                    raise Refused(502, f"{host} gave no answer, and may still have acted on the request; check whether it acted before trying again") from None
                if not reused or not isinstance(error, (ConnectionError, ssl.SSLEOFError)):
                    raise
                upstream.close()
                upstream = connect(host)
                send_head(upstream)
            for mark in dict.fromkeys(k["mark"] for k in used):
                try:
                    mark = Path(mark)
                    if not mark.is_symlink():
                        mark.touch()
                except OSError:
                    pass
            gone = False

            def send(data):
                # A service may answer and hang up mid-upload, as when a limit is reached.
                nonlocal gone
                if not gone:
                    try:
                        upstream.send(data)
                    except socket.timeout:
                        raise
                    except OSError:
                        gone = True

            # The whole upload is still read, so the program can hear that answer.
            for data in self.body(chunked):
                send(b"%x\r\n%s\r\n" % (len(data), data) if chunked else data)
            if chunked:
                send(b"0\r\n\r\n")
            try:
                answer = upstream.getresponse()
            except socket.timeout:
                raise
            except (OSError, http.client.HTTPException):
                # It was reached, so asking again could repeat work.
                raise Refused(502, f"{host} gave no answer, and may still have acted on the request; check whether it acted before trying again") from None
            # A service may quote any key it knows, not only the one it was sent.
            try:
                self.back(answer, host, pairs)
            except Refused as error:
                # It answered, so asking again could repeat work.
                raise Refused(error.status, f"{error}; it answered {answer.status} and may still have acted on the request; check whether it acted before trying again") from None
            keep = not gone and not answer.will_close and answer.isclosed()
        finally:
            if keep:
                self.server.give_back(host, upstream)
            else:
                upstream.close()

    def back(self, answer, host, extra=()):
        empty = self.command == "HEAD" or answer.status in (204, 304)
        fields = answer.getheaders()
        watched = ("content-length", "transfer-encoding", "content-encoding", "content-range", "connection")
        found = {name: [] for name in watched}
        for name, value in fields:
            lower = name.lower()
            if "\r" in value or "\n" in value:
                raise Refused(502, "the service sent a folded answer header")
            if lower in found:
                found[lower].append(value)
        lengths = [v.strip(" \t") for v in found["content-length"]]
        codings = [v.strip().lower() for v in found["transfer-encoding"]]
        encoding = ", ".join(found["content-encoding"]) if found["content-encoding"] else None
        content_range = ", ".join(found["content-range"]) if found["content-range"] else None
        connection = ", ".join(found["connection"])
        if (
            len(set(lengths)) > 1
            or any(not re.fullmatch(r"[0-9]+", v) for v in lengths)
            or codings not in ([], ["chunked"])
            or (lengths and codings)
        ):
            raise Refused(502, "the service sent an answer whose length was not clear")
        # No upgrade was asked for, so the bytes after this are not HTTP.
        if answer.status == 101:
            raise Refused(502, "the service tried to switch protocols, where a key could not be seen")
        # Another response still follows an interim 1xx status on the same connection.
        if 100 <= answer.status < 200:
            raise Refused(502, "the service sent an unexpected interim answer")
        # Some services compress without being asked, and a key would pass unseen.
        if not empty and (encoding or "identity").strip().lower() != "identity":
            raise Refused(502, "the service sent a compressed answer, where a key could not be seen")
        # A part of an answer can start in the middle of a key.
        if not empty and (answer.status == 206 or content_range):
            raise Refused(502, "the service sent a part of an answer, where a key could not be seen")
        scrub = Scrub(self.keys, extra) if extra else Scrub(self.keys)
        stream = not empty and self.request_version != "HTTP/1.0"
        drop = HOP | {n.strip().lower() for n in connection.split(",")}
        kept = [answer.reason or ""]
        for name, value in fields:
            if name.lower() in drop:
                continue
            if name.lower() in ("link", "location"):
                # Stay on this path while the service moves or continues a page.
                here = f"http://{self.headers['Host']}/{host}"
                there = rf"(^|<)(?:(?:https?:)?//(?:[^\s@/?#<>]*@)?{re.escape(host)}(?::(?:80|443))?(?=[/?#>]|$)|(?=/(?!/)))"
                value = re.sub(there, rf"\g<1>{here}", value, flags=re.I)
            kept.extend((name, value))
        raw = [part.encode("latin-1", "replace") for part in kept]
        boundary = None
        if len(raw) > 1:
            joined = b"".join(raw)
            boundary = next(
                (bytes((n,)) for n in range(256)
                 if n not in scrub.used and n not in joined),
                None,
            )
        if boundary is None:
            cleaned = [scrub.feed(item, True).decode("latin-1") for item in raw]
        else:
            cleaned = [part.decode("latin-1") for part in scrub.feed(boundary.join(raw), True).split(boundary)]
        self.started = True
        self.send_response_only(answer.status, cleaned[0])
        for name, value in zip(cleaned[1::2], cleaned[2::2]):
            self.send_header(name, value)
        if stream:
            self.send_header("Transfer-Encoding", "chunked")
        elif empty and lengths:
            self.send_header("Content-Length", lengths[0])
        elif not empty:
            self.close_connection = True
        self.end_headers()
        if empty:
            # A 304 may describe chunked encoding, but no chunks follow.
            answer.close()
            return
        while True:
            data = answer.read1(CHUNK)
            if not data and answer.length:
                raise http.client.IncompleteRead(b"")
            out = scrub.feed(data, not data)
            if out:
                self.wfile.write(b"%x\r\n%s\r\n" % (len(out), out) if stream else out)
                self.wfile.flush()
            if not data:
                break
        if stream:
            self.wfile.write(b"0\r\n\r\n")

    do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = do_HEAD = do_OPTIONS = do_CONNECT = forward


# HTTPServer would first look this computer's name up, for seconds on some Macs.
class Server(socketserver.ThreadingTCPServer):
    daemon_threads = True
    # Someone else on this computer must not be able to take the port over.
    allow_reuse_address = False
    # Agents ask many things at once. The usual five in line turns some away.
    request_queue_size = 512

    def server_bind(self):
        # TCPServer looks this computer's name up here too.
        self.socket.bind(self.server_address)
        self.server_address = self.socket.getsockname()

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.pool = {}
        self.pool_lock = threading.Lock()

    def borrow(self, host):
        with self.pool_lock:
            idle = self.pool.get(host)
            while idle:
                conn = idle.pop()
                if conn.sock is not None:
                    try:
                        ready, _, _ = select.select([conn.sock], [], [], 0)
                        ready = ready or getattr(conn.sock, "pending", lambda: 0)()
                    except (OSError, TypeError, ValueError):
                        ready = True
                    if not ready:
                        return conn
                conn.close()
        return connect(host)

    def give_back(self, host, conn):
        if conn.sock is not None:
            with self.pool_lock:
                idle = self.pool.setdefault(host, [])
                if len(idle) < 16:
                    idle.append(conn)
                    return
        conn.close()

    def server_close(self):
        with self.pool_lock:
            for idle in self.pool.values():
                for conn in idle:
                    conn.close()
            self.pool.clear()
        super().server_close()

    def handle_error(self, *_):
        pass


def serve(keys):
    keys = tuple(keys)
    # This finds the service. unlock still checks the host for each key in use.
    hosts = frozenset(h for k in keys for h in k["hosts"])
    door = type("Keys", (Door,), {"keys": keys, "prepared": prepare(keys), "allowed_hosts": hosts})
    return Server(("127.0.0.1", 0), door)


def main():
    try:
        keys = json.loads(sys.stdin.readline())["keys"]
        if not isinstance(keys, list) or any(
            not isinstance(key, dict)
            or any(not isinstance(key.get(field), str) for field in ("name", "secret", "ticket", "mark"))
            or not isinstance(key.get("hosts"), list)
            or any(not isinstance(host, str) for host in key["hosts"])
            for key in keys
        ):
            raise TypeError
    except (json.JSONDecodeError, KeyError, TypeError):
        print(
            "Spool vault: expected one line of JSON with a keys list; "
            "each key needs name, secret, ticket, hosts and mark",
            file=sys.stderr,
        )
        raise SystemExit(1) from None
    for key in keys:
        # through() lowercases the host in the path, and host names ignore case.
        key["hosts"] = [host.lower() for host in key["hosts"]]
    server = serve(keys)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    print(server.server_address[1], flush=True)
    sys.stdin.read()


if __name__ == "__main__":
    main()
