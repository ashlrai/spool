#!/usr/bin/env python3
"""No agent, account or model is called free. A subscription is paid for, and a model on
your own computer takes disk, memory, power and time. Only what a maker itself lists as
free is. An agent without work has room, or has nothing to do.
"""
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parent.parent
TEXTS = """*.md docs/*.md desktop/*.md site/*.md site/*.html site/*.txt site/build.mjs skills/**/*.md
    src/**/*.rs src/remote/page/*.* tests/*.rs adapters/*.py adapters/*.json desktop/src/**/*.ts* desktop/tests/*.ts
    desktop/src-tauri/src/**/*.rs""".split()
WHO = (r"(?:agents?|models?|workers?|accounts?|plans?|subscriptions?|computers?|who(?:ever)?|claude|codex|grok|qwen"
       r"|gemini|antigravity|devin|glm|gpt\S*|opus|sonnet|haiku|fable|swe\S*|ollama)")
WRONG = re.compile(
    rf"\b{WHO}\b(?: [\w,’-]+){{0,5}}? (?:is|are|be|was|were|runs?|works?)(?: \w+)? (?:for )?free\b(?! (?:of|slots?|space))"
    rf"|, which is free\b|\bfree (?:(?!the|an?|its|your)\w+ )?{WHO}\b(?! reset)|\bthe free one\b"
    rf"|\b{WHO}\b(?: (?!and\b)[\w,’-]+){{0,5}}? costs?(?: you)? (?:nothing|no money)\b", re.I)
# A maker lists these models as free. That is its price, and Spool asks again before each prompt.
LISTED = re.compile(r"free on (?:some|your) plans?|still free|as free\b|free variants?|\bfree in devin", re.I)

# Its cases are published with a hash, so their words stay as they are.
PINNED = "src/community/cases.rs"


def plain(text):
    """One line, without marks of comments, quotes and emphasis."""
    text = re.sub(r"\n\s*\n", " . ", text)
    return re.sub(r"\s+", " ", re.sub(r"^\s*(?://[/!]?|#+|\*|>)|[*`'\"]", " ", text, flags=re.M))


def wrong(text):
    return [found[0] for found in WRONG.finditer(LISTED.sub("listed", plain(text)))]


for text in ("**Grok** and **Qwen** are free, so let them", "sooner than grok, which is free: 4 of 5", "waits for a free agent",
             "A model on your own computer\n/// costs nothing here", "whoever suits it and is free.", "before the free one"):
    assert wrong(text), text
for text in ("no free slots in own", "a free Claude reset", "Spool is free and open source", "keep the disk of the computer free",
             "`swe-high`, which is free on some plans", "An agent that has room", "less than 2 GiB is free"):
    assert not wrong(text), text

bad = [f"{path.relative_to(ROOT)}: {found}" for form in TEXTS for path in sorted(ROOT.glob(form))
       if path != ROOT / PINNED
       for found in wrong(path.read_text(encoding="utf-8"))]
if bad:
    sys.exit("\n".join([*bad, "An agent has room, or nothing to do. What it costs is a plan, money, or your computer."]))
