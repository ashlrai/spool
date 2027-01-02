"""Load what a project in Python needs for its check, because the check has no network.

It reads the files in which the project names its needs, and calls pip with them. Nothing of the
project runs, and nothing of a package: only finished ones are taken, and only from PyPI. The first
argument is the folder for the packages. What follows is needed as well.
"""

import configparser
import importlib.util
import os
from pathlib import Path
import re
import sys

TESTS = re.compile(r"(?:.*-)?(?:dev|develop|development|tests?|testing)(?:-.*)?")
# A name, its extras, its versions and when it counts.
ONE = re.compile(r"([a-z0-9][\w.-]*)\s*(?:\[([^\]]*)\])?\s*([(<>=!~][^@;/\\:]*)?(;[^@]*)?", re.I)


class Elsewhere(Exception):
    """PyPI does not have all of it."""


def plain(name):
    return re.sub(r"[-_.]+", "-", name.strip()).lower()


def toml(text):
    try:
        import tomllib
    except ImportError:
        # Python has none before 3.11, and pip brings its own.
        from pip._vendor import tomli as tomllib
    return tomllib.loads(text)


def lines(file):
    """Those of a file with requirements, without what only pip reads."""
    text = file.read_text(encoding="utf-8").replace("\\\n", " ")
    for line in text.splitlines():
        line = re.split(r"(?:^|\s)#|\s--hash", line)[0].strip()
        # The files that it names are read anyway, and the project itself is there.
        if line and not re.fullmatch(r"(?:-r|-c|--requirement|--constraint)\b.*|--require-hashes|-e\s*\.(?:\[.*\])?", line):
            yield line


def tell(to, name, version):
    """Let the project ask Python for its own version, as if it were installed."""
    if re.fullmatch(r"[\w.-]+", name):
        version = version if re.fullmatch(r"\d[\w.+!-]*", version) else "0"
        about = to / f"{plain(name).replace('-', '_')}-{version}.dist-info"
        about.mkdir(parents=True)
        text = f"Metadata-Version: 2.1\nName: {name}\nVersion: {version}\n"
        (about / "METADATA").write_text(text, encoding="utf-8")


def needs(root, to):
    """What the project and its tests need, as pip wants to hear it."""

    def read(name):
        file = root / name
        return file.read_text(encoding="utf-8") if file.is_file() else ""

    project = toml(read("pyproject.toml"))
    groups = {plain(name): group for name, group in project.get("dependency-groups", {}).items()}
    project = project.get("project", {})
    extras = project.get("optional-dependencies", {})
    usual = project.get("dependencies")
    older = configparser.ConfigParser(interpolation=None, strict=False)
    older.read_string(read("setup.cfg"))
    usually = older.get("options", "install_requires", fallback="file:")
    # It can also name a file with them.
    if usual is None and not usually.startswith("file:"):
        usual = usually.splitlines()
    if not extras and older.has_section("options.extras_require"):
        extras = {name: text.splitlines() for name, text in older.items("options.extras_require")}
    extras = {plain(name): extra for name, extra in extras.items()}
    name, version = (
        str(project.get(word) or older.get("metadata", word, fallback="")) for word in ("name", "version")
    )
    tell(to, name, version)
    own, found, seen = plain(name), {}, set()

    def take(wanted, name):
        if (id(wanted), name) in seen:
            return
        seen.add((id(wanted), name))
        for line in wanted.get(name, []):
            if isinstance(line, dict):
                take(groups, plain(line.get("include-group", "")))
                continue
            line = line.strip()
            one = ONE.fullmatch(line)
            if line and not one:
                raise Elsewhere(line)
            if one and plain(one[1]) == own:
                for extra in (one[2] or "").split(","):
                    take(extras, plain(extra))
            elif one:
                found[line] = None

    files = {}
    for file in sorted([*root.glob("*requirements*.txt"), *root.glob("requirements/*.txt")]):
        name = plain(file.stem)
        if TESTS.fullmatch(name) or usual is None and name in ("requirements", "base", "main"):
            files[file] = lines(file)
    for wanted in ({"": usual or []}, extras, groups, files):
        for name in list(wanted):
            if wanted is files or not name or TESTS.fullmatch(name):
                take(wanted, name)
    return list(found)


def main():
    to, *more = sys.argv[1:]
    try:
        wanted = needs(Path.cwd(), Path(to))
    except (Elsewhere, ValueError, configparser.Error) as error:
        sys.exit(f"these needs cannot be loaded: {error}")
    if not wanted and all(importlib.util.find_spec(name) for name in more):
        return
    run = [sys.executable, "-I", "-m", "pip", "install", "--target", to, "--only-binary=:all:"]
    run += ["--index-url=https://pypi.org/simple", "--no-input", "--no-cache-dir", "--quiet"]
    os.execv(sys.executable, [*run, "--disable-pip-version-check", *wanted, *more])


if __name__ == "__main__":
    main()
