#!/usr/bin/env python3
"""The documentation keeps its word. Each link leads to a file and a heading that
exist, also those that the program prints, each command is one that the program
accepts, and the index of `docs/` lists every page.
"""
from functools import lru_cache
import json
from pathlib import Path
import re
import runpy
import shlex
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent
SPOOL = str(Path(sys.argv[1]).resolve())
OURS = "https://github.com/ashlrai/spool/blob/main/"


def prose(text):
    """Without blocks of code and comments."""
    return re.sub(r"```.*?```|<!--.*?-->", "", text, flags=re.S)


@lru_cache(None)
def headings(page):
    """By the names that GitHub gives them."""
    if page.suffix == ".svg":
        return set(re.findall(r'<view id="([^"]+)"', page.read_text(encoding="utf-8")))
    titles = re.findall(r"^#+ (.*)", prose(page.read_text(encoding="utf-8")), re.M)
    plain = [re.sub(r"\]\(\S*\)", "", title).lower() for title in titles]
    return {re.sub(r"[^\w -]", "", title).strip().replace(" ", "-") for title in plain}


def links(page, text):
    for found in re.findall(r"""\]\(([^)\s]+)\)|(?:src|srcset|href)="([^"]+)"|(https://[^\s)>"'`]+)""", prose(text)):
        link = "".join(found)
        path, _, part = link.partition("#")
        if path.startswith(OURS):
            to = ROOT / path[len(OURS):].rstrip(".,")
        elif ":" in path:
            continue
        else:
            to = page.parent / path if path else page
        if not to.exists():
            yield f"{link} leads nowhere, or checks.json does not list its file for this check"
        elif part and part not in headings(to):
            yield f"{link} has no such heading"


def commands(page, text):
    """The lines of shell blocks, and what a sentence puts in backquotes."""
    lines = "\n".join(re.findall(r"```sh\n(.*?)```", text, re.S)).replace("\\\n", " ").splitlines()
    lines += [code.replace("\n", " ") for code in re.findall(r"`([^`]+)`", prose(text))]
    if page.suffix == ".txt":
        lines += re.findall(r"^   (.*)", text, re.M)
    for line in lines:
        if not re.search(r"spool |\.py ", line):
            continue
        words = shlex.shlex(line, posix=True, punctuation_chars=True)
        words.whitespace_split = True
        one = []
        for word in [*words, ";"]:
            if set(word) <= set("();<>|&"):
                if one:
                    yield one
                one = []
            elif word != "$@" and (one or not re.match(r"\w+=", word)):
                one.append(word)


@lru_cache(None)
def refusal(room, *words):
    """What the program itself says. A last `--help` makes it read the words and do nothing."""
    words = words[:words.index("--")] if "--" in words else words
    done = subprocess.run([SPOOL, *words, "--help"], cwd=room, env={"HOME": room}, stdin=subprocess.DEVNULL,
                          capture_output=True, encoding="utf-8", timeout=60)
    # A sentence may name an option without its value, or write VALUE for it.
    if done.returncode and not re.search("a value is required|invalid value '[A-Z_]+'", done.stderr):
        return f"spool {' '.join(words)}: {done.stderr.partition(chr(10))[0]}"


def script(words):
    """A Python script is there and names the options it is given."""
    name = next(word for word in words if word.endswith(".py"))
    # `spool init` copies some from `adapters/`, which sorts first.
    base = Path(name).name
    others = sorted([*ROOT.glob(f"*/{base}"), *ROOT.glob(f"*/*/{base}")])
    file = next((path for path in [ROOT / name, *others] if path.is_file()), None)
    if not file:
        return f"no script {name}"
    source = file.read_text(encoding="utf-8")
    unknown = [w for w in words if w.startswith("--") and w != "--help" and f'"{w}"' not in source]
    return f"{name} has no {unknown[0]}" if unknown else None


def persistent_row(row, page):
    """The roster/setup must match the catalog. A contribution can be recorded
    separately from a tried integration, but only as an explicit Spool receipt."""
    name = f"| [{row['name']}]("
    lines = [line for line in page.splitlines() if line.startswith(name)]
    prefix = f"{name}{row['docs']}) | {row['needs']} | "
    if len(lines) != 1 or not lines[0].startswith(prefix) or not lines[0].endswith(" |"):
        return False
    receipt = lines[0][len(prefix):-2]
    tried = row.get("tried", "")
    if tried:
        return receipt == f"[{tried}](https://github.com/ashlrai/spool/pull/{tried[1:]})"
    # An empty cell is valid when no receipt is recorded. The two explicit
    # forms preserve the attribution rather than claiming an integration ran.
    return not receipt or bool(re.fullmatch(
        r"\[#([1-9]\d*)\]\(https://github\.com/ashlrai/spool/pull/\1\)|"
        r"\[Attributed merge ([0-9a-f]{7})\]\(https://github\.com/ashlrai/spool/commit/\2[0-9a-f]{33}\)", receipt))


def check_persistent_rows():
    row = {"name": "Agent", "docs": "https://example.com/", "needs": "Connect it"}
    prefix = "| [Agent](https://example.com/) | Connect it | "
    link = "[#42](https://github.com/ashlrai/spool/pull/42)"
    merge = "[Attributed merge abcdef0](https://github.com/ashlrai/spool/commit/abcdef0" + "1" * 33 + ")"
    line = lambda receipt: prefix + receipt + " |"
    assert all(persistent_row(row, line(receipt)) for receipt in ("", link, merge))
    tried = row | {"tried": "#42"}
    assert persistent_row(tried, line(link))
    assert all(not persistent_row(tried, line(receipt)) for receipt in ("", merge, link.replace("42", "43")))
    for bad in (line(link.replace("ashlrai/spool", "someone/else")), line(link.replace("#42", "#43")),
                line(merge.replace("abcdef0]", "1234567]")), line(merge.replace("1" * 33, "1" * 32)),
                line("text " + link), line(link + " " + merge), line(link).replace("Connect it", "Changed setup"),
                line(link).replace("https://example.com/", "https://example.net/"), line(link) + "\n" + line(""), ""):
        assert not persistent_row(row, bad), bad


def check_claims_are_read():
    """An issue can be taken in its own text, so reading only the comments is not enough."""
    rules = (ROOT / "AGENTS.md").read_text(encoding="utf-8")
    step = " ".join(rules.partition("## Take a job")[2].partition("2. Branch")[0].split())
    assert "Read its text and its comments first" in step, "AGENTS.md: say where a claim can stand"


def plugin_errors(root):
    """Keep the portable manifest and its one existing skill discoverable."""
    try:
        manifest = json.loads((root / "plugin.json").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return ["plugin.json: missing or invalid JSON"]
    # Agent Plugins 1.0 only requires schema and name. This package opts into
    # no extension, hooks, MCP server, or release-version coupling.
    expected = {"$schema": "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json",
                "name": "spool", "homepage": "https://spoolsf.com",
                "repository": "https://github.com/ashlrai/spool", "license": "MIT"}
    if (not isinstance(manifest, dict) or manifest.keys() != expected.keys() | {"description"}
            or any(manifest[key] != value for key, value in expected.items())
            or not isinstance(manifest["description"], str) or not manifest["description"].strip()):
        return ["plugin.json: expected the skills-only Agent Plugins 1.0 manifest"]
    skill = root / "skills" / manifest["name"] / "SKILL.md"
    if not skill.is_file() or not skill.resolve().is_relative_to(root.resolve()):
        return ["plugin.json: skills/spool/SKILL.md is missing from the package"]
    header = re.match(r"^---\s*\n(.*?)\n---\s*\n", skill.read_text(encoding="utf-8"), re.S)
    if (not header or not re.search(r"^name: spool$", header[1], re.M)
            or not re.search(r"^description: \S", header[1], re.M)):
        return ["skills/spool/SKILL.md: expected the matching skill name and description"]
    if any((root / name).exists() for name in ("hooks.json", "mcp.json")):
        return ["plugin.json: the package should contain only its skill"]
    return []


def shown_files(room):
    """What a page shows for a file is what the program takes."""
    page = (ROOT / "docs/scripts.md").read_text(encoding="utf-8")
    shown = dict(re.findall(r"^cat > (\S+) <<'JSON'\n(.*?)^JSON$", page, re.M | re.S))
    home, pack = Path(room, "spool-home"), Path(room, "pack")
    for folder in (home, pack):
        folder.mkdir()
    for name, text in shown.items():
        (home / name).write_text(text, encoding="utf-8")
    for repository in json.loads(shown["change.json"])["repositories"]:
        folder = str(home / repository["path"])
        git = ["git", "-c", "user.name=T", "-c", "user.email=t@example.com", "-C", folder]
        subprocess.run(["git", "init", "-q", "-b", "main", folder], check=True)
        subprocess.run([*git, "commit", "-q", "--allow-empty", "-m", "first"], check=True)
    manifest = next(text for text in re.findall(r"```json\n(.*?)```", page, re.S) if '"missions"' in text)
    (pack / "pack.json").write_text(manifest, encoding="utf-8")
    for one in json.loads(manifest)["missions"]:
        (pack / one["mission"]).write_text("{}", encoding="utf-8")
        for name in one["checks"]:
            (pack / name).touch()
    for reader, given in (("repo_groups.py", "change.json"), ("template_packs.py", "../pack")):
        done = subprocess.run([sys.executable, "-B", str(ROOT / "adapters" / reader), given], cwd=home,
                              capture_output=True, encoding="utf-8", timeout=60)
        if done.returncode:
            yield f"docs/scripts.md: {given}: {done.stdout or done.stderr}"
    remote = runpy.run_path(str(ROOT / "adapters/remote_factories.py"))
    for one in remote["entries_of"](json.loads(shown["remote-factories.json"])["factories"]):
        if "refused" in one:
            yield f"docs/scripts.md: remote-factories.json: {one['refused']}"


def main(room):
    pages = [p for depth in ("*.md", "*/*.md", "*/*/*.md", "site/llms.txt") for p in sorted(ROOT.glob(depth))]
    wrong, count = plugin_errors(ROOT), 0
    for page in pages:
        text = page.read_text(encoding="utf-8")
        found = list(links(page, text))
        # An old version can name a command that is gone by now.
        for words in commands(page, text) if page.name != "CHANGELOG.md" else ():
            if words[0].split("/")[-1] == "spool" and words[1:]:
                found.append(refusal(room, *words[1:]))
            elif words[0] == "python3" and any(word.endswith(".py") for word in words):
                found.append(script(words))
            else:
                continue
            count += 1
        wrong += [f"{page.relative_to(ROOT)}: {what}" for what in dict.fromkeys(found) if what]
    # What the program says leads people to these pages, too.
    for file in [*ROOT.glob("src/**/*.rs"), *ROOT.glob("adapters/*/*.mjs")]:
        named = " ".join(re.findall(OURS + r"[\w/.#-]+", file.read_text(encoding="utf-8")))
        wrong += [f"{file.relative_to(ROOT)}: {what}" for what in links(file, named)]
    # The program and the website take the pages from the folder and this index, so this is
    # the only place that knows when one is missing.
    index = prose((ROOT / "docs/README.md").read_text(encoding="utf-8"))
    for page in sorted((ROOT / "docs").glob("*.md")):
        if page.name != "README.md" and f"({page.name}" not in index:
            title = page.read_text(encoding="utf-8").partition("\n")[0].strip("# ")
            wrong.append(f"docs/README.md: add this to the row where it fits: · [{title}]({page.name})")
    told = {name: (ROOT / name).read_text(encoding="utf-8") for name in ("docs/providers.md", "docs/persistent-agents.md")}
    for row in json.loads((ROOT / "adapters/agents.json").read_text(encoding="utf-8")):
        tried, page = row.get("tried", ""), "docs/providers.md"
        line = f"| [{row['name']}]({row.get('docs')}) | `{row['id']}` | {tried and 'Yes, ' + tried} |"
        if row.get("kind") == "persistent":
            page = "docs/persistent-agents.md"
            line = f"| [{row['name']}]({row['docs']}) | {row['needs']} |"
            if not persistent_row(row, told[page]):
                wrong.append(f"{page}: expected one exact agent/setup row and an eligible contribution receipt: {line}")
        elif "docs" in row and line not in told[page]:
            wrong.append(f"{page}: add this to the table of agents: {line}")
    for row in json.loads((ROOT / "adapters/workbenches.json").read_text(encoding="utf-8")):
        line = f"| [{row['name']}]({row['docs']}) | `{row['folder']}` |"
        if line not in told["docs/providers.md"]:
            wrong.append(f"docs/providers.md: add this to the table of apps: {line}")
    wrong += shown_files(room)
    winget = (ROOT / "docs/winget.md").read_text(encoding="utf-8")
    if "not qualified" not in winget:
        wrong.append("docs/winget.md: say that the Windows installer is not qualified")
    print(*wrong, f"{len(pages)} pages, {count} commands, {len(wrong)} wrong", sep="\n")
    return bool(wrong) or not count


if __name__ == "__main__":
    check_persistent_rows()
    check_claims_are_read()
    with tempfile.TemporaryDirectory() as room:
        sys.exit(main(room))
