"""The website keeps its promises: every link leads somewhere, nothing comes from
another server, and what it shows is what is really in this repository."""
import base64
import gzip
import hashlib
import html
import itertools
import json
import math
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
import zlib
from datetime import datetime, timezone
from decimal import Decimal
from html.parser import HTMLParser
from pathlib import Path
from xml.etree import ElementTree

import logos
import observed_work
import observed_work_svg
import type as letters

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "release"))
import newcomer  # noqa: E402

SITE = ROOT / "site"
OURS = "https://spoolsf.com"
FEED_ID = "https://spool.ashlr.ai/changelog"
HUB = "https://github.com/ashlrai/spool"
CODE = f"{HUB}/blob/main/"
ENV = {k: v for k, v in os.environ.items() if k != "VERCEL"} | {
    "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1", "GIT_AUTHOR_NAME": "Someone",
    "GIT_AUTHOR_EMAIL": "someone@example.com", "GIT_COMMITTER_NAME": "Someone",
    "GIT_COMMITTER_EMAIL": "someone@example.com"}


def build(folder, name="out", **env):
    """Make the website from the files of a folder."""
    subprocess.run(["node", folder / "site/build.mjs", folder.parent / name], env=ENV | env, check=True,
                   stdout=subprocess.DEVNULL)
    return folder.parent / name


def git(folder, day, *words):
    at = f"2026-01-{day:02}T12:00:00Z"
    return subprocess.run(["git", *words], cwd=folder, env=ENV | dict(GIT_AUTHOR_DATE=at, GIT_COMMITTER_DATE=at),
                          check=True, stdout=subprocess.PIPE, text=True).stdout.strip()


# The files of the website in a repository of three changes and a merge. An agent wrote
# the last one. So a test knows what the page has to say about its history.
ROOM = tempfile.TemporaryDirectory()
REPO = Path(ROOM.name).resolve() / "repo"
for part in ("site", "docs", "skills/spool", "desktop/public/brands", "brand/website-marks"):
    shutil.copytree(ROOT / part, REPO / part, ignore=shutil.ignore_patterns("out"))
for part in ("README.md", "desktop/src/markdown.mjs", "desktop/src/brands/catalog.ts", "adapters/agents.json", "adapters/workbenches.json", "adapters/works.json"):
    (REPO / part).parent.mkdir(parents=True, exist_ok=True)
    shutil.copy(ROOT / part, REPO / part)
RELEASE = json.loads((SITE / "release.json").read_text())
# One version is not out yet, and there were many before.
LOG = f"""# Changelog

What is new in each version.

## v99.0.0 (2030-01-01)

Not yet.

## v{RELEASE["version"]} (2026-01-02)

It is better.

### New

- **More.** [How to connect a phone]({CODE.replace("main", "v" + RELEASE["version"])}docs/phone.md)
""" + "".join(f"\n## v0.0.{n} (2025-01-01)\n\n[Gone]({CODE.replace('main', f'v0.0.{n}')}docs/gone.md).\n" for n in range(40, 0, -1))
(REPO / "CHANGELOG.md").write_text(LOG)


def change(day, name, more, title):
    with (REPO / name).open("a") as file:
        file.write(more)
    git(REPO, day, "commit", "--quiet", "--all", f"--message={title}")


git(REPO, 1, "init", "--quiet", "--initial-branch=main")
git(REPO, 1, "add", ".")
change(1, "docs/about.md", "\n", "Start")
git(REPO, 2, "switch", "--quiet", "--create=other")
change(2, "docs/phone.md", "\nOne more line.\n", "Say more")
git(REPO, 3, "switch", "--quiet", "main")
git(REPO, 3, "merge", "--quiet", "--no-ff", "--no-edit", "other")
change(4, "docs/live.md", "\n## Again\n\nFirst.\n\n## Again\n\n[Second](#again-1).\n", "Say it twice\n\nWritten-By: codex")
DAYS = {"/docs/phone": "2026-01-02", "/docs/live": "2026-01-04", "/numbers": "2026-01-03"}
# What GitHub counted stands on a branch of its own.
AGENTS = [{"id": "claude", "name": "Claude Code", "mark": "claude-code", "changes": 1200}, {"id": "own", "name": "<b>own</b>", "mark": None, "changes": 3}]
COUNTED = {
    "version": 1, "repository": "ashlrai/spool", "branch": "main", "commit": "c" * 40, "read_at": "2026-01-03T06:30:00Z", "started_at": "2026-01-01T09:20:00Z",
    "days": 1, "changes": 1500, "verified": 1234, "verified_since": "2026-01-02T01:00:00Z", "written_by_loop": 1000, "last_7_days": {"changes": 1500, "verified": 1234},
    "merges": 9, "verified_merges": 8, "required_checks": ["Verified"], "minutes_to_land": 38, "releases": 5, "stars": 1, "agents": AGENTS,
    "people": ["somebody"], "people_without_account": 0, "lent": [], "topic": "built-with-spool", "projects_with_topic": 0,
    "history": {"step": "hour", "rows": [["2026-01-01T09:00:00Z", 0, 0, 0], ["2026-01-02T00:00:00Z", 40, 0, 0], ["2026-01-02T12:00:00Z", 900, 700, 0],
                                         ["2026-01-03T00:00:00Z", 1100, 900, 1], ["2026-01-03T06:30:00Z", 1500, 1234, 1]]}}


def count(folder, numbers):
    """What the counting on GitHub leaves behind."""
    git(folder, 5, "switch", "--quiet", "--orphan", "numbers")
    (folder / "numbers.json").write_text(json.dumps(numbers))
    git(folder, 5, "add", "numbers.json")
    git(folder, 5, "commit", "--quiet", "--message=Numbers")
    git(folder, 5, "update-ref", "refs/remotes/origin/numbers", "numbers")
    git(folder, 5, "switch", "--quiet", "main")


count(REPO, COUNTED)
OUT = build(REPO)


def setUpModule():
    # Not while this file is read: another file of tests can run before it, and would end it.
    unittest.addModuleCleanup(ROOM.cleanup)


class Page(HTMLParser):
    def __init__(self, path):
        super().__init__()
        self.name, self.tags, self.text, self.times, self.open = path.relative_to(OUT).as_posix(), [], [], [], None
        self.receipt_times, self.star_times = [], []
        self.address = "/" + self.name[:-5].removesuffix("index")
        self.source = path.read_text()
        self.feed(self.source)
        self.ids = [a["id"] for _, a in self.tags if "id" in a]

    def all(self, tag):
        return [attrs for name, attrs in self.tags if name == tag]

    def link(self, rel):
        return next(a["href"] for a in self.all("link") if a["rel"] == rel)

    def handle_starttag(self, tag, attrs):
        self.tags.append((tag, dict(attrs)))
        self.open = tag, dict(attrs)

    def handle_data(self, data):
        self.text.append(data)
        if self.open and self.open[0] == "time":
            times = (self.receipt_times if "data-latest-at" in self.open[1] else
                     self.star_times if "data-latest-star-at" in self.open[1] else self.times)
            times.append((self.open[1]["datetime"], data))
        self.open = None


class WorkRows(HTMLParser):
    """Read the actual links, names, optional status and tooltips in a tool list."""
    def __init__(self, source):
        super().__init__()
        self.rows, self.row, self.field = [], None, None
        self.feed(source)
        assert self.row is None, "unterminated tool link"

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "a":
            assert self.row is None, "nested tool link"
            self.row = {"href": attrs["href"], "name": "", "status": "", "how": attrs.get("aria-description", ""), "src": None,
                        "persistent": attrs.get("class") == "persistent-agent"}
            self.field = "name"
        elif self.row is not None:
            if tag == "img":
                assert self.row["src"] is None and attrs.get("alt") == "", "unexpected tool mark"
                self.row["src"] = attrs["src"]
            elif tag == "i" and attrs.get("aria-hidden") == "true":
                self.field = None
            elif tag == "span" and attrs.get("class") == "work-tip":
                self.row["how"] = ""
                self.field = "how"
            elif tag == "small":
                self.field = "status"
            elif tag == "code" and self.field == "how":
                self.row["how"] += "`"

    def handle_data(self, data):
        if self.row is not None and self.field:
            self.row[self.field] += data

    def handle_endtag(self, tag):
        if self.row is None:
            return
        if tag == "code" and self.field == "how":
            self.row["how"] += "`"
        elif tag in ("small", "i"):
            self.field = "name"
        elif tag == "span":
            self.field = None
        elif tag == "a":
            for field in ("name", "status", "how"):
                self.row[field] = self.row[field].strip()
            self.rows.append(self.row)
            self.row, self.field = None, None


PAGES = {page.address: page for page in map(Page, sorted(OUT.rglob("*.html")))}
HOME = PAGES["/"]
LISTED = {address: page for address, page in PAGES.items() if address not in ("/404", "/look")}


class Site(unittest.TestCase):
    def leads_somewhere(self, link, page):
        if link == "mailto:support@ashlr.ai":
            return  # The only direct email link; it opens a visitor-reviewed draft.
        path, _, part = link.replace(OURS, "", 1).partition("#")
        if path == "/contact?topic=spool-cloud":
            path = "/contact"  # Fixed frontend intent; verify the same generated contact page.
        if path.split("?", 1)[0] in ("/api/auth/github", "/api/account"):
            return  # Session endpoints are functions, not files in the static build.
        if not path and link.startswith(OURS):
            path = "/"
        if path.startswith("https://"):
            self.assertRegex(path, r"^https://[a-z0-9.-]+(/|$)")
            # tests/docs.py knows whether a file on GitHub is there. What we have is read here.
            if path.startswith(CODE):
                file = path[len(CODE):]
                self.assertNotIn("/" + file.removesuffix(".md"), PAGES, page.name)
                self.assertFalse(file.startswith("site/") and (OUT / file[5:]).exists(), f"{page.name}: {link}")
        elif not path or path in PAGES:
            self.assertTrue(not part or part in PAGES.get(path, page).ids, f"{page.name}: {link}")
        else:
            self.assertTrue(path.startswith("/") and (OUT / path[1:]).is_file(), f"{page.name}: {link}")
            if path == "/logos.svg":
                self.assertIn(f'<view id="{part}"', (OUT / "logos.svg").read_text())

    def test_every_link_leads_somewhere(self):
        for page in PAGES.values():
            for tag, attrs in page.tags:
                for name in ("href", "src", "srcset"):
                    if name in attrs:
                        self.leads_somewhere(attrs[name], page)
                if attrs.get("property") == "og:image":
                    self.leads_somewhere(attrs["content"], page)

    def test_enterprise_contact_keeps_explicit_submission_and_direct_email(self):
        self.assertIn("contact", HOME.ids)
        self.assertFalse(HOME.all("form"))
        self.assertIn('<a class="button" href="/contact">Send an inquiry</a>', HOME.source)
        page = PAGES["/contact"]
        form = next(a for a in page.all("form") if a.get("id") == "enterprise-form")
        self.assertIn("hidden", form)
        self.assertNotIn("action", form)
        fields = [a for a in page.all("input") + page.all("textarea") if a.get("id", "").startswith("enterprise-")]
        self.assertEqual({a["id"] for a in fields}, {"enterprise-email", "enterprise-name", "enterprise-team", "enterprise-message", "enterprise-website"})
        self.assertTrue(all("name" not in a for a in fields))
        self.assertIn("required", next(a for a in fields if a["id"] == "enterprise-message"))
        email = next(a for a in fields if a["id"] == "enterprise-email")
        self.assertEqual(email["type"], "email")
        self.assertIn("required", email)
        self.assertEqual(email["maxlength"], "254")
        self.assertIn('<a href="mailto:support@ashlr.ai">support@ashlr.ai</a>', HOME.source)
        self.assertIn('<a href="/contact">Enterprise contact</a>', HOME.source)
        self.assertIn('<a href="mailto:support@ashlr.ai">support@ashlr.ai</a>', page.source)
        self.assertNotRegex(HOME.source, r'/contact\.\w+\.(js|css)')
        self.assertRegex(page.source, r'/contact\.\w+\.js')
        policies = [h["value"] for r in json.loads((SITE / "vercel.json").read_text())["headers"] for h in r["headers"] if h["key"] == "Content-Security-Policy"]
        self.assertTrue(all("form-action 'none'" in value or "form-action 'self'" in value for value in policies))
        self.assertTrue(all("form-action 'none'" in value for r in json.loads((SITE / "vercel.json").read_text())["headers"] if r.get("source") not in ("/account", "/account/device", "/cloud/device") for h in r["headers"] if h["key"] == "Content-Security-Policy" for value in [h["value"]]))

    def test_cloud_account_guest_explains_the_private_beta(self):
        page = PAGES["/account"]
        guest = page.source.split('<div id="account-guest">', 1)[1].split('<div id="account-user"', 1)[0]
        self.assertIn("Spool Cloud is a paid private beta. Public signup is closed.", guest)
        self.assertIn('<a href="/contact?topic=spool-cloud">Request beta access</a>', guest)
        self.assertIn('<a class="button" href="/api/auth/github">Sign in with GitHub</a>', guest)
        self.assertEqual(page.source.count('href="/api/auth/github"'), 1)
        self.assertNotIn("Request beta access", page.source.split('<div id="account-user"', 1)[1])
        markdown = (OUT / "account.md").read_text()
        self.assertIn("Spool Cloud is a paid private beta. Public signup is closed.", markdown)
        self.assertIn("[Request beta access](https://spoolsf.com/contact?topic=spool-cloud)", markdown)

    def test_pages_that_need_a_script_say_so_without_one(self):
        for address in ("/account", "/account/device", "/cloud/device"):
            said = re.findall("<noscript>(.*?)</noscript>", PAGES[address].source)
            self.assertEqual(said, ["<p>This page needs JavaScript. Turn it on, then load this page again.</p>"], address)

    def test_connect_says_that_it_is_not_open_yet(self):
        page = PAGES["/connect"]
        text = page.source.split("<article>", 1)[1].split("</article>", 1)[0]
        self.assertIn("You cannot connect anything here yet.", text)
        self.assertIn('<a href="/account">', text)
        self.assertIn("/connect.md): not open yet", (OUT / "llms.txt").read_text())

    def test_home_links_to_pairing_for_a_running_factory(self):
        self.assertIn('<a href="/docs/phone">Pair your phone</a>', HOME.source)
        self.assertIn("Its host must stay online and reachable.", HOME.source)
        guide = " ".join("".join(PAGES["/docs/phone"].text).split())
        self.assertIn("not a hosted factory", guide)
        self.assertIn("remote server running and reachable", guide)
        # The Home Screen web app can keep its pairing separately from Safari.
        browser, _, app = guide.partition("Add to Home Screen")
        self.assertRegex(browser, r"Safari.*Pair this phone")
        self.assertRegex(app, r"Open as Web App.*icon.*code.*Pair this phone")
        # On first use, pair registers the address before the server can show the page.
        self.assertIn("spool remote connect\nspool remote pair", PAGES["/docs/phone"].source)

    def test_desktop_preview_controls_name_the_group_and_figures(self):
        preview, = [attrs for attrs in HOME.all("div") if attrs.get("class") == "views"]
        self.assertEqual((preview.get("role"), preview.get("aria-label")), ("group", "Desktop app previews"))
        choices = [attrs for attrs in HOME.all("input") if attrs.get("name") == "view"]
        self.assertEqual([(a.get("type"), a.get("id"), a.get("aria-controls"), "checked" in a) for a in choices],
                         [("radio", "live", "live-preview", True), ("radio", "changes", "changes-preview", False)])
        self.assertEqual({a.get("for") for a in HOME.all("label")} & {"live", "changes"}, {"live", "changes"})
        figures = {a.get("id"): a.get("class") for a in HOME.all("figure")}
        self.assertEqual([figures.get(a["aria-controls"]) for a in choices], ["live", "changes"])

    def test_game_development_is_a_guide_not_an_engine_integration(self):
        address = "/docs/game-development"
        guide = LISTED[address]
        self.assertIn("game-development", HOME.ids)
        self.assertIn('<a href="/docs/game-development">game development</a>', HOME.source)
        self.assertLess(HOME.source.index('id="get"'), HOME.source.index('id="audiences"'))
        self.assertLess(HOME.source.index('id="audiences"'), HOME.source.index('id="game-development"'))
        self.assertLess(HOME.source.index('id="game-development"'), HOME.source.index('id="contact"'))
        self.assertEqual(HOME.source.count('id="game-development"'), 1)
        self.assertIn("Spool’s core is MIT-licensed.", HOME.source)
        self.assertIn("commercial licensing and enterprise support", HOME.source)
        self.assertTrue(any(a.get("href") == address for a in PAGES["/docs"].all("a")))
        self.assertTrue(any(a.get("href") == address for a in PAGES["/agents"].all("a")))
        self.assertIn("does not include a game engine or an engine-specific adapter", "".join(guide.text))
        for engine in ("Godot", "Unity", "Unreal Engine", "LÖVE"):
            self.assertIn(engine, "".join(guide.text))
        self.assertIn(f"]({OURS}{address}.md)", (OUT / "llms.txt").read_text())
        self.assertIn(f"]({OURS}{address}.md)", (OUT / "index.md").read_text())
        self.assertIn(f"<!-- {OURS}{address} -->", (OUT / "llms-full.txt").read_text())
        rows = ElementTree.parse(OUT / "sitemap.xml").getroot()
        self.assertEqual(sum(row[0].text == OURS + address for row in rows), 1)

    def test_the_scripts_table_previews_the_working_copy(self):
        guide = PAGES["/docs/scripts"].source.replace("<wbr>", "")
        table, text = guide.split('id="projects-and-computers"')[1].split("</table>", 1)
        (workspace,) = re.findall(r"<code>(spool queue add [^<]+ --workspace [^<]+)</code>", table)
        examples = re.sub(r"</?span>", "", text)
        self.assertIn(f"<pre><code>{workspace}\n", examples)

    def test_every_page_says_what_it_is(self):
        # A page of `docs` is here as soon as the index lists it, and `tests/docs.py` asks for that.
        listed = set(re.findall(r"\]\(([\w-]+)\.md", (ROOT / "docs/README.md").read_text()))
        self.assertEqual(LISTED.keys(), {"/", "/agents", "/changelog", "/docs", "/numbers", "/contact", "/pricing", "/account", "/account/device", "/cloud/device", "/connect", *(f"/docs/{name}" for name in listed)})
        for words in ("title", "about"):
            found = {}
            for address, page in LISTED.items():
                about = next(a["content"] for a in page.all("meta") if a.get("name") == "description")
                text = re.search("<title>(.*?)</title>", page.source)[1] if words == "title" else about
                self.assertTrue(15 < len(text) < (80 if words == "title" else 230), (address, text))
                if words == "title":
                    self.assertEqual(text.count("Spool"), 1, (address, text))
                self.assertNotIn(text, found, address)
                found[text] = address
        for address, page in PAGES.items():
            self.assertEqual(len(page.all("h1")), 1, address)
            self.assertEqual(len(page.ids), len(set(page.ids)), address)
            self.assertTrue(all("alt" in image for image in page.all("img")), address)
            self.assertNotRegex(page.source, r"(?<!\$)\{\{")  # GitHub's own begin with $.
        for address, page in LISTED.items():
            self.assertEqual(page.link("canonical"), OURS + address)

    def test_a_link_to_a_page_has_a_picture_with_its_title(self):
        seen = {}
        for address, page in LISTED.items():
            told = {a["property"]: a["content"] for a in page.all("meta") if "property" in a}
            data = (OUT / told["og:image"].removeprefix(OURS + "/")).read_bytes()
            self.assertNotIn(data, seen, f"{address} has the picture of {seen.get(data)}")
            seen[data] = address
            size = tuple(int.from_bytes(data[at:at + 4], "big") for at in (16, 20))
            self.assertEqual(size, (int(told["og:image:width"]), int(told["og:image:height"])), address)
            if address == "/":
                continue
            self.assertIn(told["og:image:alt"].partition(", in Spool’s letters")[0].split(" 0.")[0], [
                *("".join(page.text).split("\n")), "New in Spool"])
            rest, packed = data[8:], b""
            while rest:
                end = 12 + int.from_bytes(rest[:4], "big")
                packed += rest[8:end - 4] if rest[4:8] == b"IDAT" else b""
                rest = rest[end:]
            # One byte for each point: paper, then 85 steps to ink. The title keeps clear of the edges.
            rows = zlib.decompress(packed)
            rows = [rows[at + 1:at + 1281] for at in range(0, len(rows), 1281)]
            inked = [[0 < point <= 85 for point in row] for row in rows]
            self.assertGreater(sum(map(sum, inked[:430])), 15_000, address)
            self.assertFalse(any(any(row[:60]) or any(row[1220:]) for row in inked), address)
            self.assertFalse(any(map(any, [*inked[:50], *inked[430:510]])), address)

    def test_the_pictures_have_the_letters_of_the_font(self):
        self.assertEqual((SITE / "letters.json").read_text(), letters.sheet())

    def test_agents_get_every_page_as_markdown(self):
        lists = (OUT / "llms.txt").read_text()
        full = (OUT / "llms-full.txt").read_text()
        for address, page in LISTED.items():
            twin = page.link("alternate")
            self.assertEqual(twin, "/index.md" if address == "/" else f"{address}.md")
            text = (OUT / twin[1:]).read_text()
            self.assertTrue(text.startswith(f"> Every page of Spool: {OURS}/llms.txt\n\n"), twin)
            # What was new once is no help with what is there now.
            self.assertEqual(text.split("\n\n", 1)[1] in full, address != "/changelog", twin)
            if address not in ("/", "/docs"):
                self.assertIn(f"]({OURS}{twin})", lists)
            words = re.sub(r"(?s)```.*?```|`[^`]*`", "", text)
            self.assertNotIn("<picture>", words)
            # Nobody can follow a short link in a text that is read somewhere else.
            for link in re.findall(r"\]\(([^)\s]+)\)", words):
                self.assertRegex(link, "^https://", twin)
                if link.startswith(OURS):
                    path, _, part = link[len(OURS):].partition("#")
                    if path == "/contact?topic=spool-cloud":
                        path = "/contact"
                    if path.split("?", 1)[0].startswith("/api/"):
                        continue
                    self.assertTrue((OUT / path[1:]).is_file() or path in PAGES, f"{twin}: {link}")
                    if not part:
                        continue
                    # The first page has a face of its own. As Markdown it is the README.
                    ids = {re.sub(r"[^\w -]", "", line).strip().lower().replace(" ", "-") for line in
                           re.findall("^#+(.*)", (ROOT / "README.md").read_text(), re.M)} if path == "/index.md" else (
                        PAGES[path.removesuffix(".md")].ids if path.endswith(".md") else HOME.ids)
                    self.assertIn(part, ids, f"{twin}: {link}")
        self.assertLess(len(lists), 50_000)
        self.assertRegex(lists, r"^# Spool\n\n> ")
        self.assertIn(f"{round(len(full.encode()) / 1000)} KB", lists)
        for link in re.findall(r"https://[^\s)>\"'`]+", lists):
            self.leads_somewhere(link.rstrip(".,"), HOME)

    def test_the_changelog_has_the_versions_that_are_out(self):
        page, feed = PAGES["/changelog"], ElementTree.parse(OUT / "changelog.atom").getroot()
        out = re.findall(r"^## (v[\d.]+) \((.*)\)$", LOG, re.M)
        while out[0][0] != f"v{RELEASE['version']}":
            out.pop(0)
        out = out[:30]
        self.assertEqual([name for name in page.ids if name[0] == "v"], [version for version, _ in out])
        self.assertEqual(page.times, [(day, f"{datetime.fromisoformat(day):%B %-d, %Y}") for _, day in out])
        self.assertIn('<h3>New</h3>', page.source)
        # A link leads to the page as it is today, or to where it was.
        self.assertIn('<a href="/docs/phone">How to connect a phone</a>', page.source)
        self.assertIn(f'<a href="{HUB}/blob/v0.0.40/docs/gone.md">Gone</a>', page.source)
        name = "{http://www.w3.org/2005/Atom}"
        rows = [[row.find(name + part) for part in ("id", "title", "updated", "link", "content")] for row in feed.iter(f"{name}entry")]
        self.assertEqual([(at.text, title.text, updated.text) for at, title, updated, _, _ in rows],
                         [(f"{FEED_ID}#{version}", f"Spool {version}", f"{day}T00:00:00Z") for version, day in out])
        for at, _, _, link, text in rows:
            self.assertEqual((link.get("href"), text.get("type")), (OURS + "/changelog#" + at.text.split("#", 1)[1], "html"))
            self.assertRegex(text.text, "^\\s*<p>")
            self.assertNotIn('href="/', text.text)
        self.assertEqual(feed.find(name + "id").text, FEED_ID)
        self.assertEqual({link.get("rel", "alternate"): link.get("href") for link in feed.findall(name + "link")},
                         {"alternate": OURS + "/changelog", "self": OURS + "/changelog.atom"})
        self.assertEqual(feed.find(name + "updated").text, rows[0][2].text)
        self.assertEqual([a["href"] for a in page.all("link") if a.get("type") == "application/atom+xml"], ["/changelog.atom"])

    def test_agents_find_the_skill(self):
        folder = OUT / ".well-known/agent-skills"
        (skill,) = json.loads((folder / "index.json").read_text())["skills"]
        text = (OUT / skill["url"][1:]).read_bytes()
        self.assertEqual(text, (ROOT / "skills/spool/SKILL.md").read_bytes())
        self.assertEqual(skill["digest"], "sha256:" + hashlib.sha256(text).hexdigest())
        self.assertIn(f"\nname: {skill['name']}\ndescription: {skill['description']}\n", text.decode())
        for name in ("index.md", "agents.md", "docs/assistants.md", "llms-full.txt"):
            links = re.findall(r"\]\(([^)\s]+/spool/SKILL\.md)\)", (OUT / name).read_text())
            self.assertEqual(set(links), {OURS + skill["url"]}, name)

    def test_search_engines_find_every_page(self):
        self.assertIn(f"\nSitemap: {OURS}/sitemap.xml\n", (OUT / "robots.txt").read_text())
        rows = ElementTree.parse(OUT / "sitemap.xml").getroot()
        days = {row[0].text.replace(OURS, ""): row[1].text for row in rows}
        self.assertEqual(days.keys(), LISTED.keys())
        self.assertEqual({at: day for at, day in days.items() if day != "2026-01-01"}, DAYS)

    def test_what_search_engines_read_is_true(self):
        for address, page in LISTED.items():
            (text,) = re.findall(r'<script type="application/ld\+json">(.*?)</script>', page.source)
            graph = {node["@type"]: node for node in json.loads(text)["@graph"]}
            if address != "/":
                steps = graph["BreadcrumbList"]["itemListElement"]
                self.assertEqual([step["position"] for step in steps], list(range(1, len(steps) + 1)))
                self.assertEqual(steps[-1]["item"], OURS + address)
                article = graph.get("TechArticle")
                self.assertEqual(article is None, address in ("/docs", "/changelog", "/contact", "/account", "/account/device", "/cloud/device"), address)
                if article:
                    self.assertEqual((article["url"], article["headline"]), (OURS + address, steps[-1]["name"]))
                    self.assertEqual(article["dateModified"], DAYS.get(address, "2026-01-01"))
                continue
            app = graph["SoftwareApplication"]
            self.assertEqual((app["softwareVersion"], app["dateModified"]), (RELEASE["version"], RELEASE["date"]))
            self.assertEqual(app["downloadUrl"], [file["url"] for file in RELEASE["apps"].values()])
            self.assertEqual(app["offers"]["price"], 0)
            self.assertEqual(graph["SoftwareSourceCode"]["codeRepository"], HUB)
            for made_up in ("aggregateRating", "review", "FAQPage"):
                self.assertNotIn(made_up, text)

    def test_each_system_has_its_logo_and_the_files_of_the_last_release(self):
        text = " ".join(HOME.source.split())
        for system, name, logo, target in (("Mac", "macOS", "macos", "apple-darwin"),
                                           ("Windows", "Windows", "windows", "pc-windows-msvc"),
                                           ("Linux", "Linux", "linux", "unknown-linux-gnu")):
            part = re.search(f'<div data-system="{system}">(.*?)</div>', text)[1]
            self.assertEqual(dict(re.findall(r'href="([^"]+)" data-chip="(\w+)"', part)),
                             {RELEASE["apps"][f"{cpu}-{target}"]["url"]: chip
                              for cpu, chip in (("aarch64", "arm"), ("x86_64", "x86"))})
            self.assertEqual(part.count(f"<b>Download for {name}</b>"), 2)
            self.assertIn(f'value="{system}"', re.search(f'<label>(?:(?!</label>).)*class="mark {logo}"></i></span>{name}</label>', text)[0])
            # Its mark has the color of the words beside it, so it has none of its own.
            self.assertEqual(set(re.findall("#[0-9a-f]{3,6}\\b", (SITE / f"systems/{logo}.svg").read_text())) - {"#fff", "#000"}, set())
            self.assertIn(f".{logo} {{--mark: url(/systems/{logo}.svg)}}", (SITE / "site.css").read_text())
            self.assertIn(f"  {logo}.svg ", (SITE / "systems/NOTICE.txt").read_text())
        sizes = [round(file["size"] / 1e6) for file in RELEASE["apps"].values()]
        day = datetime.fromisoformat(RELEASE["date"])
        self.assertIn(f">Version {RELEASE['version']}</a>, {day:%B} {day.day}, {day.year}, {min(sizes)} to {max(sizes)} MB.", text)

    def test_the_first_start_is_told_as_it_is(self):
        self.assertIn("then <a href=\"https://support.apple.com/en-us/102445\">Open Anyway</a>", HOME.source)
        file = REPO / "site/release.json"
        try:
            file.write_text(json.dumps(RELEASE | {"notarized": True}))
            text = (build(REPO, "notarized") / "index.html").read_text()
        finally:
            file.write_text(json.dumps(RELEASE))
        self.assertNotIn("Open Anyway", text)
        self.assertIn("macOS asks once", text)

    def test_manual_linux_archive_selects_the_unpacked_cli_for_a_second_check(self):
        page = PAGES["/docs/releases"]
        unpack = 'gzip -dk -- "$file" && file=${file%.gz}'
        blocks = re.findall(r'<div class="copy"><pre><code>(.*?)</code>', page.source, re.S)
        self.assertIn(unpack, [html.unescape(re.sub(r"</?span>", "", block)) for block in blocks])
        before, _, after = "".join(page.text).partition(unpack)
        self.assertIn('gh attestation verify "$file"', before)
        self.assertIn("gh attestation verify", after.partition("chmod +x")[0])

        with tempfile.TemporaryDirectory(prefix="manual download ") as room:
            archive = Path(room) / "spool-v1.2.3-x86_64-unknown-linux-gnu.gz"
            archive.write_bytes(gzip.compress(b"standalone command line"))
            result = subprocess.run(["sh", "-c", unpack + ' && printf "%s" "$file"'], cwd=room,
                                    env=ENV | {"file": str(archive)}, capture_output=True, text=True, check=True)
            self.assertEqual(Path(result.stdout), archive.with_suffix(""))
            self.assertEqual(Path(result.stdout).read_bytes(), b"standalone command line")
            self.assertTrue(archive.exists())

    def test_windows_downloads_lead_to_the_release_and_its_checks(self):
        panel = HOME.source.split('<div data-system="Windows">')[1].split("</div>")[0]
        guide = "".join(PAGES["/docs/releases"].text)
        for text in (panel, guide):
            self.assertNotIn("Run anyway", text)
            self.assertIn("Stop if", text)
        self.assertIn(f'href="{HUB}/releases/tag/v{RELEASE["version"]}"', panel)
        self.assertIn("unsigned", panel)
        for source in (panel, PAGES["/docs/start"].source):
            self.assertIn('href="/docs/releases#check-a-download-before-you-run-it"', source)
        for words in ("Authenticode", "Smart App Control", "Get-FileHash", "SHA256SUMS", "gh attestation verify"):
            self.assertIn(words, guide)
        # A lightweight tag has no ^{} line. An annotated tag has both lines.
        self.assertIn('"refs/tags/$tag" "refs/tags/$tag^{}" | tail -n 1 | cut -f1', guide)

    def test_a_mac_is_told_what_to_do_with_the_file_it_gets(self):
        file = REPO / "site/release.json"
        for ending, first in ((".app.zip", "Unzip it and move Spool to Applications."),
                              (".dmg", "Open it and drag Spool into Applications.")):
            apps = {target: app | {"url": app["url"].replace(".app.zip", ending).replace(".dmg", ending)}
                    for target, app in RELEASE["apps"].items()}
            try:
                file.write_text(json.dumps(RELEASE | {"apps": apps}))
                text = (build(REPO, "mac") / "index.html").read_text()
            finally:
                file.write_text(json.dumps(RELEASE))
            self.assertIn(apps["aarch64-apple-darwin"]["url"], text)
            self.assertEqual([words in text for words in ("Unzip it", "drag Spool")], [ending == ".app.zip", ending == ".dmg"])
            self.assertIn(f'<p class="small">{first}', text)

    def test_the_app_says_what_it_needs_where_it_is_offered(self):
        mac = json.loads((ROOT / "desktop/src-tauri/tauri.conf.json").read_text())["bundle"]["macOS"]["minimumSystemVersion"]
        # The oldest of each Linux that gets the app in the run of the install line.
        oldest = {}
        for system, (_, image, app) in newcomer.SYSTEMS.items():
            if image and app:
                name, version = system.split(" on ")[0].split()
                oldest[name] = min(int(version.split(".")[0]), oldest.get(name, (99,))[0]), version
        ubuntu, debian = oldest["Ubuntu"][1], oldest["Debian"][1]
        linux = f"Ubuntu {ubuntu}, Debian {debian} or newer"
        text = " ".join(HOME.source.split())
        # The page is short on room, so it says "or newer" with a plus.
        for system, words in (("Mac", f"Needs macOS {mac}+."), ("Linux", f"Ubuntu {ubuntu}+, Debian {debian}+.")):
            self.assertIn(words, re.search(f'<div data-system="{system}">(.*?)</div>', text)[1])
        readme = " ".join((ROOT / "README.md").read_text().split()).partition("## Install")[2]
        self.assertIn(f"needs macOS {mac} or newer on a Mac, and {linux} on Linux.", readme)
        guide = " ".join("".join(PAGES["/docs/releases"].text).split())
        self.assertIn(f"needs macOS {mac}.", guide)
        self.assertIn(linux.replace(" or newer", " and newer"), guide)

    def test_only_a_computer_that_runs_the_app_is_offered_it(self):
        code = re.search(r"^function system.*?^}$", (SITE / "site.js").read_text(), re.S | re.M)[0]
        apple, touch = "AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0", {"maxTouchPoints": 5}
        said = [({"userAgent": f"Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) {apple} Safari/605.1.15"}, "Mac"),
                ({"userAgent": f"Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) {apple} Safari/605.1.15"} | touch, None),
                ({"userAgent": f"Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) {apple} Mobile"} | touch, None),
                ({"userAgent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Firefox/140.0"} | touch, "Windows"),
                ({"userAgent": "Mozilla/5.0 (X11; Ubuntu; Linux x86_64; rv:140.0) Firefox/140.0"}, "Linux"),
                ({"userAgent": "Mozilla/5.0 (Linux; Android 10; K) Chrome/140.0.0.0 Mobile"} | touch, None),
                ({"userAgent": "Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) Chrome/140.0.0.0"}, None)]
        ask = f"{code}; console.log(JSON.stringify(JSON.parse(process.argv[1]).map(system)))"
        told = subprocess.check_output(["node", "-e", ask, json.dumps([who for who, _ in said])], text=True)
        self.assertEqual(json.loads(told), [name for _, name in said])

    def test_a_page_says_when_it_changed(self):
        dated = (OUT / "sitemap.xml").read_text()
        # Vercel has only the newest commits, and gets the others.
        short = REPO.with_name("short")
        git(REPO, 3, "clone", "--quiet", "--depth=1", REPO.as_uri(), str(short))
        there = {"GIT_CONFIG_COUNT": "1", "GIT_CONFIG_VALUE_0": HUB}
        for name, env, same in (("nowhere", {"VERCEL": "1"} | there | {
                                    "GIT_CONFIG_KEY_0": f"url.{REPO.with_name('none').as_uri()}.insteadOf"}, False),
                                ("alone", {}, False),
                                ("whole", {"VERCEL": "1"} | there | {
                                    "GIT_CONFIG_KEY_0": f"url.{REPO.as_uri()}.insteadOf"}, True)):
            made = build(short, name, **env)
            self.assertEqual((made / "sitemap.xml").read_text(),
                             dated if same else re.sub("<lastmod>.*?</lastmod>", "", dated), name)
            first, told = (made / "index.html").read_text(), (made / "numbers.md").read_text()
            self.assertIn("Spool builds itself, with people steering.", first)
            self.assertIn("1,234 of 1,500 changes passed their checks before landing" if same else "This build has no count.", first)
            self.assertIn('href="https://github.com/ashlrai/spool/blob/numbers/numbers.json">Latest public count</a>', first)
            self.assertNotIn("1,000 of its 1,500 changes", first)
            self.assertIn(">1,234 verified changes</span></a>" if same else ">What a check has proven</a>", first)
            if same:
                self.assertIn('in the count of <time data-latest-at datetime="2026-01-03T06:30:00Z">January 3, 2026 at 06:30 UTC</time>', first)
                self.assertIn('aria-label="1,234 verified changes, count of January 3, 2026 at 06:30 UTC"', first)
            else:
                self.assertNotIn("changes passed their checks before landing", first)
            self.assertIn("# 1,234 verified changes\n" if same else "made without the numbers of Spool", told)
            self.assertEqual((made / "numbers.json").exists(), same)
            self.assertEqual("data-latest-receipt" in first, same)
            self.assertEqual("data-latest-receipt" in (made / "numbers.html").read_text(), same)
            self.assertNotIn("data-latest-receipt", (made / "docs.html").read_text())
            diagnostic = (made / "look.html").read_text()
            self.assertNotIn("data-latest-receipt", diagnostic)
            self.assertNotRegex(diagnostic, r'<script[^>]+src="/latest-numbers\.\w+\.mjs"')

    def test_public_run_count_requires_qualified_producer(self):
        subprocess.run(["node", "--test", SITE / "test-public-runs.mjs"], check=True,
                       stdout=subprocess.DEVNULL, env=ENV)
        text = (OUT / "numbers.md").read_text()
        page = (OUT / "numbers.html").read_text()
        self.assertIn("A qualified public total of distinct agent runs is not available yet.", text)
        self.assertIn("Historical runs are unknown, not zero", page)
        self.assertNotIn('class="run-curve"', page)
        self.assertNotIn('id="observed-agent-runs"', page)

    def test_the_page_of_the_numbers_says_what_was_counted(self):
        page, text = PAGES["/numbers"], (OUT / "numbers.md").read_text()
        self.assertEqual(json.loads((OUT / "numbers.json").read_text()), COUNTED)
        self.assertIn("1,234 verified changes", "".join(page.text))
        self.assertIn("This is the dated build snapshot.", "".join(page.text))
        self.assertIn("headline, cumulative history, and reproducible commands describe that dated build snapshot", "".join(page.text))
        self.assertIn("This snapshot has no quarter-hour history.", "".join(page.text))
        # The same words for people and for agents, and when somebody looked.
        for words in ("Of 1,500 changes since then, 1,234 can show that.", "made from the count of January 3, 2026 at 06:30 UTC", "1 GitHub star in the dated count.",
                      "38 minutes or less for half of them", "No project has said yet"):
            self.assertIn(words, "".join(page.text))
            self.assertIn(words, text)
        self.assertIn("The marker is not a count of all agent-written changes.", "".join(page.text))
        self.assertIn("The marker is not a count of all agent-written changes.", text)
        # Whoever repeats it gets the same, also when more has landed since.
        proof = git(REPO, 5, "rev-parse", "--short=12", "numbers")
        for command in (f"git show {proof}:verified.tsv | sed 1d", f"git rev-list --count --no-merges {'c' * 12}\n", f"--grep '^Spool-Job: ' {'c' * 12}\n"):
            self.assertIn(command, text)
        # Each day has what landed on it. Midnight ends the day before.
        self.assertIn("| January 3 | 400 | 334 |\n| January 2 | 1,060 | 900 |\n| January 1 | 40 | 0 |\n", text)
        self.assertIn("GitHub first checked a change that landed on January 2, 2026.", page.source)
        # The thread ends at its number, and every moment tells its own.
        self.assertIn(f'<circle class="end" cx="100%" cy="{round(100 - 1234 / 15, 2)}%"', page.source)
        self.assertEqual(re.findall(r'dy="-22">(.*?)</text>', page.source)[2:4],
                         ["Jan 2, 12:00 UTC: 700 of 900 verified", "Jan 3, 00:00 UTC: 900 of 1,100 verified"])
        self.assertEqual(re.findall(r'<li><(?:img .*?src="/marks/([\w-]+).svg".*?|i></i)><b>(.*?)</b><svg[^>]*><rect width="([\d.]+)%"', page.source),
                         [("claude-code", "Claude Code", "100"), ("", "&#60;b&#62;own&#60;/b&#62;", "0.25")])
        self.assertIn('<a href="https://github.com/somebody">somebody</a>', page.source)
        # A legacy receipt proves its dated scalar, not historical star totals.
        self.assertEqual(page.source.count('<figure class="curve">'), 1)
        self.assertNotIn("Observed star counts", page.source)
        self.assertNotIn('id="release-downloads"', page.source)

    def test_the_page_of_the_numbers_grows_with_them(self):
        weeks = [[f"{datetime.fromtimestamp(1767571200 + week * 604800, timezone.utc):%Y-%m-%dT00:00:00Z}", week * 10, week * 9, week] for week in range(40)]
        more = COUNTED | {
            "started_at": "2026-01-05T00:00:01Z", "read_at": weeks[-1][0], "changes": 390, "verified": 351, "verified_since": "2026-01-05T00:00:01Z",
            "stars": 39, "minutes_to_land": 400, "people": ["somebody", "else"], "people_without_account": 2, "projects_with_topic": 1,
            "downloads": {"kind": "github_release_assets", "observed_at": weeks[-1][0], "total": 1234,
                          "platforms": {"macOS": {"app": 210, "cli": 80}, "Windows": {"app": 35, "cli": 9},
                                        "Linux": {"app": 0, "cli": 900}}},
            "star_history": {"kind": "observed_github_counts", "observed_at": weeks[-1][0], "count": 39,
                             "rows": [[weeks[8][0], 8], [weeks[-2][0], 43], [weeks[-1][0], 39]]},
            "lent": [{"login": "kim", "requests": 1, "changes": 2, "agents": ["Codex"]}], "history": {"step": "week", "rows": weeks}}
        file = REPO.with_name("more.json")
        file.write_text(json.dumps(more))
        subprocess.run(["node", REPO / "site/build.mjs", REPO.with_name("more"), file], env=ENV, check=True, stdout=subprocess.DEVNULL)
        page, text = ((REPO.with_name("more") / f"numbers.{end}").read_text() for end in ("html", "md"))
        self.assertIn("## Week by week\n\n| Week from | Changes | Verified |\n| --- | --- | --- |\n| September 28 | 10 | 9 |\n", text)
        self.assertEqual(text.count("| 10 | 9 |"), 28)
        self.assertIn("| [kim](https://github.com/kim) | Codex | 2 |", text)
        for words in ("7 hours or less", "2 people beside them", "and 2 without an account", "39 GitHub stars in the dated count.", "1 project says"):
            self.assertIn(words, text)
        self.assertEqual(page.count('<figure class="curve">'), 2)
        self.assertIn(">March 2, 2026 at 00:00 UTC: 8 stars</text>", page)
        self.assertIn(">September 28, 2026 at 00:00 UTC: 43 stars</text>", page)
        self.assertIn("39 GitHub stars observed October 5, 2026 at 00:00 UTC.", page)
        self.assertIn("Missing days are not measured", page)
        self.assertIn("Observed star counts", page)
        self.assertIn('id="release-downloads"', page)
        self.assertIn("1,234 file requests", page)
        self.assertIn("| Linux | 0 | 900 |", text)
        self.assertIn("| **Total** | **245** | **989** |", text)
        # The observed count may decline, so use the earlier 43 as the ceiling.
        self.assertIn(f'<circle class="end" cx="100%" cy="{round(100 - 39 / 43 * 100, 2)}%"', page)
        self.assertNotIn("GitHub first checked", page)

    def test_the_server_gives_markdown_to_agents_and_builds_only_what_changed(self):
        config = json.loads((SITE / "vercel.json").read_text())
        accept = "text/markdown, text/html, */*"

        def answer(path, accept=accept, asks=()):
            for route in config["routes"]:
                found = re.fullmatch(route["src"], path)
                if found and all(part["key"] in asks if part["type"] == "query" else re.fullmatch(part["value"], accept)
                                 for part in route.get("has", [])):
                    if "status" in route:
                        return route["headers"]["Location"]
                    path = route["dest"].replace("$1", found[1] if found.groups() else "")
            return path

        for address, page in LISTED.items():
            self.assertEqual(answer(address), page.link("alternate"))
            for path in (address, page.link("alternate")):
                self.assertIn({"key": "Vary", "value": "Accept"}, [
                    header for rule in config["headers"] if re.fullmatch(rule["source"], path) for header in rule["headers"]])
        # The directly addressable Markdown homepage is another format, not
        # another canonical URL. Keep the agent response and Vary intact.
        canonical = lambda path: [header["value"] for rule in config["headers"]
                                  if re.fullmatch(rule["source"], path)
                                  for header in rule["headers"] if header["key"] == "Link"]
        self.assertEqual(canonical("/index.md"), ['<https://spoolsf.com/>; rel="canonical"'])
        for path in ("/", "/indexXmd", "/404.md"):
            self.assertEqual(canonical(path), [])
        # The first page can say what a browser does with it. That is the same page and one more script.
        self.assertEqual((answer("/", "text/html", {"look"}), answer("/", "text/html")), ("/look", "/"))
        look = re.sub(r'<meta name="robots" content="noindex">\s*<script src="/look\.\w+\.js"></script>\s*', "", PAGES["/look"].source)
        static_home = re.sub(r'<div hidden data-latest-receipt>[^<]*</div><script type="module" src="/latest-numbers\.\w+\.mjs"></script>', "", HOME.source)
        self.assertEqual(look, static_home)
        self.assertNotIn("data-latest-receipt", PAGES["/look"].source)
        self.assertNotRegex(PAGES["/look"].source, r'<script[^>]+src="/latest-numbers\.\w+\.mjs"')
        self.assertEqual(answer("/contact", "text/html"), "/contact")
        self.assertEqual(answer("/contact"), "/contact.md")
        for path in ("/about", "/privacy"):
            self.assertIn(answer(path), PAGES)
        for path in ("/logos.svg", "/install.sh", "/llms.txt", "/.well-known/agent-skills/index.json"):
            self.assertEqual(answer(path), path)
        # What has its content in its name never changes. Outside of brackets Vercel reads these signs in its own way.
        for name in ("site.0123abcd.js", "docs.0123abcd.css"):
            self.assertIn("immutable", str([rule["headers"] for rule in config["headers"] if re.fullmatch(rule["source"], f"/{name}")]))
        for rule in config["headers"]:
            if rule["source"] == "/((?!numbers$)(?!contact$)(?!pricing$)(?!account$)(?!account/device$)(?!cloud/device$).+)":
                continue  # Explicit single negative lookahead for the noncanonical paths.
            self.assertNotRegex(re.sub(r"\([^()]*\)", "", rule["source"]), r"[][{}*+?]")
        # Vercel skips a build when this command succeeds.
        for before, skips in (("HEAD~1", False), ("HEAD", True), ("", False)):
            done = subprocess.run(["sh", "-c", config["ignoreCommand"]], cwd=REPO / "site", stderr=subprocess.DEVNULL,
                                  env=ENV | {"VERCEL_GIT_PREVIOUS_SHA": before}, check=False)
            self.assertEqual(done.returncode, 0 if skips else 1, before)
        for name in ("README.md", "CHANGELOG.md", "docs", "skills", "desktop/src/markdown.mjs"):
            self.assertIn(f" ../{name}", config["ignoreCommand"])

    def test_nothing_comes_from_another_server(self):
        for page in PAGES.values():
            for tag, attrs in page.tags:
                for name in ("src", "srcset"):
                    self.assertTrue(attrs.get(name, "/").startswith("/"), attrs)
                if tag == "link" and attrs["rel"] != "canonical":
                    self.assertTrue(attrs["href"].startswith("/"), attrs)
                # The security policy blocks all three, so they would only seem to work.
                data = attrs.get("type") == "application/ld+json"
                self.assertFalse(tag == "style" or tag == "script" and "src" not in attrs and not data, page.name)
                self.assertFalse([a for a in attrs if a == "style" or a.startswith("on")], attrs)
        for target in re.findall(r"url\(([^)]*)\)", "".join(p.read_text() for p in OUT.glob("*.css"))):
            self.assertRegex(target, r"^/[a-z0-9][a-z0-9./]*$")
        config = json.loads((SITE / "vercel.json").read_text())
        strict = "default-src 'none'; base-uri 'none'; object-src 'none'; frame-ancestors 'none'; form-action 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'none'; manifest-src 'self'; media-src 'none'; worker-src 'none'; upgrade-insecure-requests"
        enabled = strict.replace("connect-src 'none'", "connect-src https://spoolsf.com/api/latest-numbers")
        home_enabled = enabled.replace("connect-src https://spoolsf.com/api/latest-numbers;", "connect-src https://spoolsf.com/api/latest-numbers https://spoolsf.com/api/latest-stars;")
        rules = config["headers"]
        policies = [h["value"] for r in rules for h in r["headers"] if h["key"] == "Content-Security-Policy"]
        contact_enabled = strict.replace("connect-src 'none'", "connect-src https://spoolsf.com/api/contact")
        account_enabled = strict.replace("form-action 'none'", "form-action 'self'").replace("connect-src 'none'", "connect-src 'self'")
        self.assertEqual(set(policies), {strict, enabled, home_enabled, contact_enabled, account_enabled})
        diagnostic = next(r for r in config["routes"] if r["src"] == "/" and
                          {"type": "query", "key": "look"} in r.get("has", []))
        self.assertEqual(diagnostic["dest"], "/look")
        self.assertFalse(diagnostic.get("continue", False))
        self.assertEqual(diagnostic["headers"]["Content-Security-Policy"], strict)
        self.assertEqual(config["functions"]["api/contact.mjs"], {"maxDuration": 15})
        self.assertEqual(config["functions"]["api/auth/github.mjs"]["maxDuration"], 10)
        self.assertEqual(config["functions"]["api/billing/webhook.mjs"]["maxDuration"], 15)
        self.assertEqual(set(config["functions"]), {
            "api/latest-numbers.mjs", "api/latest-stars.mjs", "api/contact.mjs",
            "api/auth/github.mjs", "api/auth/callback.mjs", "api/auth/session.mjs", "api/auth/signout.mjs",
            "api/auth/device/start.mjs", "api/auth/device/poll.mjs", "api/auth/device/approve.mjs",
            "api/account.mjs", "api/account/entitlements.mjs", "api/account/quota.mjs",
            "api/billing/checkout.mjs", "api/billing/portal.mjs", "api/billing/webhook.mjs", "api/billing/usage.mjs",
            "api/cloud/device.mjs", "api/cloud/link.mjs", "api/cloud/status.mjs",
            "api/cloud/heartbeat.mjs", "api/cloud/lease.mjs", "api/cloud/writer.mjs", "api/cloud/checkpoint.mjs",
            "api/cloud/grants.mjs", "api/cloud/device/token.mjs", "api/cloud/device/confirm.mjs",
        })
        self.assertEqual(config["functions"]["api/cloud/status.mjs"]["includeFiles"], "cloud/{schema,auth}.sql")
        self.assertEqual(config["functions"]["api/auth/github.mjs"]["includeFiles"], "cloud/{schema,auth}.sql")
        self.assertEqual(config["functions"]["api/billing/usage.mjs"]["includeFiles"], "{cloud/schema.sql,cloud/auth.sql,pricing.json}")

        def applies(part, host, accept, query):
            value = {"host": host, "header": accept, "query": query.get(part.get("key"))}[part["type"]]
            return value is not None and ("value" not in part or re.fullmatch(part["value"], value))

        for path in ("/", "/numbers", "/look", "/numbers.md", "/index.md", "/index.html", "/numbers.html",
                     "/numbers/", "/Numbers", "/contact", "/contact.md", "/contact.html", "/contact/", "/Contact", "/account", "/account/device", "/account.md", "/cloud/device", "/api/contact", "/api/latest-numbers", "/api/latest-stars", "/docs/about", "/images/a.svg", "/missing"):
            for host in ("spoolsf.com", "spool.ashlr.ai", "www.spoolsf.com", "preview.invalid", None):
                for accept in ("text/html", "application/json, text/markdown", "*/*", None):
                    for query in ({}, {"look": ""}, {"look": "1"}):
                        selected = [h["value"] for r in rules if re.fullmatch(r["source"], path)
                                    and all(applies(p, host, accept, query) for p in r.get("has", []))
                                    and not any(applies(p, host, accept, query) for p in r.get("missing", []))
                                    for h in r["headers"] if h["key"] == "Content-Security-Policy"]
                        live = host == "spoolsf.com" and path in ("/", "/numbers", "/contact", "/account", "/account/device", "/cloud/device") and "text/markdown" not in (accept or "") and (path != "/" or "look" not in query)
                        self.assertEqual(selected, [home_enabled if live and path == "/" else contact_enabled if live and path == "/contact" else account_enabled if live and path in ("/account", "/account/device", "/cloud/device") else enabled if live else strict], (path, host, accept, query))
        self.assertFalse(any(r["destination"].startswith("https:") for r in config["rewrites"]))


    def test_agent_first_improvement_distinguishes_resting_from_landed(self):
        guide = (OUT / "llms.txt").read_text()
        first = guide.split("6. Make that one change", 1)[1].split("Step 4:", 1)[0]
        self.assertIn('A successful first change reports "landed":1', first)
        self.assertIn('"landed":0', first)
        self.assertIn('spool improve status', first)
        self.assertIn('recent', first)
        self.assertIn('broke', first)
        self.assertIn('Only show the diff if something landed', first)
        self.assertNotIn('itself with "status":"resting" and "landed":1', first)

    def test_agent_checks_for_claims_before_taking_a_job(self):
        for folder in (SITE, OUT):
            with self.subTest(folder=folder):
                guide = (folder / "llms.txt").read_text()
                jobs = guide.partition("## Take jobs\n")[2].partition("\n## ")[0]
                before, take, _ = " ".join(jobs.split()).partition("Take the oldest one that nobody took in the last day")
                self.assertTrue(take)
                self.assertIn("read its text and its comments first", before)
                self.assertIn("A claim can be in either", before)

    def test_agent_guides_explain_the_factory_and_context_limits(self):
        text = (OUT / "llms.txt").read_text()
        for name in ("llms.txt", "agents.md"):
            guide = (OUT / name).read_text()
            self.assertIn("SF means software factories, a nod to San Francisco", guide)
            self.assertIn("verification-principle.md", guide)
        self.assertIn("V(x,T) = sum_{i in U} w_i A_i(x,T) L_i(T)", text)
        self.assertIn("Each worker has its own `context_bytes` limit", text)
        self.assertIn("name fewer files", text)
        self.assertIn("start a new job", text)
        self.assertNotIn("raise each", text)

    def test_every_tool_has_its_own_mark(self):
        names = [a["data-mark"] for _, a in HOME.tags if "data-mark" in a]
        self.assertEqual(len(names), len(set(names)))
        self.assertIn('<li data-mark="grok">Grok Build TUI</li>', HOME.source)
        self.assertIn('<li data-mark="cursor">Grok Build ACP</li>', HOME.source)
        self.assertEqual((SITE / "logos.svg").read_text(), logos.picture(), "run python3 brand/logos.py")
        thread = {a["data-mark"]: a.get("data-thread") for _, a in HOME.tags if "data-mark" in a}
        self.assertEqual(thread["claude"], thread["claude-code"], "Claude is orange, as an agent and as a model")

    def test_story_mark_decimal_compaction_preserves_every_vector_token(self):
        original = logos.picture(compact=False).encode()
        compact = logos.picture().encode()
        self.assertEqual(hashlib.sha256(original).hexdigest(), "e603de830082ca3b39cc6d5808efdc8e60bee194ee3f8db150c2d03139e32707")
        self.assertEqual(compact, (SITE / "logos.svg").read_bytes())
        self.assertLess(len(gzip.compress(compact)), len(gzip.compress(original)))
        before, after = [list(ElementTree.fromstring(value).iter()) for value in (original, compact)]
        self.assertEqual(len(before), len(after))
        tokens = re.compile(r"[A-DF-Za-df-z]|[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[Ee][+-]?\d+)?")
        def path(value):
            self.assertFalse(re.sub(r"[\s,]", "", tokens.sub("", value)))
            return [part if part.isalpha() else Decimal(part) for part in tokens.findall(value)]
        for a, b in zip(before, after):
            self.assertEqual((a.tag, a.text, a.tail), (b.tag, b.text, b.tail))
            self.assertEqual({k: v for k, v in a.attrib.items() if k != "d"}, {k: v for k, v in b.attrib.items() if k != "d"})
            self.assertEqual("d" in a.attrib, "d" in b.attrib)
            if "d" in a.attrib:
                self.assertEqual(path(a.attrib["d"]), path(b.attrib["d"]))

    def test_grok_bot_header_mark_is_the_existing_source_derived_mask(self):
        # rsvg-convert -w 24 -h 24 desktop/public/brands/grokbot.svg -o mark.png
        # magick mark.png -alpha extract -threshold 50% -depth 1 gray:mark.mask
        source = ROOT / "desktop/public/brands/grokbot.svg"
        self.assertEqual(hashlib.sha256(source.read_bytes()).hexdigest(), "f9a0eb8ce13421e9b5e372b6e60401600c05484a35aaadc65a539ec7b9f891e6")
        encoded, = re.findall(r'grok=atob\("([A-Za-z0-9+/=]+)"\)', (SITE / "story.js").read_text())
        mask = base64.b64decode(encoded, validate=True)
        self.assertEqual(len(mask), 72)
        self.assertEqual(hashlib.sha256(mask).hexdigest(), "f176a02a151723cd3c7fb6cf18b8eab4f4033646ea24eade1f8d15a29ee35979")

    def test_readme_tour_selects_motion_and_screen_size_before_the_theme_fallback(self):
        source = (REPO / "README.md").read_text()
        markdown = (OUT / "index.md").read_text()
        pictures = re.findall(r"<picture>(.*?)</picture>", source, re.S)
        dark = "(prefers-color-scheme: dark)"
        self.assertEqual(source.partition("\n# ")[0].count("<picture>"), 2)
        self.assertTrue(source.startswith("<picture>"))
        logo, story = pictures[:2]
        self.assertTrue(source.partition("\n# ")[0].rstrip().endswith("</picture>"))
        lockup = "https://raw.githubusercontent.com/ashlrai/spool/main/brand/spool-lockup"
        self.assertIn(f'<source media="{dark}" srcset="{lockup}-dark.svg">', logo)
        self.assertIn(f'<img src="{lockup}.svg" width="260"', logo)
        self.assertIn(f"]({lockup}.svg)", markdown)

        def check(picture, media, preferred, fallback):
            # A browser takes the first matching source, even if a later one fits better.
            self.assertEqual(re.findall(r'<source media="([^"]+)" srcset="([^"]+)"', picture), [
                (f"{media} and {dark}", preferred.format("-dark")),
                (media, preferred.format("")),
                (dark, fallback.format("-dark")),
            ])
            default = fallback.format("")
            self.assertIn(f'<img src="{default}"', picture)
            self.assertIn(f"]({OURS}/{default.removeprefix('site/')})", markdown)

        check(story, "(prefers-reduced-motion: reduce)",
              "docs/images/story-still{}.svg", "docs/images/story{}.svg")
        self.assertNotIn("readme-app-loop", source)
        for view in ("live", "changes"):
            stem = f"site/images/workshop/{view}"
            picture, = [part for part in pictures if f'src="{stem}.webp"' in part]
            # At 768px, GitHub's sidebar leaves just 406px for the README.
            check(picture, "(max-width: 1024px)", stem + "-narrow{}.webp", stem + "{}.webp")
            for theme in ("", "-dark"):
                self.assertIn(f'srcset="{stem}-narrow{theme}.webp" width="420"', picture)
            self.assertIn(f'<img src="{stem}.webp" width="860"', picture)

    def test_readme_product_pictures_are_small_in_both_themes(self):
        source = (REPO / "README.md").read_text()
        markdown = (OUT / "index.md").read_text()
        for suffix in ("", "-dark"):
            total = 0
            for stem in ("docs/images/readme-pool", "site/images/phone-usage"):
                path = stem + suffix + ".webp"
                public = path.removeprefix("site/")
                if suffix:
                    self.assertIn(f'srcset="{path}"', source)
                else:
                    self.assertIn(f'src="{path}"', source)
                    self.assertIn(f"]({OURS}/{public})", markdown)
                data = (REPO / path).read_bytes()
                self.assertEqual(data[8:12], b"WEBP")
                self.assertEqual((OUT / public).read_bytes(), data)
                total += len(data)
            self.assertLess(total, 128 * 1024)

    def test_readme_links_each_worker_under_its_recorded_status(self):
        source = (REPO / "README.md").read_text()
        texts = [(OUT / file).read_text() for file in ("index.md", "llms-full.txt")]
        self.assertEqual(source.count("tool-marks.svg"), 0, "GitHub can show the entire sheet for a fragment")
        groups = [[], [], []]
        aliases = {"grok": "Grok Build TUI", "cursor": "Grok Build ACP (Cursor)",
                   "amp": "Amp (amp-acp)", "crush": "Charm Crush", "hermes": "Hermes Agent"}
        for row in json.loads((REPO / "adapters/agents.json").read_text()):
            if not row.get("program"):
                continue
            group = 0 if not row.get("kind") else 1 if row.get("tried") else 2
            link = row.get("docs") or "docs/providers.md#" + row["name"].lower().replace(" ", "-")
            if row["id"] == "cursor":
                link = "docs/providers.md#grok-build"
            groups[group].append((row["mark"], aliases.get(row["id"], row["name"]), link))
        groups.append([("github", "GitHub", "docs/requests.md#github"),
                       ("linear", "Linear", "docs/requests.md#linear-and-jira"),
                       ("jira", "Jira", "docs/requests.md#linear-and-jira"),
                       ("slack", "Slack", "docs/requests.md#slack")])
        groups.append([("orca", "Orca", "docs/apps-many-agents.md#orca")])
        titles = ["**Built-in workers**", "**Project workers with a completed job here**",
                  "**Setups awaiting a first completed job**", "### Work requests", "### Workspace handoff", "### Other connections"]
        files = []
        for title, end, expected in zip(titles, titles[1:], groups):
            section = source.split(title)[1].split(end)[0]
            links = re.findall(r'\[<img src="site/images/tool-([\w-]+)\.svg" alt="([^"]+)" title="\2" '
                               r'width="48" height="48">\]\(([^)]+)\)', section)
            self.assertEqual(section.count("<img "), len(links), title)
            self.assertCountEqual(links, expected, title)
            for mark, name, link in links:
                files.append(SITE / f"images/tool-{mark}.svg")
                target = f"{OURS}/{link}" if link.startswith("docs/") else link
                for text in texts:
                    self.assertIn(f"[{name}]({target})", text)
        self.assertEqual(source.count('src="site/images/tool-'), len(files))
        self.assertCountEqual(files, (SITE / "images").glob("tool-*.svg"))
        for text in texts:
            self.assertNotIn("site/images/tool-", text)

    def test_readme_marks_are_standalone_icons(self):
        for file in (SITE / "images").glob("tool-*.svg"):
            with self.subTest(file=file.name):
                source = file.read_text()
                tile = ElementTree.fromstring(source)
                self.assertEqual(tile.get("viewBox"), "0 0 48 48")
                icon, = tile.findall(".//{*}svg")
                self.assertEqual((icon.get("width"), icon.get("height")), ("36", "36"))
                self.assertNotRegex(source, r"<(?:view|text|image|use)\b")
                self.assertEqual(source, logos.readme(file.stem.removeprefix("tool-")), "run python3 brand/logos.py")

    def test_observed_writer_receipt_and_fallbacks_are_reproducible(self):
        script = (SITE / "story.js").read_text()
        packed, = re.findall(r'observedReceipt=observedWork\("([A-Za-z0-9+/=]+)"\)', script)
        self.assertEqual(packed, observed_work.pack())
        for name, width, height, down, dark in [
            ("observed", 900, 670, False, False),
            ("observed-dark", 900, 670, False, True),
            ("observed-long", 390, 2150, True, True),
        ]:
            with self.subTest(name=name):
                source = (SITE / f"images/{name}.svg").read_text()
                self.assertEqual(source, observed_work_svg.draw(width, height, down, dark))
                self.assertEqual(source, (OUT / f"images/{name}.svg").read_text())
                self.assertIn("Observed Spool work", source)
        # The previous public author-time graph is still a distinct, available artifact.
        self.assertIn('href="/images/land.svg"', (OUT / "index.html").read_text())
        self.assertTrue((OUT / "images/land.svg").is_file())

    def test_other_coding_tools_have_sources_and_no_named_workers(self):
        guide = (REPO / "docs/providers.md").read_text().split("### Tools outside the catalog")[1].split("\n### ")[0]
        names = re.findall(r"\[([^]]+)\]\(https://", guide)
        self.assertTrue(names)
        home = (OUT / "index.html").read_text()
        after = home.split('aria-label="Coding agents"')[1].split('</ul>')[0]
        self.assertNotIn('Bring your own agents', home)
        self.assertIn('href="/docs/providers#tools-outside-the-catalog"', after)
        gallery = [row for row in WorkRows(after).rows if row["href"] == "/docs/providers#tools-outside-the-catalog"]
        self.assertCountEqual([row["name"] for row in gallery], names)
        self.assertTrue(all(row["href"] == "/docs/providers#tools-outside-the-catalog" for row in gallery))
        self.assertEqual(len(gallery), 15)
        workers = {row["name"] for row in json.loads((REPO / "adapters/agents.json").read_text())}
        for name in names:
            self.assertIn(name, after)
            self.assertIn(name, (OUT / "index.md").read_text())
            self.assertNotIn(name, workers)

    def test_the_front_page_and_the_text_for_agents_name_all_it_works_with(self):
        page, text = (OUT / "index.html").read_text(), (OUT / "llms.txt").read_text()
        read = lambda name: json.loads((REPO / f"adapters/{name}.json").read_text())
        table, others = read("agents"), read("works")
        for name in ("OpenRouter", "LiteLLM"):
            row, = [one for one in others["models"] if one["name"] == name]
            self.assertEqual(row["mark"], name.lower())
            self.assertEqual(row["page"], "docs/providers.md#model-gateways")
        programs = {row["program"]: row for row in reversed(table) if row.get("program")}
        # A persistent agent that is a coding agent, too, is shown once, there.
        alone = [row for row in table if row.get("kind") == "persistent" and row["name"] not in {one["name"] for one in programs.values()}]
        labels = {"grok": "Grok Build TUI", "cursor": "Grok Build ACP"}
        self.assertIn('aria-description="Formerly Cursor."', page)
        coding = [row | {"name": labels.get(row["id"], row["name"])} for row in programs.values()]
        examples = json.loads((REPO / "site/workspace-examples.json").read_text())
        workbenches = read("workbenches")
        cloud = {"name": "Spool Cloud", "mark": "spool", "how": "Sign in with GitHub if invited.",
                 "page": "docs/hosted.md#spool-cloud"}
        agent_examples = json.loads((REPO / "site/agent-examples.json").read_text())
        wanted = [coding + agent_examples, alone, workbenches + examples, others["models"], others["chat"], [cloud] + others["places"], others["requests"]]
        collections = page.partition('<div class="works">')[2].partition('<p class="yours">')[0]
        parts = re.findall(r'<div><h3>([^<]+)</h3><p>(.*?)</p></div><ul[^>]*>(.*?)</ul>', collections)
        self.assertEqual([title for title, _, _ in parts], [
            "Coding agents", "Persistent agents", "Apps for many agents", "Models", "Chat", "Where it runs", "Work requests"])
        beta_link = ' <a href="/contact?topic=spool-cloud">Request access</a>. <a href="/pricing">Pricing</a>. <a href="/account">Sign in</a> if invited.'
        self.assertEqual(parts[5][1], "Paid private beta." + beta_link)
        self.assertNotIn("Related guides", collections)
        self.assertNotIn("More agent tools", collections)
        # Independent read of the contribution column, not the runner's tried flag.
        guide = (REPO / "docs/persistent-agents.md").read_text()
        recorded = set(re.findall(r"^\| \[([^]]+)\]\([^)]+\) \| [^|]+ \| \[[^]]+\]\(https://github\.com/ashlrai/spool/(?:pull/\d+|commit/[a-f0-9]{40})\) \|$", guide, re.M))
        self.assertTrue(recorded <= {one["name"] for one in table if one.get("kind") == "persistent"})
        for group, ((title, about, rows), names) in enumerate(zip(parts, wanted)):
            found = WorkRows(rows).rows
            self.assertEqual(len(found), rows.count("<li>"), title)
            self.assertEqual(sorted(row["name"] for row in found), sorted(row["name"] for row in names))
            expected = {row["name"]: row for row in names}
            # llms.txt keeps the evidence; the human homepage no longer grades the agents.
            count = sum(one["name"] in recorded for one in alone)
            documented_about = f"{len(alone)} persistent agents listed. {count} have a contribution recorded here." if group == 1 else re.sub(r"<[^>]*>", "", about.removesuffix(beta_link))
            if group == 0:
                known = sum(not row.get("kind") or bool(row.get("tried")) for row in coding)
                documented_about = f"The first {known} of these have finished jobs here. The rest use named setups or documented interfaces."
            said = text.partition(f"### {title}\n\n{documented_about}\n\n")[2].partition("\n\n")[0]
            def documented_status(row):
                if group == 1:
                    return ("Contribution recorded" if row["name"] in recorded else "Contribution not yet recorded") + ". "
                if group == 2:
                    return ("Recognized workspace" if row["name"] in {one["name"] for one in workbenches} else "Independent tool") + ". "
                return ""
            def guide(row):
                path, _, part = row["href"].partition("#")
                if group == 0 and part.startswith("agent-"):
                    part = "use-any-other-agent"  # Only the HTML table has row anchors.
                return OURS + path + ".md" + ("#" + part if part else "")
            plain = [f'- {row["name"]}: {documented_status(row)}{expected[row["name"]]["how"] if expected[row["name"]].get("documented") else row["how"]} [Guide]({guide(row)})' for row in found]
            compact = group in (2, 4, 5, 6)
            self.assertEqual(said.replace("`", "") if compact else said, "\n".join(plain))
            for row in found:
                one = expected[row["name"]]
                self.assertNotIn("badge", one, row["name"])
                if group == 2 and "file" in one:
                    path = f'/images/workspaces/{one["file"]}'
                else:
                    mark = one["mark"]
                    path = "/images/instinct.webp" if mark == "instinct" else f'/marks/{mark}.{"png" if mark in {"google-colab", "prime-agent", "trae-cn", "zcode", "nvidia", "ante", "codebuff", "freebuff", "mimo"} else "svg"}'
                self.assertEqual(row["src"], path, row["name"])
                self.assertTrue((OUT / path[1:]).is_file(), row["name"])
                if path.startswith("/marks/"):
                    source_dir = "brand/website-marks" if path.endswith(".png") else "desktop/public/brands"
                    self.assertEqual((OUT / path[1:]).read_bytes(), (REPO / source_dir / path.split("/")[-1]).read_bytes(), row["name"])
                self.assertEqual(path.startswith("/marks/guide-"), row["name"] == "Hosted agents", row["name"])
                if group == 0 and not one.get("documented"):
                    if one.get("kind"):
                        how = ("Has finished jobs here." if one.get("tried") else "No completed job recorded here.") + f' `--connect {one["id"]} --project FOLDER`'
                        target = f'docs/providers.md#agent-{one["id"]}'
                        if one["id"] == "cursor":
                            how = "Formerly Cursor. " + how
                    else:
                        how = f'Has finished jobs here. Spool reads what is left of its plan. `--connect {one["id"]}`'
                        guide_id = {"claude": "claude-code", "codex": "codex", "grok": "grok-build",
                                    "agy": "antigravity", "devin": "devin"}
                        target = "docs/providers.md#" + guide_id[one["id"]]
                elif group == 1:
                    how, target = one["needs"] + ".", "docs/persistent-agents.md#what-each-one-needs"
                elif group == 2 and "folder" in one:
                    how = f'Recognized workspace folder: `{one["folder"]}`. Choose a project and connect a coding agent.'
                    target = "docs/apps-many-agents.md#recognized-workspaces"
                else:
                    how, target = one["how"], one["page"]
                self.assertEqual(row["status"], "", row["name"])
                self.assertEqual(row["persistent"], group == 1, row["name"])
                if one.get("documented"):
                    how = "Workspace guide" if row["name"] in ("Codebuff", "Freebuff") else "Interface guide"
                self.assertEqual(row["how"], how.replace("`", "") if compact else how, row["name"])
                self.assertEqual(row["href"], "/" + target.replace(".md", ""), row["name"])
        self.assertEqual(len({row["src"] for row in WorkRows(parts[0][2]).rows if row["name"] in {one["name"] for one in coding}}), len(programs), "two registered agents have the same mark")
        self.assertIn('class="grok-family"', parts[0][2])
        self.assertEqual(parts[0][2].count('class="grok-family"'), 2)
        self.assertIn("Meta Muse", parts[1][2])
        known = {row["program"] for row in table if row.get("program") and ("kind" not in row or "tried" in row)}
        self.assertEqual(parts[0][1], "Workers and interface guides.")
        self.assertEqual(len(WorkRows(parts[0][2]).rows), 50)
        self.assertTrue(all(len(WorkRows(rows).rows) % 2 == 0 for _, _, rows in parts))
        first = WorkRows(parts[0][2]).rows[:len(known)]
        self.assertEqual({row["name"] for row in first}, {row["name"] for row in coding if row["program"] in known})
        self.assertEqual(parts[0][2].count("Has finished jobs here."), len(known))
        self.assertEqual(parts[1][1], "One shared list of work, even when an agent lives in its own app. Each joins in the way its maker supports.")
        self.assertNotIn("Contribution recorded", parts[1][2])
        self.assertNotIn("Contribution not yet recorded", parts[1][2])
        self.assertTrue((OUT / "marks/instinct.svg").is_file(), "the previous mark URL still works")
        self.assertEqual((OUT / "images/instinct.webp").read_bytes(), (SITE / "images/instinct.webp").read_bytes())

    def test_workspace_examples_are_documentation_only_and_credit_each_maker(self):
        examples = json.loads((SITE / "workspace-examples.json").read_text())
        apps = json.loads((REPO / "adapters/workbenches.json").read_text())
        self.assertTrue({app["name"] for app in apps}.isdisjoint(row["name"] for row in examples))
        self.assertEqual(len({row["file"] for row in examples}), len(examples))
        guide = (REPO / "docs/apps-many-agents.md").read_text()
        root = SITE / "images/workspaces"
        sources = (root / "NOTICE.txt").read_text()
        size = 0
        for row in examples:
            self.assertEqual(set(row), {"name", "file", "page", "how"})
            name, file = row["name"], row["file"]
            self.assertEqual(row["page"], "docs/apps-many-agents.md#" + name.lower().replace(" ", "-"))
            maker = re.search(r"^#### " + re.escape(name) + r"\n\n\[[^]]+\]\((https://github.com/[^)]+)\)", guide, re.M)
            self.assertIsNotNone(maker, name)
            source = re.escape(maker[1]) + "/blob/[0-9a-f]{40}/[^\n]+"
            data = (root / file).read_bytes()
            size += len(data)
            self.assertRegex(sources, re.escape(name + " (" + file) + r", [^)]+\)\n" + source + "\nSHA-256 " + hashlib.sha256(data).hexdigest())
        self.assertLess(size, 20_000)

    def test_provider_guide_uses_registered_adapter_marks(self):
        guide = PAGES["/docs/providers"].source
        registry = json.loads((REPO / "adapters/agents.json").read_text())
        entries = {one["id"]: one for one in registry}
        marks = {name: one["mark"] for name, one in entries.items()}
        tables = re.findall(r"<table>(.*?)</table>", guide, re.S)
        gateways, = [one for one in tables if '<th scope="col">Gateway</th>' in one]
        for name in ("OpenRouter", "LiteLLM"):
            self.assertIn(f'/marks/{name.lower()}.svg', gateways)
        for heading, column in (("You have", 2), ("Tried here", 1)):
            tagged = [one for one in tables if f'<th scope="col">{heading}</th>' in one]
            self.assertEqual(len(tagged), 1, heading)
            ids, marked = set(), 0
            for anchor, row in re.findall(r'<tr(?: id="([^"]+)")?>(.*?)</tr>', tagged[0], re.S)[1:]:
                cells = re.findall(r"<td>(.*?)</td>", row, re.S)
                code = re.search(r"<code>([\w-]+)</code>", cells[column])
                name = code[1] if code else None
                if name:
                    ids.add(name)
                mark = marks.get(name)
                if heading == "Tried here":
                    entry = entries[name]
                    self.assertEqual(anchor, "agent-" + name)
                    self.assertEqual(re.findall(r'<a href="([^"]+)">', cells[0]), [entry["docs"]])
                    setup = "grok-build" if name == "cursor" else "use-any-other-agent"
                    self.assertIn(f'href="/docs/providers#{setup}"', cells[1])
                    self.assertEqual(cells[2], f'Job completed with {entry["tried"]}.' if entry.get("tried") else "No job recorded.")
                found = re.findall(r'<img(?: class="ink")? src="([^"]+)" alt="" width="28" height="28" loading="lazy">', cells[0])
                self.assertEqual(found, [f"/marks/{mark}.svg"] if mark else [], row)
                if mark:
                    marked += 1
                    self.assertTrue((OUT / f"marks/{mark}.svg").is_file(), name)
                else:
                    self.assertNotIn("<img", cells[0], row)
            self.assertGreater(marked, 0, heading)
            if heading == "Tried here":
                self.assertEqual(ids, {one["id"] for one in registry if one.get("kind") in ("acp", "command")})

    def test_the_night_says_the_times_it_draws(self):
        self.assertEqual(HOME.receipt_times, [(COUNTED["read_at"], "January 3, 2026 at 06:30 UTC")])
        self.assertEqual(HOME.star_times, [(COUNTED["read_at"], "January 3, 2026 at 06:30 UTC")])
        times = HOME.times
        self.assertGreater(len(times), 50)
        for stamp, shown in times:
            self.assertEqual(datetime.fromisoformat(stamp).strftime("%I:%M").lstrip("0"), shown.split()[0])

    def test_the_words_are_plain(self):
        for name, text in [(p.name, "".join(p.text)) for p in PAGES.values()] + [("llms.txt", (OUT / "llms.txt").read_text())]:
            # The documentation shows with an arrow where a menu leads.
            self.assertEqual(re.findall("[\u2013\u2014\u00b7]" if "docs" in name else "[\u2013\u2014\u00b7\u2192]", text), [],
                             f"{name}: write a full stop, a comma or a new sentence in place of these")

    def test_every_page_installs_it_with_a_line_that_is_tried_everywhere(self):
        tried = {line for system in (newcomer.UNIX, newcomer.WINDOWS) for line in system if "https://" in line}
        for name in ("README.md", "site/index.html", "site/llms.txt", "site/agents.md", "docs/start.md", "docs/releases.md"):
            lines = re.findall(r"(?:curl|irm|\$env:SPOOL_APP)[^`<\n]*/install\.[^`<\n]*", (ROOT / name).read_text())
            self.assertTrue({newcomer.UNIX[0], newcomer.WINDOWS[0]} <= set(lines) <= tried, (name, lines))

    def test_copying_the_install_steps_puts_spool_on_the_path_for_the_demo(self):
        def copied(source):
            blocks = re.findall(r'<div class="copy"><pre><code>(.*?)</code>', source, re.S)
            return [html.unescape(re.sub(r"</?span>", "", block)) for block in blocks]

        before_demo = PAGES["/docs/start"].source.partition('id="2-see-it-work"')[0]
        readme = (ROOT / "README.md").read_text().partition("\n## Install\n")[2].partition("\n## ")[0]
        demos = re.findall(r"^```\w*\n(.*?)\n```$", readme, re.M | re.S)
        first_step = (OUT / "llms.txt").read_text().partition("\n2. ")[0]
        for install, path, *_ in (newcomer.UNIX, newcomer.WINDOWS):
            demo = f"{install}\n{path}\nspool up spool-demo"
            with self.subTest(install=install):
                self.assertIn(f"{install}\n{path}", copied(before_demo))
                self.assertIn(demo, demos)
            with self.subTest(install=install, guide="agents"):
                self.assertIn(demo, copied(PAGES["/agents"].source))
                self.assertIn(demo, (OUT / "agents.md").read_text())
            with self.subTest(install=install, guide="llms.txt"):
                self.assertIn(f"   {install}\n   {path}\n   spool up spool-demo\n", first_step)

    def test_homepage_copies_the_offline_demo_for_the_selected_system(self):
        panel = HOME.source.partition('id="get"')[2].partition("</section>")[0]
        blocks = re.findall(r'<div class="copy" data-system="([^"]+)"><pre><code>(.*?)</code>', panel, re.S)
        for systems, (install, path, *_) in (("Mac Linux", newcomer.UNIX), ("Windows", newcomer.WINDOWS)):
            with self.subTest(systems=systems):
                self.assertEqual([html.unescape(text) for name, text in blocks if name == systems],
                                 [f"{install}\n{path}\nspool up spool-demo"])
        for words in ("Try offline", "Git", "Python 3.9", "PowerShell", "SPOOL_INSTALL_DIR"):
            self.assertIn(words, panel)

    def test_public_install_instructions_use_the_canonical_address(self):
        # Published install commands must match the canonical address the newcomer tests exercise.
        for name in ("README.md", "site/index.html", "site/llms.txt", "site/agents.md", "docs/start.md",
                     "docs/releases.md", "docs/numbers.md", "site/install.sh", "site/install.ps1"):
            source = (ROOT / name).read_text()
            self.assertNotIn("https://spool.ashlr.ai", source, name)
            self.assertRegex(source, r"https://spoolsf\.com/install\.(?:sh|ps1)\b", name)

    def test_it_loads_at_once(self):
        # Script and styles have their content in their name. So no page gets those of another version.
        assets = r'(?:src|href)="/([\w.]+\.(?:js|css))"'
        files = re.findall(assets, HOME.source)
        self.assertEqual(files, [name.replace(".", f".{hashlib.sha256((SITE / name).read_bytes()).hexdigest()[:8]}.")
                                 for name in ("site.css", "site.js", "story.js")])
        self.assertFalse((OUT / "factory/compact.svg").exists())
        self.assertFalse((OUT / "factory/wide.svg").exists())
        # The story comes after the first picture. The page is whole without it.
        self.assertIn(f'<script src="/{files[2]}" defer fetchpriority="low"></script>\n  </main>', HOME.source)
        self.assertNotIn("/story.", (OUT / "docs.html").read_text())
        first = ["index.html", *files[:2], "spool.woff2", "mark.svg"]
        systems = ["systems/macos.svg", "systems/windows.svg", "systems/linux.svg"]
        for names, most in ((first, 32_000), (systems, 4_500), ([files[2], "logos.svg"], 48_000)):
            self.assertLess(sum(len(gzip.compress((OUT / name).read_bytes())) for name in names), most)

        # A typical count has sparse quarter-hours as well as the cumulative chart.
        rng = random.Random(510)
        start = 1767571200  # 2026-01-05 UTC
        end = start + 984 * 900
        pace = []
        for at in sorted(rng.sample(range(start, end, 900), 510)):
            changes = rng.randint(1, 29)
            pace.append([at, changes, changes - rng.randrange(3) // 2])

        def stamp(at):
            return datetime.fromtimestamp(at, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

        history = []
        for boundary in [*range(start, end, 86400), end]:
            history.append([stamp(boundary), *[sum(row[i] for row in pace if row[0] < boundary) for i in (1, 2)], None])
        first_change = stamp(pace[0][0] + 1)
        counted = COUNTED | {
            "commit": rng.randbytes(20).hex(), "started_at": first_change, "read_at": history[-1][0], "days": 10,
            "changes": history[-1][1], "verified": history[-1][2], "verified_since": first_change, "stars": 3017,
            "last_7_days": {key: sum(row[i] for row in pace if row[0] >= end - 7 * 86400)
                            for i, key in enumerate(("changes", "verified"), 1)},
            "history": {"step": "day", "rows": history}, "pace": {"bucket_seconds": 900, "rows": pace}}
        source = REPO.with_name("paced.json")
        source.write_text(json.dumps(counted))
        out = REPO.with_name("paced")
        subprocess.run(["node", REPO / "site/build.mjs", out, source], env=ENV, check=True, stdout=subprocess.DEVNULL)
        page = (out / "index.html").read_text()
        self.assertEqual(re.findall(assets, page), files)
        self.assertLess(sum(len(gzip.compress((out / name).read_bytes())) for name in first), 32_000)
        # Both pages pin the same module. Its gaps must recover every original bucket.
        [(client, digest)] = re.findall(r'src="/(latest-numbers\.\w+\.mjs)" integrity="sha256-([^"]+)"', page)
        self.assertIn(f'src="/{client}" integrity="sha256-{digest}"', (out / "numbers.html").read_text())
        script = (out / client).read_bytes()
        self.assertEqual(base64.b64decode(digest), hashlib.sha256(script).digest())
        rows = json.loads(script.splitlines()[-1].removeprefix(b"boot(window,document,fetch,").removesuffix(b")"))
        self.assertEqual(rows["history"], history)
        times = itertools.accumulate(gap * 900 for gap, _, _ in rows["pace"])
        self.assertEqual([[at, a, v] for at, (_, a, v) in zip(times, rows["pace"])], pace)

    def test_the_app_has_the_same_letters_and_the_same_loop(self):
        fonts = dict(re.findall(r'font-family:"?([^";]+)[^\n]*base64,([^)]+)', (ROOT / "desktop/src/fonts.css").read_text()))
        self.assertEqual(base64.b64decode(fonts["Spool"]), (SITE / "spool.woff2").read_bytes(), "run brand/type.py")
        for name in fonts:
            self.assertIn(name, (ROOT / "desktop/public/fonts/NOTICE.txt").read_text())
        loop = (ROOT / "desktop/src/Loop.tsx").read_text()
        for path in re.findall(' d="(M242[^"]+)"', (ROOT / "brand/spool-wordmark.svg").read_text()):
            self.assertIn(path, loop)

    def test_the_film_has_every_tool_and_needs_nothing_else(self):
        tools = set(re.findall(r'<view id="([^"]+)"', (SITE / "logos.svg").read_text()))
        for name in ("story", "story-dark", "story-still", "story-still-dark"):
            text = (ROOT / f"docs/images/{name}.svg").read_text()
            ids = {part.get("id") for part in ElementTree.fromstring(text).iter()}
            self.assertLessEqual(tools, ids)
            self.assertLessEqual(set(re.findall(r'(?:href="|url\()#([^")]+)', text)), ids)
            self.assertNotIn("http", text.replace("http://www.w3.org/", ""))
            self.assertEqual("still" in name, "<animate" not in text)
            for part in ElementTree.fromstring(text).iter():
                if part.tag.rsplit("}", 1)[-1].startswith("animate"):
                    self.assertEqual((part.get("dur"), part.get("repeatCount")), ("21s", "indefinite"))
            self.assertIn(f'"{name}.svg"', (ROOT / "docs/images/readme-capture.md").read_text())

    def test_every_tool_on_the_loop_shows_whole(self):
        text = (ROOT / "docs/images/story-still.svg").read_text()
        spots = [tuple(map(float, spot)) for spot in re.findall(
            r'<g transform="translate\((\S+) (\S+)\)" opacity="1"><g transform="scale\((\S+)\)"', text)]
        self.assertEqual(len(spots), len(re.findall("<view id=", (SITE / "logos.svg").read_text())))
        for (x, y, size), (u, v, _) in itertools.combinations(spots, 2):
            self.assertGreater(math.hypot(x - u, y - v), 62 * size)


if __name__ == "__main__":
    unittest.main()
