"""The website keeps its promises: every link leads somewhere, nothing comes from
another server, and what it shows is what is really in this repository."""
import gzip
import itertools
import json
import math
import re
import unittest
from datetime import datetime
from html.parser import HTMLParser
from pathlib import Path
from xml.etree import ElementTree

import logos

ROOT = Path(__file__).resolve().parent.parent
SITE = ROOT / "site"
OURS = "https://spool.ashlr.ai"
CODE = "https://github.com/ashlrai/spool/blob/main/"


class Page(HTMLParser):
    def __init__(self, name):
        super().__init__()
        self.name, self.tags, self.text, self.times, self.open = name, [], [], [], None
        self.feed((SITE / name).read_text())
        self.ids = {a["id"] for _, a in self.tags if "id" in a}

    def handle_starttag(self, tag, attrs):
        self.tags.append((tag, dict(attrs)))
        self.open = tag, dict(attrs)

    def handle_data(self, data):
        self.text.append(data)
        if self.open and self.open[0] == "time":
            self.times.append((self.open[1]["datetime"], data))
        self.open = None


PAGES = [Page("index.html"), Page("404.html")]


class Site(unittest.TestCase):
    def leads_somewhere(self, link, ids=()):
        path, _, part = link.partition("#")
        if path.startswith(CODE):
            self.assertTrue((ROOT / path[len(CODE):]).is_file(), link)
        elif path in ("", "/"):
            self.assertTrue(not part or part in ids, link)
        elif path.startswith("/"):
            self.assertTrue((SITE / path[1:]).is_file(), link)
            if path == "/logos.svg":
                self.assertIn(f'<view id="{part}"', (SITE / "logos.svg").read_text())
        else:
            self.assertRegex(link, r"^https://[a-z0-9.-]+/")

    def test_every_link_leads_somewhere(self):
        for page in PAGES:
            for _, attrs in page.tags:
                for name in ("href", "src", "srcset"):
                    if name in attrs:
                        self.leads_somewhere(attrs[name].replace(OURS, "") or "/", page.ids)
                    if attrs.get("property") == "og:image":
                        self.leads_somewhere(attrs["content"].replace(OURS, ""))
        guide = (SITE / "llms.txt").read_text()
        for link in re.findall(r"https://[^\s)>\"'`]+", guide):
            self.leads_somewhere(link.rstrip(".,").replace(OURS, "") or "/", PAGES[0].ids)

    def test_nothing_comes_from_another_server(self):
        for page in PAGES:
            for tag, attrs in page.tags:
                for name in ("src", "srcset"):
                    self.assertTrue(attrs.get(name, "/").startswith("/"), attrs)
                if tag == "link" and attrs["rel"] != "canonical":
                    self.assertTrue(attrs["href"].startswith("/"), attrs)
                # The security policy blocks all three, so they would only seem to work.
                self.assertFalse(tag == "style" or tag == "script" and "src" not in attrs, page.name)
                self.assertFalse([a for a in attrs if a == "style" or a.startswith("on")], attrs)
        for target in re.findall(r"url\(([^)]*)\)", (SITE / "site.css").read_text()):
            self.assertRegex(target, r"^/[a-z0-9.]+$")
        policy = json.loads((SITE / "vercel.json").read_text())["headers"][0]["headers"][0]["value"]
        self.assertTrue(policy.startswith("default-src 'none'"))
        self.assertNotRegex(policy, "unsafe|https:|data:|\\*")

    def test_every_tool_has_its_own_mark(self):
        names = [a["data-mark"] for _, a in PAGES[0].tags if "data-mark" in a]
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual((SITE / "logos.svg").read_text(), logos.picture(), "run python3 brand/logos.py")
        thread = {a["data-mark"]: a.get("data-thread") for _, a in PAGES[0].tags if "data-mark" in a}
        self.assertEqual(thread["claude"], thread["claude-code"], "Claude is orange, as an agent and as a model")

    def test_the_night_says_the_times_it_draws(self):
        times = PAGES[0].times
        self.assertGreater(len(times), 50)
        for stamp, shown in times:
            self.assertEqual(datetime.fromisoformat(stamp).strftime("%I:%M").lstrip("0"), shown.split()[0])

    def test_the_words_are_plain(self):
        for name, text in [(p.name, "".join(p.text)) for p in PAGES] + [("llms.txt", (SITE / "llms.txt").read_text())]:
            self.assertEqual(re.findall("[\u2013\u2014\u00b7\u2192]", text), [], name)

    def test_the_readme_installs_it_the_same_way(self):
        code = re.findall(r"<code>(curl .*?)</code>", (SITE / "index.html").read_text(), re.S)
        self.assertEqual(len(code), 1)
        self.assertIn(code[0], (ROOT / "README.md").read_text())
        self.assertIn(code[0].replace("\n", "\n   "), (SITE / "llms.txt").read_text())
        for name in re.findall(re.escape(OURS) + r"/(install\.\w+)", (ROOT / "README.md").read_text()):
            self.assertTrue((SITE / name).is_file(), name)

    def test_it_loads_at_once(self):
        first = ["index.html", "site.css", "site.js", "logos.svg", "spool.woff2", "mark.svg"]
        size = sum(len(gzip.compress((SITE / name).read_bytes())) for name in first)
        self.assertLess(size, 64_000)

    def test_the_app_has_the_same_letters_and_the_same_loop(self):
        fonts = ROOT / "desktop/public/fonts"
        self.assertEqual((fonts / "spool.woff2").read_bytes(), (SITE / "spool.woff2").read_bytes(), "run brand/type.py")
        for font in fonts.glob("*.woff2"):
            self.assertIn(font.name, (fonts / "NOTICE.txt").read_text())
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
            self.assertIn(f"docs/images/{name}.svg", (ROOT / "README.md").read_text())

    def test_every_tool_on_the_loop_shows_whole(self):
        text = (ROOT / "docs/images/story-still.svg").read_text()
        spots = [tuple(map(float, spot)) for spot in re.findall(
            r'<g transform="translate\((\S+) (\S+)\)" opacity="1"><g transform="scale\((\S+)\)"', text)]
        self.assertEqual(len(spots), len(re.findall("<view id=", (SITE / "logos.svg").read_text())))
        for (x, y, size), (u, v, _) in itertools.combinations(spots, 2):
            self.assertGreater(math.hypot(x - u, y - v), 62 * size)


if __name__ == "__main__":
    unittest.main()
