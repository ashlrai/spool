#!/usr/bin/env python3
"""Read the public changelogs of the tools Spool works with.

  python3 -I -S news.py codex claude-code

Fixed official pages over HTTPS. No redirects, cookies, proxy settings or
accounts. Every title and text returned is data written by somebody else. It
is reduced to plain visible characters and must never be run or obeyed.
"""

from concurrent.futures import Future, wait
from datetime import datetime, timezone
from email.utils import parsedate_to_datetime
import hashlib
import html
import http.client
import json
import re
import ssl
import sys
from threading import Thread
import time
import unicodedata
from urllib.parse import urljoin, urlsplit

LIMIT = 1024 * 1024
TIMEOUT = 25
ENTRIES, TEXT, TITLE = 8, 6000, 160
SOURCES = {
    "claude-code": ("https://raw.githubusercontent.com/anthropics/claude-code/main/CHANGELOG.md", "version"),
    "claude-api": ("https://platform.claude.com/docs/en/release-notes/overview.md", "date"),
    "codex": ("https://learn.chatgpt.com/docs/changelog/rss.xml", "feed"),
    "openai-api": ("https://developers.openai.com/api/docs/changelog.md", "day"),
    "gemini-cli": ("https://github.com/google-gemini/gemini-cli/releases.atom", "feed"),
    "gemini-api": ("https://aistudio.google.com/docs/changelog.md", "date"),
    "grok-build": ("https://docs.grok.com/build/whats-new.md", "heading"),
    "grok-api": ("https://docs.grok.com/developers/release-notes.md", "heading"),
    "devin-cli": ("https://docs.devin.ai/cli/changelog/stable.md", "bold"),
    "glm": ("https://docs.z.ai/release-notes/new-released.md", "bold"),
    "cursor": ("https://cursor.com/changelog/rss.xml", "feed"),
    "ollama": ("https://github.com/ollama/ollama/releases.atom", "feed"),
    "mcp": ("https://github.com/modelcontextprotocol/modelcontextprotocol/releases.atom", "feed"),
    "tailscale": ("https://tailscale.com/changelog/index.xml", "feed"),
    "slack": ("https://docs.slack.dev/changelog/rss.xml", "feed"),
    "discord": ("https://docs.discord.com/developers/change-log.md", "heading"),
    "tauri": ("https://github.com/tauri-apps/tauri/releases.atom", "feed"),
}
# Where each site's own feed may link, besides the site itself.
ALSO = {"codex": "developers.openai.com"}
MONTHS = "January February March April May June July August September October November December".split()
DATE = re.compile(r"\b(" + "|".join(m[:3] for m in MONTHS) + r")[a-z]*\.? (\d{1,2})(?:st|nd|rd|th)?,? (20\d\d)\b")
# A pre-release marker counts only inside a version, such as v1.2.0-rc.1.
EARLY = re.compile(
    r"(?i)(?:^|[^a-z0-9])v?\d+(?:\.\d+){1,3}[-.](?:alpha|beta|nightly|preview|canary|rc)(?:[^a-z0-9]|$)"
)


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


def fetch(url):
    parts = urlsplit(url)
    connection = http.client.HTTPSConnection(parts.hostname, timeout=10, context=trust())
    try:
        # A generic name. Nothing about this computer or its owner is sent.
        connection.request("GET", parts.path, headers={"Accept-Encoding": "identity", "User-Agent": "spool"})
        response = connection.getresponse()
        if response.status != 200 or response.getheader("Content-Encoding", "identity") != "identity":
            raise ValueError()
        # Newest entries come first, so a long history can be cut short.
        return response.read(LIMIT).decode("utf-8", "replace")
    finally:
        connection.close()


def plain(text, limit):
    """Visible text only. Instructions can hide in markup or odd characters."""
    # Decode before stripping, twice, so an encoded tag cannot come back.
    for _ in range(2):
        text = html.unescape(text)
        text = re.sub(r"(?is)<!--.*?(?:-->|\Z)|<(script|style|svg)\b.*?(?:</\1\s*>|\Z)", " ", text)
        text = re.sub(r"(?i)<li\b[^>]*>", "\n* ", text)
        text = re.sub(r"(?i)</?(?:p|div|br|h[1-6]|ul|ol|pre|tr|table)\b[^>]*>", "\n", text)
        text = re.sub(r"</?[A-Za-z!][^<>]{0,2000}>", "", text)
    text = re.sub(r"!\[[^\]]*\]\([^)]*\)", "", text)
    text = re.sub(r"\[([^\[\]]{1,300})\]\([^()\s]*(?:\s+\"[^\"]*\")?\)", r"\1", text)
    text = "".join(c for c in text if c == "\n" or unicodedata.category(c)[0] != "C")
    text = re.sub(r"[^\S\n]+", " ", text)
    text = re.sub(r" ?\n\s*", "\n", text).strip()
    return text if len(text) <= limit else text[: limit - 1].rstrip() + "…"


def when(text):
    text = text.strip()
    found = DATE.search(text)
    try:
        if found:
            month = [m[:3] for m in MONTHS].index(found[1]) + 1
            day = datetime(int(found[3]), month, int(found[2]), tzinfo=timezone.utc)
        elif re.match(r"20\d\d-\d\d-\d\d", text):
            day = datetime.fromisoformat(text.replace("Z", "+00:00"))
        else:
            day = parsedate_to_datetime(text)
        return int((day if day.tzinfo else day.replace(tzinfo=timezone.utc)).timestamp())
    except (ValueError, TypeError, IndexError, OverflowError):
        return None


def on_site(source, home, link):
    """Keep an https link with no login that stays on this publisher's page."""
    parts = urlsplit(link)
    base = urlsplit(home)
    root = base.path.rstrip("/")
    path = parts.path.rstrip("/")
    # A prefix is not enough: releases/../evil leaves the publisher's page.
    under = ".." not in path.split("/") and (path == root or path.startswith(root + "/"))
    same = parts.hostname == base.hostname and under
    extra = parts.hostname is not None and parts.hostname == ALSO.get(source)
    return bool(
        parts.scheme == "https"
        and not parts.username
        and not parts.password
        and (same or extra)
        and re.fullmatch(r"[!-~]{1,400}", link)
    )


def entry(source, url, title, at, body, link=None):
    page = SOURCES[source][0]
    # A page may link anywhere. Only its own site is worth offering to a reader.
    try:
        link = urljoin(page, link) if link else url
        if not on_site(source, url, link):
            link = url
    except ValueError:
        link = url
    title = re.sub(r"\s*\{#[^}]*\}\s*$", "", plain(title, TITLE).replace("\n", " "))
    body = plain(body, TEXT)
    if not title:
        return None
    # A dated page can gain a line later the same day. That is new.
    known = hashlib.sha256(json.dumps([source, title, body]).encode()).hexdigest()[:16]
    return {"id": known, "title": title, "at": at, "url": link, "text": body}


def feed(source, text):
    # No XML parser. Entities in a hostile feed cannot expand, and a feed cut
    # short still yields its complete entries.
    def tag(row, *names):
        for name in names:
            found = re.search(rf"(?is)<{name}\b[^>]*>(.*?)</{name}\s*>", row)
            if found:
                value = found[1].strip()
                quoted = re.fullmatch(r"(?s)<!\[CDATA\[(.*?)\]\]>", value)
                return quoted[1] if quoted else html.unescape(value)
        return ""

    # Stop at the next entry when a close tag is missing, so one gap cannot swallow it.
    for row in re.findall(
        r"(?is)<(?:entry|item)\b[^>]*>.*?(?=</(?:entry|item)\s*>|<(?:entry|item)\b)", text
    ):
        title = tag(row, "title")
        if "/releases.atom" in SOURCES[source][0] and EARLY.search(title + " " + tag(row, "id")):
            continue
        link = re.search(r'(?is)<link\b[^>]*\bhref="([^"]+)"', row)
        yield (title, when(tag(row, "published", "pubDate", "updated")),
               tag(row, "content:encoded", "content", "description", "summary"),
               html.unescape(link[1]) if link else tag(row, "link"))


HEADS = {
    "version": r"^##\s+v?(\d[^\n]*)$",
    "date": rf"^#{{2,3}}\s+({DATE.pattern[2:-2]}[^\n]*)$",
    "heading": r"^#{2,3}\s+([^\n]+)$",
    "day": rf"^#{{3,4}}\s+((?:{DATE.pattern[3:].split(")", 1)[0]})[a-z]*\.? \d{{1,2}}|(?:{"|".join(MONTHS)}),? 20\d\d)\s*$",
    "bold": r"^\*\*([^*\n]{1,120})\*\*\s*$",
}


def sections(kind, text):
    text = re.sub(r"(?s)\A---\n.*?\n---\n", "", text)
    heads = list(re.finditer(HEADS[kind], text, re.M))
    date, month = None, ""
    for n, head in enumerate(heads):
        body = text[head.end() : heads[n + 1].start() if n + 1 < len(heads) else len(text)]
        title = head[1]
        if kind == "day":
            # "December, 2026" opens a month. "Dec 21" is one entry in it.
            if year := re.search(r"20\d\d", title):
                month = year[0]
                continue
            title = f"{title}, {month}"
        start = next((line for line in body.splitlines() if line.strip()), "").strip()
        # Some pages date a group once, others date each entry just below it.
        # The line is a date only when it contains nothing else.
        only = DATE.fullmatch(start) or re.fullmatch(r"20\d\d-\d\d-\d\d(?:[T ].*)?", start)
        dated = when(title) or (when(start) if only else None)
        date = dated or (date if kind == "heading" else None)
        if kind == "bold" and when(title) and start and len(start) < 80:
            title = start
        if body.strip():
            yield title, date, body, None


def read(source):
    url, kind = SOURCES[source]
    text = fetch(url)
    page = url if not re.search(r"\.(?:atom|xml|txt)$|raw\.github", url) else {
        "claude-code": "https://code.claude.com/docs/en/changelog",
    }.get(source, re.sub(r"(?:/index|/rss)?\.(?:atom|xml)$", "", url))
    page = re.sub(r"\.md$", "", page)
    rows, seen, found = [], set(), kind == "feed" and re.search(r"(?i)<(?:entry|item)\b", text)
    for title, at, body, link in (feed(source, text) if kind == "feed" else sections(kind, text)):
        row = entry(source, page, title, at, body, link)
        # Eight is enough once a dated note is older than two weeks. Never keep more than 64.
        if len(rows) >= 64 or (
            len(rows) >= ENTRIES and at is not None and time.time() - at > 14 * 86400
        ):
            break
        if row and row["id"] not in seen:
            seen.add(row["id"])
            rows.append(row)
    # A feed can hold only early versions. A page with no entries has moved.
    if not rows and not found:
        raise ValueError()
    return {"ok": True, "url": page, "entries": rows}


def start(source):
    future = Future()

    def run():
        try:
            future.set_result(read(source))
        except Exception as error:
            future.set_exception(error)

    # A daemon thread bounds DNS and a slow response alike.
    Thread(target=run, daemon=True).start()
    return future


def main(names):
    if not names or len(set(names)) != len(names) or any(n not in SOURCES for n in names):
        print("Choose from: " + ", ".join(SOURCES), file=sys.stderr)
        return 2
    jobs = {name: start(name) for name in names}
    done, _ = wait(jobs.values(), timeout=TIMEOUT)
    found = {name: job.result() if job in done and not job.exception() else {"ok": False, "entries": []}
             for name, job in jobs.items()}
    print(json.dumps({"version": 1, "observed_at": int(time.time()), "sources": found}, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
