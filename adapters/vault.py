"""Let a program use a key it never holds.

The program calls http://127.0.0.1:PORT/api.example.com/... with a stand-in
where the key belongs. This swaps the stand-in for the key, only in headers
and only on the way to a host the key is meant for. If an answer quotes the
key, the name goes back instead. Nothing here is logged or written down but
the time each key was last used.

Reads one line of JSON, prints its port, and ends when its input closes.
"""

import base64
import bisect
import functools
import heapq
from email.errors import MissingHeaderBodySeparatorDefect
import html
import http.client
from http.server import BaseHTTPRequestHandler
import json
import os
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
PARENT = re.compile(r"(?:^|[/<\\])(?:%2e|\.){2}(?=[/\\?#>]|$)", re.I)
TOKEN = r"[!#$%&'*+\-.^_`|~0-9A-Za-z]+"
# Header names joined by ":", which no parsed name holds, so one search checks them all.
NAMES = rf"{TOKEN}(?::{TOKEN})*"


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
        try:
            context.load_verify_locations("/etc/ssl/cert.pem")
        except OSError:
            raise Refused(500, "the root certificates in /etc/ssl/cert.pem could not be read, so nothing was sent; restore that file or install certificates for this Python, then try again") from None
    return context


def connect(host, timeout=600):
    """Agents wait a long time for a model. Only this computer goes without TLS."""
    if LOCAL.fullmatch(host):
        return http.client.HTTPConnection(host, timeout=timeout)
    return http.client.HTTPSConnection(host, timeout=timeout, context=trust())


def forms(secret):
    """The key itself, and the encodings a careless program often prints."""
    pct = lambda fmt: "".join(chr(b) if bytes((b,)).isalnum() or chr(b) in "-_.~" else fmt % b for b in secret).encode()
    upper, lower = pct("%%%02X"), pct("%%%02x")
    encoded = base64.urlsafe_b64encode(secret)
    standard = base64.b64encode(secret)
    hexed = secret.hex()
    text = secret.decode()
    latin1 = text.encode("latin-1") if all(ord(c) <= 255 for c in text) else secret
    escaped_html = html.escape(text)
    found = {secret, latin1, hexed.encode(), hexed.upper().encode(),
             standard, standard.rstrip(b"="),
             encoded, encoded.rstrip(b"="),
             upper, lower,
             upper.replace(b"%20", b"+"), lower.replace(b"%20", b"+"),
             upper.replace(b"%2F", b"/"), lower.replace(b"%2f", b"/"),
             escaped_html.encode(),
             escaped_html.replace("&#x27;", "'").encode(),
             escaped_html.replace("&#x27;", "&#39;").encode(),
             # Jinja and Go write both quotes as decimal numbers.
             escaped_html.replace("&#x27;", "&#39;").replace("&quot;", "&#34;").encode(),
             escaped_html.replace("&#x27;", "&apos;").encode(),
             html.escape(text, quote=False).encode()}
    for ascii_only in (True, False):
        escaped = json.dumps(text, ensure_ascii=ascii_only)[1:-1]
        found.update((escaped.encode(), escaped.replace("/", "\\/").encode()))
        for variant in (escaped, escaped.replace("/", "\\/")):
            found.add(re.sub(r"\\u[0-9a-f]{4}", lambda hit: hit[0][:2] + hit[0][2:].upper(), variant).encode())
        # Go writes these three this way in JSON unless told not to.
        found.add(escaped.replace("&", "\\u0026").replace("<", "\\u003c").replace(">", "\\u003e").encode())
    return [form for form in found if form]


@functools.lru_cache(maxsize=128)
def table(pairs):
    """Every encoding of these keys. A reply used to rebuild this for each header."""
    shared = {secret: forms(secret.encode()) for secret in dict.fromkeys(secret for _, secret in pairs)}
    entries = []
    for name, secret in pairs:
        label = f"[{name}]".encode()
        entries.extend((form, label) for form in shared[secret])
    entries.sort(key=lambda item: len(item[0]), reverse=True)
    return tuple(entries)


@functools.lru_cache(maxsize=128)
def merged(entries, more):
    """Both tables, longest form first. Each name and password request used to sort them again."""
    return tuple(sorted((*entries, *more), key=lambda item: len(item[0]), reverse=True))


class Whole:
    """Replace overlapping forms longest first."""

    def __init__(self, entries):
        self.rank = {form: n for n, form in enumerate(dict.fromkeys(form for form, _ in entries))}
        # Only these lengths can be a shorter form. An overlap used to try every byte of a long key.
        self.lengths = sorted({len(form) for form in self.rank}, reverse=True)
        # A separator of answer headers must avoid these. Each answer used to search every form.
        self.taken = frozenset(b"".join(form + label for form, label in entries))
        self.search = re.compile(
            b"(?=(" + b"|".join(re.escape(form) for form in self.rank) + b"))"
        ).finditer

    def spans(self, data):
        spans = []
        for hit in self.search(data):
            form = hit[1]
            spans.append((self.rank[form], hit.start(), hit.end(1), form))
        return spans

    def sub(self, replace, data, spans=None):
        if not self.rank:
            return data
        if spans is None:
            spans = self.spans(data)
        following = iter(spans)
        next(following, None)
        if all(left[2] <= right[1] for left, right in zip(spans, following)):
            chosen = [(start, end, form) for _, start, end, form in spans]
        else:
            used = bytearray(len(data))
            chosen = []
            pending = list(spans)
            heapq.heapify(pending)
            while pending:
                _, start, end, form = heapq.heappop(pending)
                free = used.find(b"\x01", start, end)
                if free < 0:
                    used[start:end] = b"\x01" * (end - start)
                    chosen.append((start, end, form))
                    continue
                for size in self.lengths:
                    if size <= free - start and (piece := form[:size]) in self.rank:
                        heapq.heappush(pending, (self.rank[piece], start, start + size, piece))
                        break
            chosen.sort()
        out, at = [], 0
        for start, end, form in chosen:
            out += [data[at:start], replace(form)]
            at = end
        out.append(data[at:])
        return b"".join(out)


class Part:
    """Find the earliest ending that may start a form. Only the forms are kept:
    a pattern of all their beginnings grew with the square of a key's length."""

    def __init__(self, found):
        self.forms = sorted(found)
        # Ordinary text is full of first letters. Look closer only where four bytes agree, or all that are left.
        heads = {form[:4] for form in self.forms}
        starts = {re.escape(head) for head in heads}
        starts.update(re.escape(head[:n]) + rb"\Z" for head in heads for n in range(1, len(head)))
        self.starts = re.compile(b"(?=" + (b"|".join(starts) or b"(?!)") + b")").finditer

    def search(self, data, at=0):
        for hit in self.starts(data, at):
            tail = data[hit.start():]
            # A longer form that begins with this ending sorts right after it.
            n = bisect.bisect_right(self.forms, tail)
            if n < len(self.forms) and self.forms[n].startswith(tail):
                return hit
        return None


@functools.lru_cache(maxsize=128)
def passes(entries):
    """The two searches over a chunk, however many forms. A reply used to go over each
    chunk once per form, and compare its ending with the start of every form."""
    whole = Whole(entries)
    part = Part(whole.rank)
    # A form that two keys share keeps the name of the first, as before.
    return whole, part, dict(reversed(entries))


class Scrub:
    """Replace keys in a stream. Only an ending that may start a key waits."""

    def __init__(self, keys, extra=()):
        entries = table(tuple((k["name"], k["secret"]) for k in keys))
        if extra:
            more = table(tuple((k["name"], k["secret"]) for k in extra))
            entries = merged(entries, more)
        self.keys = entries
        self.whole, self.part, self.names = passes(entries)
        # No ending longer than the longest form minus one can start a form.
        self.cut = len(entries[0][0]) - 1 if entries else 0
        self.rest = b""

    def feed(self, data, last=False):
        data = self.rest + data
        self.rest = b""
        if not self.keys or not data:
            return data
        spans = self.whole.spans(data)
        if not last:
            found = self.part.search(data, max(0, len(data) - self.cut))
            if found:
                stop = found.start()
                for _, begin, end, _ in reversed(spans):
                    if begin < stop < end:
                        stop = begin
                self.rest, data = data[stop:], data[:stop]
                spans = [span for span in spans if span[2] <= stop]
        return self.whole.sub(self.names.__getitem__, data, spans)


@functools.lru_cache(maxsize=128)
def tickets(standins):
    """One search for every stand-in, however many keys."""
    unique = tuple(sorted(dict.fromkeys(standin for standin in standins if standin), key=len, reverse=True))
    return re.compile("|".join(re.escape(standin) for standin in unique) or "(?!)").sub


def prepare(keys):
    """The stand-ins for these keys, one search for them all, and the key names for each host."""
    standins, named = {}, {}
    for key in keys:
        if not key["ticket"]:
            raise ValueError(f"{key['name']} needs a nonempty stand-in; assign one and restart the vault")
        if first := standins.get(key["ticket"]):
            raise ValueError(f"{first['name']} and {key['name']} share a stand-in; assign a different stand-in to each key and restart the vault")
        standins[key["ticket"]] = key
        # Git asks without a password first. Each such request used to go over every host of every key.
        for host in key["hosts"]:
            named.setdefault(host.lower(), set()).add(key["name"])
    letters = {letter for standin in standins for letter in standin}
    boundary = next((chr(n) for n in range(sys.maxunicode + 1) if chr(n) not in letters), None)
    return standins, tickets(tuple(standins)), boundary, named


def unlock(keys, host, headers, prepared=None, used_keys=None):
    """The headers with every stand-in replaced, and the pairs that hold a key."""
    used, pairs, out = [], [], []
    standins, scan, boundary, named = prepare(keys) if prepared is None else prepared

    units = []
    decoded = {}
    for name, value in headers:
        scheme, _, rest = value.partition(" ") if name.lower() == "authorization" else ("", "", "")
        basic = scheme.lower() == "basic"
        if basic:
            # Git and Stripe send the key as half of a name and password.
            try:
                encoded = rest.strip()
                if encoded not in decoded:
                    value = base64.b64decode(encoded, validate=True).decode()
                    if (value and ":" not in value) or re.search(r"[\x00-\x1f\x7f]", value):
                        raise ValueError
                    decoded[encoded] = value
                value = decoded[encoded]
            except ValueError:
                raise Refused(400, "the Authorization header is not valid; send Basic followed by base64-encoded UTF-8 username:password with the stand-in where the key belongs") from None
        units.append((name, value, scheme, basic))

    last = [None] * len(units)
    seen = [set() for _ in units]
    checked = set()

    def use(hit, n):
        key = standins[hit[0]]
        if id(key) not in checked:
            if host not in key["hosts"] and host.lower() not in (h.lower() for h in key["hosts"]):
                allowed = ", ".join(sorted(key["hosts"]))
                why = (
                    f"{key['name']} may only go to {allowed}, not {host}, so nothing was sent; send its stand-in only on a path that starts with an allowed host"
                    if allowed
                    else f"{key['name']} has no allowed hosts, so nothing was sent; ask the operator to allow {host} for it and restart the vault"
                )
                raise Refused(403, why)
            if not key["secret"]:
                raise Refused(500, f"the key saved as {key['name']} is empty, so nothing was sent; ask the operator to save it again and restart the vault")
            checked.add(id(key))
            used.append(key)
        if id(key) not in seen[n]:
            seen[n].add(id(key))
            last[n] = key
        return key["secret"]

    texts = [text for _, text, _, _ in units]
    if boundary is None or len(texts) < 2:
        values = [scan(lambda hit, n=n: use(hit, n), text) for n, text in enumerate(texts)]
    else:
        ends, widths, at = [], list(map(len, texts)), 0
        for width in widths:
            ends.append(at + width)
            at += width + 1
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

    reencoded = {}
    for (name, _, scheme, basic), value, key in zip(units, values, last):
        if basic:
            if value not in reencoded:
                reencoded[value] = base64.b64encode(value.encode()).decode()
            value = reencoded[value]
            if key:
                pairs.append({**key, "secret": value})
            value = f"{scheme} {value}"
        out.append((name, value))
    if not used:
        names = ", ".join(sorted(named.get(host.lower(), ())))
        why = (
            f"send the stand-in for {names} from the environment where the key belongs"
            if names
            else "send the stand-in from the environment where the key belongs"
        )
        raise Refused(401, why)
    if used_keys is not None:
        used_keys.extend(used)
    return out, pairs


class Door(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    keys = ()
    hosts = frozenset()

    def log_message(self, *_):
        pass

    def send_error(self, code, message=None, explain=None):
        # The standard page is HTML, and names neither the vault nor what to do next.
        fix = "use GET, HEAD, POST, PUT, PATCH, DELETE or OPTIONS" if code == 501 else "correct or shorten the request line and headers, then try again"
        self.say(code, f"the request was not accepted ({message or 'it could not be read'}), so nothing was sent; {fix}")

    def parse_request(self):
        # Some clients send letters outside ASCII as they are. Read as text, a byte of à or Å is a space.
        self.raw_requestline = re.sub(rb"[^\x00-\x7f]", lambda c: b"%%%02X" % c[0][0], self.raw_requestline)
        return super().parse_request()

    def take(self, size):
        while size:
            data = self.rfile.read(min(size, CHUNK))
            if not data:
                raise Refused(400, "the upload ended before it was complete")
            size -= len(data)
            yield data

    def body(self, chunked, lengths):
        if not chunked:
            yield from self.take(int(lengths[0]) if lengths else 0)
            return
        while True:
            line = self.rfile.readline(100)
            raw = line.split(b";")[0].strip()
            if not line.endswith(b"\r\n") or not re.fullmatch(rb"[0-9a-fA-F]+", raw):
                raise Refused(400, "the chunked body is not valid")
            size = int(raw, 16)
            if not size:
                break
            yield from self.take(size)
            if self.rfile.readline(100) != b"\r\n":
                raise Refused(400, "the chunked body is not valid")
        while (line := self.rfile.readline(CHUNK)) != b"\r\n":
            name, separator, _ = line.partition(b":")
            if not line.endswith(b"\r\n") or not separator or not re.fullmatch(rb"[!#$%&'*+\-.^_`|~0-9A-Za-z]+", name):
                raise Refused(400, "the chunked body is not valid")

    def say(self, status, why):
        data = Scrub(self.keys).feed(json.dumps({"error": f"Spool vault: {why}"}).encode(), True)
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
        self.started = self.sent = False
        try:
            self.through()
        except Refused as error:
            self.say(error.status, str(error))
        except (OSError, ValueError, http.client.HTTPException) as error:
            # The reason could quote a header, so only the host is named.
            self.close_connection = True
            if self.started:
                return
            if self.sent:
                # The request may have arrived, so asking again could repeat work.
                status, what = (504, "took too long") if isinstance(error, socket.timeout) else (502, "gave no answer")
                # A hang-up without a word is both kinds of error. Only the rest had an answer to read.
                if isinstance(error, http.client.HTTPException) and not isinstance(error, ConnectionError):
                    what = "sent an answer that was cut short or not valid HTTP"
                self.say(status, f"the service {what}, and may still have acted on the request; check whether it acted before trying again")
            else:
                self.say(502, "the service could not be reached, so nothing was sent; check the network and try again")

    def through(self):
        # A web page must not reach this by pointing its own name here.
        port = self.server.server_address[1]
        if self.command == "CONNECT" or re.match(r"https?://", self.path, re.I):
            if self.hosts:
                fix = f"remove the proxy setting and call http://127.0.0.1:{port}/{min(self.hosts)}/v1/x with the stand-in instead"
            else:
                fix = "no key has an allowed host; ask the operator to save a key with one and restart the vault"
            raise Refused(501, f"proxy requests such as CONNECT are not supported, so nothing was sent; {fix}")
        hosts = self.headers.get_all("Host", ())
        if len(hosts) != 1 or hosts[0].lower() not in (f"127.0.0.1:{port}", f"localhost:{port}"):
            raise Refused(400, f"send one Host header set to 127.0.0.1:{port} or localhost:{port}")
        if any(isinstance(defect, MissingHeaderBodySeparatorDefect) for defect in self.headers.defects) or not re.fullmatch(NAMES, ":".join(self.headers)):
            raise Refused(400, "header names must only contain valid token characters")
        if re.search(r"[\x00-\x08\x0a-\x1f\x7f]", "".join(self.headers.values())):
            raise Refused(400, "header values must not contain control characters or line breaks")
        if any("websocket" in value.lower() for value in self.headers.get_all("Upgrade", ())):
            raise Refused(501, "WebSockets are not supported; configure the client to use HTTP requests instead")
        # A query may follow the host at once, as in a rewritten Location.
        host, rest = re.match(r"([^/?]*)/?(.*)", self.path[1:]).groups()
        host = host.lower()
        if host not in self.hosts:
            allowed = ", ".join(sorted(self.hosts))
            why = f"start the path with an allowed host: {allowed}" if allowed else "no key has an allowed host, so nothing was sent; ask the operator to save a key with one and restart the vault"
            raise Refused(404, why)
        # In a part of an answer, half a key would pass unseen.
        drop = HOP | {"range"} | {n.strip().lower() for v in self.headers.get_all("Connection", ()) for n in v.split(",")}
        kept = [(n, v) for n, v in self.headers.items() if n.lower() not in drop]
        path = "/" + rest
        if re.search(r"[\x00-\x20\x7f]", path):
            raise Refused(400, "the path must not contain control characters or spaces; percent-encode them")
        transfer_encodings = self.headers.get_all("Transfer-Encoding", ())
        codings = [
            n.strip().lower()
            for v in transfer_encodings
            for n in v.split(",")
            if n.strip()
        ]
        if transfer_encodings and not re.fullmatch(r"(?:identity,)*chunked", ",".join(codings)):
            raise Refused(400, "the Transfer-Encoding header is not valid; use chunked once as the final coding, or omit the header")
        chunked = "chunked" in codings
        lengths = self.headers.get_all("Content-Length", ())
        if len(set(lengths)) > 1 or any(not re.fullmatch(r"[0-9]{1,18}", v) for v in lengths):
            raise Refused(400, "the Content-Length header is not valid, so nothing was sent; send one nonnegative byte count of at most 18 digits")
        if lengths and codings:
            raise Refused(400, "the request cannot have both Content-Length and Transfer-Encoding; send only one of them")
        # The keys are noted only after they are sent.
        used = []
        headers, pairs = unlock(self.keys, host, kept, self.prepared, used)
        def send_head(conn):
            conn.putrequest(self.command, path, skip_host=True)
            conn.putheader("Host", host)
            for name, value in headers:
                try:
                    conn.putheader(name, value)
                except ValueError:
                    why = f"the key for the {name} header holds a line break or a character HTTP cannot send, so nothing was sent"
                    raise Refused(500, f"{why}; save the key again without it and restart the vault") from None
            if chunked:
                conn.putheader("Transfer-Encoding", "chunked")
            elif lengths:
                conn.putheader("Content-Length", str(int(lengths[0])))
            self.sent = self.sent or conn.sock is not None
            conn.endheaders()

        try:
            upstream = self.server.borrow(host)
        except http.client.InvalidURL:
            raise Refused(500, f"the allowed host {host} is not a valid host name with an optional port number, so nothing was sent; ask the operator to correct it and restart the vault") from None
        reused = upstream.sock is not None
        keep = False
        try:
            if not reused:
                upstream.connect()
            try:
                send_head(upstream)
            except (ConnectionError, ssl.SSLEOFError):
                if not reused or self.command not in ("GET", "HEAD", "OPTIONS") or chunked or any(int(length) for length in lengths):
                    raise
                upstream.close()
                upstream = connect(host)
                upstream.connect()
                send_head(upstream)
            for key in {k["mark"]: k for k in used}.values():
                try:
                    mark = Path(key["mark"])
                    try:
                        os.utime(mark, None, follow_symlinks=False)
                    except (FileNotFoundError, NotImplementedError):
                        if not mark.is_symlink():
                            mark.touch()
                except (OSError, ValueError, NotImplementedError):
                    pass
            gone = False

            def send(data):
                # A service may answer and hang up mid-upload, as when a limit is reached.
                nonlocal gone
                if not gone:
                    try:
                        upstream.send(data)
                    except (ConnectionError, ssl.SSLEOFError):
                        gone = True

            # The whole upload is still read, so the program can hear that answer.
            try:
                for data in self.body(chunked, lengths):
                    send(b"%x\r\n%s\r\n" % (len(data), data) if chunked else data)
            except Refused as error:
                why = f"{error}; the service may have received part of the request, so check whether it acted before sending the whole body again with a matching Content-Length or valid chunks"
                raise Refused(error.status, why) from None
            if chunked:
                send(b"0\r\n\r\n")
            answer = upstream.getresponse()
            # A service may quote any key it knows, not only the one it was sent.
            try:
                self.back(answer, host, pairs)
            except Refused as error:
                # The service answered, so asking again could repeat work.
                why = f"{error}; the service may still have acted on the request; check whether it acted before trying again"
                raise Refused(error.status, why) from None
            keep = not gone and not answer.will_close and answer.isclosed()
        except ssl.SSLCertVerificationError as error:
            # Only a new connection is refused here. The one before it may have sent the request.
            if self.sent:
                raise
            why = f"the certificate of {host} was not accepted ({error.verify_message}), so nothing was sent"
            fix = "check this computer's clock, root certificates and any proxy before trying again"
            raise Refused(502, f"{why}; {fix}") from None
        finally:
            if keep:
                self.server.give_back(host, upstream)
            else:
                upstream.close()

    def back(self, answer, host, extra=()):
        if any(ord(c) < 32 and c != "\t" or ord(c) == 127 for c in (answer.reason or "")):
            raise Refused(502, "the service sent a status message with control characters or line breaks")
        if any(isinstance(defect, MissingHeaderBodySeparatorDefect) for defect in answer.headers.defects):
            raise Refused(502, "the service sent an invalid header name")
        empty = self.command == "HEAD" or answer.status in (204, 304)
        lengths = answer.headers.get_all("Content-Length", ())
        codings = answer.headers.get_all("Transfer-Encoding", ())
        if (
            len(set(lengths)) > 1
            or any(not re.fullmatch(r"[0-9]+", v) for v in lengths)
            or len(codings) > 1
            or (lengths and codings)
            or any(v.strip().lower() != "chunked" for v in codings)
        ):
            raise Refused(502, "the service sent an answer whose length was not clear; configure it to send one correct Content-Length or use chunked transfer encoding alone")
        # No upgrade was asked for, so the bytes after this are not HTTP.
        if answer.status == 101:
            raise Refused(502, "the service tried to switch protocols, where a key could not be seen")
        if 100 <= answer.status < 200:
            raise Refused(502, "the service sent an informational response that is not supported")
        # Some services compress without being asked, and a key would pass unseen.
        if not empty and (answer.getheader("Content-Encoding") or "identity").strip().lower() != "identity":
            raise Refused(502, "the service sent a compressed answer, where a key could not be seen; configure the service to send an uncompressed answer")
        # A part of an answer can start in the middle of a key.
        if not empty and (
            answer.status == 206
            or answer.getheader("Content-Range")
            or any(
                value.split(";", 1)[0].strip().lower() == "multipart/byteranges"
                for value in answer.headers.get_all("Content-Type", ())
            )
        ):
            raise Refused(502, "the service sent a part of an answer, where a key could not be seen; configure the service to send the whole answer")
        # http.client misses "chunked " with a space, and a key split by the chunk sizes would pass unseen.
        if codings and not empty and not answer.chunked:
            answer.chunked, answer.chunk_left = True, None
        scrub = Scrub(self.keys, extra) if extra else Scrub(self.keys)
        stream = not empty and self.request_version != "HTTP/1.0"
        # Services share the door's host, so cookies and client hint settings could reach other jobs.
        drop = HOP | {"accept-ch", "alt-svc", "clear-site-data", "critical-ch", "nel", "refresh", "report-to", "reporting-endpoints", "set-cookie", "strict-transport-security"} | {n.strip().lower() for n in answer.getheader("Connection", "").split(",")}
        kept = []
        there = None
        given = answer.getheaders()
        if re.search(r"[\x00-\x08\x0a-\x1f\x7f]", "".join(value for _, value in given)):
            raise Refused(502, "the service sent a header value with control characters or line breaks")
        if given and not re.fullmatch(NAMES, ":".join(name for name, _ in given)):
            raise Refused(502, "the service sent an invalid header name")
        for name, value in given:
            lower = name.lower()
            if lower in drop:
                continue
            if lower in ("link", "location"):
                targets = (value,) if lower == "location" else re.findall(r"<([^>]*)>", value)
                # Clients drop tabs and outer spaces from a URL, so ".\t." is ".." to them.
                if any(PARENT.search(target.replace("\t", "").strip().partition("?")[0].partition("#")[0]) for target in targets):
                    raise Refused(502, "the service sent a link target with .. path segments, which could reach another service behind the door; configure the service to send plain paths")
                # Stay on this path while the service moves or continues a page.
                if there is None:
                    door = self.headers['Host']
                    here = f"http://{door}/{host}"
                    # Clients read 127.1 and other spellings as this computer, so the port alone decides.
                    # Many also read "\" as "/", and "http:" without two slashes as a path on the door.
                    own = re.compile(rf"\\(?![/\\])|http:(?![/\\]{{2}})|(?:http:)?[/\\]{{2,}}[^/\\?#]*:0*{door.rpartition(':')[2]}(?=[/\\?#]|$)", re.I)
                    escaped = re.escape(host)
                    there = re.compile(rf"(^|<)[ \t]*(?:(?:http://{escaped}(?::80)?|https://{escaped}(?::443)?|//{escaped}(?::(?:80|443))?)(?=[/?#>]|$)|(?=/(?!/)))", re.I)
                if any(own.match(target.replace("\t", "").strip()) for target in targets):
                    raise Refused(502, "the service sent a link to the door itself, which could reach another service behind it; configure the service to send plain paths")
                # Only a Link puts its targets in "<>". Inside a Location, "<" is part of the address.
                value = there.sub(lambda hit: hit[0] if lower == "location" and hit.start() else hit[1] + here, value)
            kept.append((name, value))
        raw = [
            (answer.reason or "").encode("latin-1", "replace"),
            *(part.encode("latin-1", "replace") for pair in kept for part in pair),
        ]
        boundary = None
        if len(raw) >= 2:
            joined = b"".join(raw)
            boundary = next(
                (bytes((n,)) for n in range(256)
                 if n not in joined and n not in scrub.whole.taken),
                None,
            )
        if boundary is None:
            cleaned = [scrub.feed(item, True).decode("latin-1") for item in raw]
        else:
            cleaned = [part.decode("latin-1") for part in scrub.feed(boundary.join(raw), True).split(boundary)]
        # HTTP/1.0 hears the end as a close, so a cut answer would look whole. Read it first.
        whole = None
        if not stream and not empty and (answer.chunked or answer.length is not None):
            whole = scrub.feed(answer.read(), True)
        self.started = True
        self.send_response_only(answer.status, cleaned[0])
        for _, name, value in zip(kept, cleaned[1::2], cleaned[2::2]):
            self.send_header(name, value)
        if stream:
            self.send_header("Transfer-Encoding", "chunked")
        elif empty and lengths and answer.status != 204:
            self.send_header("Content-Length", lengths[0])
        elif whole is not None:
            self.send_header("Content-Length", str(len(whole)))
        elif not empty:
            self.close_connection = True
        self.end_headers()
        if empty:
            answer.close()
            return
        if whole is not None:
            self.wfile.write(whole)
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


def quiet(*conns):
    """The idle connections that are still open, with nothing left over to read."""
    if not conns:
        return []
    try:
        ready = set(select.select([conn.sock for conn in conns], [], [], 0)[0])
        return [conn for conn in conns if conn.sock not in ready and not getattr(conn.sock, "pending", lambda: 0)()]
    except (OSError, TypeError, ValueError):
        # One bad connection fails the call for all, so ask about each alone.
        return [conn for conn in conns if len(conns) > 1 and quiet(conn)]


def prune(*idles):
    """Close every connection in these lists that is no longer quiet, with one look at them all."""
    still = set(quiet(*(conn for idle in idles for conn in idle)))
    for idle in idles:
        for conn in idle:
            if conn not in still:
                conn.close()
        idle[:] = [conn for conn in idle if conn in still]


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
        self.pool = {}
        self.pool_lock = threading.Lock()
        super().__init__(*args, **kwargs)

    def borrow(self, host):
        with self.pool_lock:
            idle = self.pool.get(host)
            while idle:
                conn = idle.pop()
                if quiet(conn):
                    return conn
                conn.close()
                # A service often hangs up on many at once. Each used to cost a system call here.
                prune(idle)
        return connect(host)

    def service_actions(self):
        # The server loop calls this, even when no file is left to accept a program with.
        # The longest idle come first, and a service hangs up on those first.
        with self.pool_lock:
            # Look again only where one was closed, and there at all the rest in one call.
            first = {idle[0]: idle for idle in self.pool.values() if idle}
            still = set(quiet(*first))
            idles = [idle for conn, idle in first.items() if conn not in still]
            for idle in idles:
                idle.pop(0).close()
            prune(*idles)

    def give_back(self, host, conn):
        if conn.sock is not None:
            with self.pool_lock:
                idle = self.pool.setdefault(host, [])
                # Agents ask many things at once, and each connection closed here is a new handshake later.
                if len(idle) < 128:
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
    hosts = frozenset(h.lower() for k in keys for h in k["hosts"])
    door = type("Keys", (Door,), {"keys": keys, "hosts": hosts, "prepared": prepare(keys)})
    return Server(("127.0.0.1", 0), door)


def fail(why):
    print(f"Spool vault: {why}", file=sys.stderr)
    raise SystemExit(1) from None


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
        for key in keys:
            key["name"].encode()
            key["secret"].encode()
    except OSError:
        fail("could not read startup input; check the input pipe and try again")
    except (ValueError, KeyError, TypeError):
        fail("expected one line of JSON with a keys list; each key needs name, secret, ticket, hosts and mark")
    try:
        server = serve(keys)
    except ValueError as error:
        fail(error)
    except OSError as error:
        fail(f"could not open a local port ({error}); check that 127.0.0.1 is available and try again")
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        print(server.server_address[1], flush=True)
    except (OSError, ValueError):
        fail("could not report its port; the vault stopped; check the output pipe and restart it")
    try:
        while sys.stdin.read(CHUNK):
            pass
    except (OSError, UnicodeError):
        fail("input pipe failed; the vault stopped; check the pipe and restart it")


if __name__ == "__main__":
    main()
