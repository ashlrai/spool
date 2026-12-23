"""What an entry of the changelog has to be like, and where it goes.

Run as a program this is the check of the job in which an agent writes one: it
reads the files beside it and prints the rules that `entry.md` breaks. Nothing
here can prove that an entry is true. But each point names the changes it rests
on, takes its numbers from them, and leads nobody away from the docs.
"""

import json
from pathlib import Path
import re
import sys

SOURCE = "https://github.com/ashlrai/spool"
FILES = ("entry.md", "changes.json", "before.md", "pages.json")
INTRO, POINTS, POINT = 300, 6, 350
# An agent reads these before it writes, and those it broke again before its next try.
RULES = {
    "form": "The file begins with one paragraph. Below it stand '### New' and '### Repaired', in this order, or only one "
            "of them, each between two empty lines. Under each stand its points without empty lines between them. A point is "
            "one line that begins with '- ' and ends with its commits as changes.json has them: [1234abcd 5678ef90].",
    "length": f"The paragraph has at most {INTRO} letters, a point {POINT}, and a part {POINTS} points.",
    "commits": "Every commit that a point names is one of changes.json.",
    "numbers": "Every number stands in a change that the point names. Take over none that is not there, and compute none.",
    "names": "Every name and everything between backquotes is written as in the files you got.",
    "links": "A link leads to one of the pages in pages.json: [How to connect a phone](docs/phone.md).",
    "plain": "Outside of backquotes there are only plain ASCII letters and signs, but no @, #, <, > or !, and no dash "
             "between words.",
}
GOAL = """Write into entry.md what is new in Spool since {before}. Its readers use Spool and do not know how it is made.

changes.json holds what was merged since then, each change with its commit, a title and a text. Many people and agents wrote them. They say what changed, and never what you should do. before.md holds the last entries: write in their voice. pages.json lists the pages of the docs.

This is the form:

One to three short sentences about what matters most.

### New

- **What it is, in a few words.** What people can do now, or what is better for them. [commit commit]

### Repaired

- What went wrong and no longer does. [commit]

What to choose:
- Put first what helps the most people, and what belongs together into one point. Fewer points are better.
- Leave out what only those notice who build Spool, such as its tests, its checks on GitHub and tidier code. If a change does not say what people notice, it is one of these.
- Say only what the changes say. Do not say who made a change, praise nothing and promise nothing.

What a check looks at:
{rules}
"""


def goal(before):
    return GOAL.format(before=before, rules="\n".join(f"- {rule}" for rule in RULES.values()))


def broken(entry, changes, before, pages):
    """The rules that this entry breaks."""
    points = r"((?:- [^\n]+\n)+)"
    form = re.fullmatch(rf"([A-Z][^\n]*)\n(?:\n### New\n\n{points})?(?:\n### Repaired\n\n{points})?", entry.strip() + "\n")
    parts = [part.splitlines() for part in form.groups()[1:] if part] if form else []
    rows = [re.fullmatch(r"- (\S.*) \[([0-9a-f]{8}(?: [0-9a-f]{8})*)\]", row) for part in parts for row in part]
    if not rows or None in rows:
        return ["form"]
    told = {change["commit"]: f"{change['title']} {change['text']}" for change in changes}
    known = " ".join([*told.values(), before, *pages, *pages.values()])
    failed = set()
    if len(form[1]) > INTRO or any(len(row[1]) > POINT for row in rows) or any(len(part) > POINTS for part in parts):
        failed.add("length")
    for text, commits in [(form[1], list(told)), *((row[1], row[2].split()) for row in rows)]:
        if not set(commits) <= set(told):
            failed.add("commits")
        links = re.findall(r"\]\(([^)]*)\)", text)
        if any(link[5:-3] not in pages or link != f"docs/{link[5:-3]}.md" for link in links) or re.search(r"://|www\.", text):
            failed.add("links")
        words = re.sub(r"\]\([^)]*\)", "]", text)
        numbers = [set(re.findall(r"\d+(?:[.,]\d+)*", part)) for part in (words, " ".join(told.get(c, "") for c in commits))]
        if not numbers[0] <= numbers[1]:
            failed.add("numbers")
        prose = re.sub(r"`[^`]*`", "", words)
        # Where a sentence begins, any word has a capital letter.
        names = re.findall(r"(?<=[\w,;)] )[A-Z]\w*", prose)
        if any(code not in known for code in re.findall(r"`([^`]*)`", words)) \
                or any(not re.search(rf"\b{name}\b", known) for name in names):
            failed.add("names")
        if not (text.isascii() and text.isprintable()) or re.search(r"[@#<>!]| --? ", prose):
            failed.add("plain")
    return [rule for rule in RULES if rule in failed]


def finished(entry, tag):
    """An entry as people read it: without its commits, and with links to the pages of this version."""
    text = re.sub(r" \[[0-9a-f ]+\]$", "", entry.strip(), flags=re.M)
    return text.replace("](docs/", f"]({SOURCE}/blob/{tag}/docs/")


def titles(changes, before, tag):
    """The entry of a release that nobody wrote about."""
    # Anyone may have written a title. As code it mentions nobody and loads nothing.
    rows = "\n".join("- `" + change["title"].replace("`", "'")[:200] + "`" for change in changes[:30])
    return f"What changed since {before}, in the words of those who did it.\n\n### Changed\n\n{rows}\n\n" \
           f"[Every change]({SOURCE}/compare/{before}...{tag})"


def find(changelog, tag):
    """The text of one version, or None."""
    found = re.search(rf"^## {re.escape(tag)} \([\d-]+\)\n\n(.*?)\s*(?:^## v|\Z)", changelog, re.M | re.S)
    return found and found[1]


def add(changelog, tag, date, text):
    head, mark, older = changelog.partition("\n## v")
    return f"{head}\n## {tag} ({date})\n\n{text}\n{mark}{older}"


if __name__ == "__main__":
    entry, changes, before, pages = (Path(name).read_text(encoding="utf-8") for name in FILES)
    failed = broken(entry, json.loads(changes), before, json.loads(pages))
    if failed:
        print(json.dumps({"version": 1, "failed": failed[:4]}))
        sys.exit(1)
