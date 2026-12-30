"""What GitHub may run for a pull request. Anybody can open one, so nothing it starts may hold a key or change
the project. A line that this file cannot read counts as a fault."""

import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
import zipfile

FOLDER = Path(__file__).resolve().parents[1] / ".github/workflows"
# What starts a workflow here. `pull_request_target`, `workflow_run` and comments run with the rights of `main`,
# also for a stranger. Whoever adds another event finds out first who can cause it and what it hands over.
EVENTS = {"push", "pull_request", "merge_group", "schedule", "workflow_dispatch", "release"}
# The one job that writes in a run of a pull request: it says there what failed. GitHub hands even this job only
# read access when the request comes from a fork.
MAY_WRITE = {("ci.yml", "verified"): {"issues", "pull-requests"}}


def lines_of(text):
    """Every line without its remark."""
    lines = (re.sub(r"(^|\s)#.*", "", line).rstrip() for line in text.splitlines())
    return [line for line in lines if line]


def depth(line):
    return len(line) - len(line.lstrip(" "))


def below(lines, at):
    """The lines that belong to this one."""
    rows = []
    for line in lines[at + 1:]:
        if depth(line) <= depth(lines[at]):
            break
        rows.append(line)
    return rows


def events(lines, at):
    """The names of all that starts it, or None."""
    value = lines[at].partition(":")[2].strip()
    if value:
        names = [name.strip() for name in re.sub(r"^\[(.*)\]$", r"\1", value).split(",")]
    else:
        rows = below(lines, at)
        first = min(map(depth, rows), default=0)
        found = [re.fullmatch(r" *(?:(\w+):.*|- (\w+))", row) for row in rows if depth(row) == first]
        names = [match and (match[1] or match[2]) for match in found]
    return names if names and all(name and re.fullmatch(r"\w+", name) for name in names) else None


def paths(lines, event):
    """The files for which this event starts the workflow, or None for every change."""
    at = next(at for at, line in enumerate(lines) if line.strip() == f"{event}:" and depth(line) == 2)
    found = [re.fullmatch(r" +paths: \[(.+)\]", row) for row in below(lines, at)]
    named = [match[1].split(", ") for match in found if match]
    return named[0] if named else None


def writes(lines, at):
    """What this block lets a run change, or None."""
    value = lines[at].partition(":")[2].strip()
    if value:
        return {"{}": set(), "read-all": set()}.get(value)
    rows = [re.fullmatch(r" +([\w-]+): (read|write|none)", row) for row in below(lines, at)]
    return {row[1] for row in rows if row[2] == "write"} if rows and all(rows) else None


def look(text, may_write=None):
    """All that is wrong with a workflow, and what each of its jobs may change in a run of a pull request."""
    lines, wrong, found = lines_of(text), [], {}
    tops = {}
    for at, line in enumerate(lines):
        if depth(line) == 0:
            name = re.match(r"([\w-]+):(?=\s|$)", line)
            if not name or name[1] in tops:
                wrong.append(f"cannot be read: {line}")
            else:
                tops[name[1]] = at
    # Other ways to write the same name.
    wrong += [f"cannot be read: {line.strip()}" for line in text.splitlines()
              if re.search(r"\t|<<:|\\[uUx]", line) or line.endswith("\\") and line.count('"') % 2]
    names = events(lines, tops["on"]) if "on" in tops else None
    if names is None:
        return [*wrong, "nobody can tell what starts it"], found
    wrong += [f"`{name}` starts it" for name in names if name not in EVENTS]
    if "permissions" not in tops:
        wrong.append("it does not say what it may do, so the settings of the project decide")
    if "pull_request" not in names:
        return wrong, found

    # GitHub fills in a remark within a script too, and it takes `SECRETS` for the same.
    wrong += [f"a pull request gets a key: {line.strip()}" for line in text.splitlines()
              if re.search(r"\bsecrets\b|\benvironment:", line, re.I)]
    jobs = below(lines, tops["jobs"]) if "jobs" in tops else []
    # A job under another name than its own would hide what it may do.
    wrong += [f"cannot be read: {line.strip()}" for line in jobs
              if depth(line) < 4 and not re.fullmatch(r"  [\w-]+:", line)]
    job = ""
    for at, line in enumerate(lines):
        if at > tops.get("jobs", len(lines)) and depth(line) == 2:
            job = line.strip(" :")
        if not re.search(r"\bpermissions\b", line, re.I):
            continue
        change = writes(lines, at) if re.match(r"(?:    )?permissions:", line) else None
        if change is None:
            wrong.append(f"cannot be read: {line.strip()}")
        elif change:
            found.setdefault(job, set()).update(change)
    for job, change in found.items():
        for name in sorted(change - (may_write or {}).get(job, set())):
            wrong.append(f"a pull request may change `{name}` in {f'the job `{job}`' if job else 'every job'}")
    return wrong, found


SAFE = """name: Try
on:
  pull_request:
    branches: [main]
permissions:
  contents: read
jobs:
  try:
    runs-on: ubuntu-latest
    steps:
      - run: echo yes  # nothing else
"""


class WorkflowTests(unittest.TestCase):
    def test_install_receipts_keep_their_system_folder_for_every_artifact_count(self):
        import newcomer

        text = (FOLDER / "install.yml").read_text(encoding="utf-8")
        script, = re.findall(r'(?m)^        run: [^\n]+ -c "([^"\n]+)"$', text)
        self.assertIn("NEWCOMER_SYSTEM: ${{ matrix.system }}", text)
        self.assertIn("path: receipts/", text)
        self.assertIn("merge-multiple: true", text)
        self.assertIn("digest-mismatch: error", text)
        self.assertLess(text.index("mkdir -p results"), text.index("uses: actions/download-artifact"))
        systems = list(newcomer.SYSTEMS)
        with tempfile.TemporaryDirectory() as room:
            root = Path(room)
            archives = []
            for i, system in enumerate(systems):
                job = root / str(i)
                job.mkdir()
                receipt = {"system": system, "failed": {}}
                (job / "result.json").write_text(json.dumps(receipt), encoding="utf-8")
                subprocess.run([sys.executable, "-c", script], cwd=job, check=True,
                               env={**os.environ, "NEWCOMER_SYSTEM": system})
                files = list((job / "receipts").rglob("result.json"))
                self.assertEqual([f.relative_to(job / "receipts").as_posix() for f in files],
                                 [f"{system}/result.json"])
                archive = root / f"{i}.zip"
                with zipfile.ZipFile(archive, "w") as out:
                    out.write(files[0], f"{system}/result.json")
                archives.append(archive)

            for count in (0, 1, 2, len(systems)):
                result = root / f"merged-{count}"
                result.mkdir()
                for archive in archives[:count]:
                    with zipfile.ZipFile(archive) as source:
                        source.extractall(result)
                rows = list(newcomer.received(result))
                self.assertEqual({row["system"] for row in rows}, set(systems[:count]))
                self.assertEqual(set(newcomer.trouble(rows)), set(systems[count:]))

            missing = root / "missing"
            missing.mkdir()
            subprocess.run([sys.executable, "-c", script], cwd=missing, check=True,
                           env={**os.environ, "NEWCOMER_SYSTEM": systems[0]})
            self.assertFalse((missing / "receipts").exists())
            result = root / "merged-1"
            row = result / systems[0] / "result.json"
            failure = {"demo": "failed"}
            row.write_text(json.dumps({"system": systems[0], "failed": failure}), encoding="utf-8")
            self.assertEqual(newcomer.trouble(newcomer.received(result))[systems[0]], failure)
            for content in (json.dumps({"system": systems[1], "failed": {}}), "{invalid"):
                row.write_text(content, encoding="utf-8")
                self.assertEqual(newcomer.trouble(newcomer.received(result))[systems[0]], {"result": ""})

    def test_first_shard_saves_build_dependencies_on_main(self):
        text = (FOLDER / "ci.yml").read_text(encoding="utf-8")
        steps = text.split("\n      - ")
        save, = [s for s in steps if "uses: actions/cache/save@" in s and "/checks/built" in s]
        main = "if: github.event_name == 'push' && github.ref == 'refs/heads/main' && "
        self.assertEqual(save.splitlines()[0], main + "startsWith(matrix.part, '1/')")
        self.assertIn("-${{ github.sha }}", save)
        clean, = [s for s in steps[:steps.index(save)] if "cargo clean" in s]
        self.assertEqual(clean.splitlines()[0], main + "matrix.name == 'Linux 1'")
        self.assertIn('cargo clean --frozen --package ashlr-spool --target x86_64-pc-windows-gnu '
                      '--target-dir "$RUNNER_TEMP/checks/built/windows"', clean)

    def test_no_pull_request_starts_a_run_with_a_key_or_a_right_to_change_something(self):
        files = sorted(FOLDER.iterdir())
        self.assertIn("ci.yml", [path.name for path in files])
        wrote = {}
        for path in files:
            with self.subTest(path.name):
                allowed = {job: names for (file, job), names in MAY_WRITE.items() if file == path.name}
                wrong, found = look(path.read_text(encoding="utf-8"), allowed)
                self.assertEqual(wrong, [])
                wrote.update({(path.name, job): names for job, names in found.items()})
        # What no job needs any more is not allowed any more.
        self.assertEqual(wrote, MAY_WRITE)

    def test_only_verify_starts_for_every_change(self):
        """Each place that another workflow takes makes all requests wait longer for theirs."""
        root, started = FOLDER.parents[1], {}
        for path in sorted(FOLDER.iterdir()):
            lines = lines_of(path.read_text(encoding="utf-8"))
            names = events(lines, next(at for at, line in enumerate(lines) if line.startswith("on:")))
            for event in {"push", "pull_request"}.intersection(names):
                started.setdefault(path.name, {})[event] = paths(lines, event)
        self.assertEqual(started.pop("ci.yml"), {"push": None, "pull_request": None})
        own = {"homebrew.yml": ["Formula/**"], "example.yml": ["action.yml", "action/**", "examples/checks/**"]}
        for name, files in own.items():
            files = [*files, f".github/workflows/{name}"]
            self.assertEqual(started.pop(name), {"push": files, "pull_request": files})
            # What changes outside of this project is found within a day.
            self.assertIn("\n  schedule:\n", (FOLDER / name).read_text(encoding="utf-8"))
        for name, found in started.items():
            for event, files in found.items():
                with self.subTest(name, event=event):
                    self.assertIn(f".github/workflows/{name}", files or [])
        self.assertTrue((root / "Formula/spool.rb").is_file())

    def test_manual_numbers_binds_dispatch_to_the_green_commit(self):
        text = (FOLDER / "numbers.yml").read_text(encoding="utf-8")
        lines = lines_of(text)
        self.assertEqual(look(text), ([], {}))
        self.assertEqual(events(lines, lines.index("on:")), ["schedule", "workflow_dispatch", "push"])
        self.assertIn("concurrency: numbers", lines)
        self.assertIn("permissions: {}", lines)
        self.assertEqual(text.count("contents: write"), 1)
        self.assertNotIn("actions: write", text)
        for name in ("expected_sha", "verify_run"):
            self.assertRegex(text, rf"(?m)^      {name}:\n        description: [^\n]+\n        required: true\n        type: string$")
        self.assertIn("github.ref == 'refs/heads/main'", text)
        self.assertIn('"$EXPECTED_SHA" == "$GITHUB_SHA"', text)
        self.assertLess(text.index("Bind manual dispatch to its event"), text.index("uses: actions/checkout"))
        self.assertNotRegex(text, r"(?m)^\s+ref:")
        self.assertIn('--expected-sha "$EXPECTED_SHA" --verify-run "$VERIFY_RUN"', text)
        self.assertEqual(text.count("if: github.event_name == 'workflow_dispatch'"), 2)
        self.assertEqual(text.count("if: github.event_name != 'workflow_dispatch'"), 1)

    def test_numbers_recovery_docs_name_the_required_inputs_and_keep_generic_example(self):
        text = (FOLDER.parents[1] / "docs/numbers.md").read_text(encoding="utf-8")
        recovery, generic = text.split("## Show them in your README", maxsplit=1)
        self.assertIn("at least 45 minutes old", recovery)
        self.assertIn('--workflow ci.yml --branch main', recovery)
        self.assertIn('--event push --commit "$sha" --status success', recovery)
        self.assertIn('--ref main', recovery)
        self.assertIn('-f expected_sha="$sha" -f verify_run="$run"', recovery)
        self.assertIn('test -n "$run"', recovery)
        self.assertIn("dated build snapshot", recovery)
        self.assertIn("live landing pace panel separately", recovery)
        self.assertIn("generic no-input example", generic)
        self.assertNotIn("expected_sha", generic)
        self.assertNotIn("verify_run", generic)

    def test_every_way_to_hand_something_over_is_found(self):
        self.assertEqual(look(SAFE), ([], {}))
        start, rights = "on:\n  pull_request:\n    branches: [main]\n", "permissions:\n  contents: read\n"
        job, run = "  try:\n", "      - run: echo yes  # nothing else\n"
        for old, new, says in [
            (start, "on: pull_request_target\n", "`pull_request_target` starts it"),
            (start, "on: [push, pull_request_target]\n", "`pull_request_target` starts it"),
            (start, "on:\n  - push\n  - issue_comment\n", "`issue_comment` starts it"),
            (start, "on:\n  workflow_run:\n    workflows: [Verify]\n", "`workflow_run` starts it"),
            (start, "on:\n    push:\n    issues: {types: [opened]}\n", "`issues` starts it"),
            (start, "on: {pull_request_target: }\n", "nobody can tell what starts it"),
            (start, "on:\n  \"pull_request_target\":\n", "nobody can tell what starts it"),
            (start, "on: *before\n", "nobody can tell what starts it"),
            (start, "\"on\": pull_request_target\n", "cannot be read: \"on\": pull_request_target"),
            (start, start + "on: pull_request_target\n", "cannot be read: on: pull_request_target"),
            (rights, "", "it does not say what it may do, so the settings of the project decide"),
            (rights, "permissions: write-all\n", "cannot be read: permissions: write-all"),
            (rights, "permissions: {contents: write}\n", "cannot be read: permissions: {contents: write}"),
            (rights, "permissions:\n  contents: write\n", "a pull request may change `contents` in every job"),
            (rights, "permissions:\n  contents: &all write\n", "cannot be read: permissions:"),
            (job, job + "    permissions:\n      packages: write\n",
             "a pull request may change `packages` in the job `try`"),
            (job, job + "    permissions: *all\n", "cannot be read: permissions: *all"),
            (job, "  try: {permissions: write-all}\n  two:\n", "cannot be read: try: {permissions: write-all}"),
            (job, "  try: *other\n  two:\n", "cannot be read: try: *other"),
            (job, job + "    <<: *other\n", "cannot be read: <<: *other"),
            (job, job + "    environment: signing\n", "a pull request gets a key: environment: signing"),
            (job, job + "    secrets: inherit\n", "a pull request gets a key: secrets: inherit"),
            (run, "      - run: echo ${{ secrets.KEY }}\n",
             "a pull request gets a key: - run: echo ${{ secrets.KEY }}"),
            (run, "      - run: echo ${{ toJSON(secrets) }}\n",
             "a pull request gets a key: - run: echo ${{ toJSON(secrets) }}"),
            (run, "      - run: \"echo # ${{ Secrets['KEY'] }}\"\n",
             "a pull request gets a key: - run: \"echo # ${{ Secrets['KEY'] }}\""),
            (run, "      - run: \"echo ${{ secre\\\n          ts.KEY }}\"\n",
             "cannot be read: - run: \"echo ${{ secre\\"),
            (run, "      - run: \"echo ${{ secre\\x74s.KEY }}\"\n",
             "cannot be read: - run: \"echo ${{ secre\\x74s.KEY }}\""),
        ]:
            with self.subTest(new):
                self.assertEqual(SAFE.count(old), 1)
                self.assertIn(says, look(SAFE.replace(old, new))[0])

    def test_only_the_job_that_is_named_may_write_and_only_that(self):
        text = SAFE.replace("  try:\n", "  try:\n    permissions:\n      contents: read\n      issues: write\n")
        self.assertEqual(look(text, {"try": {"issues"}}), ([], {"try": {"issues"}}))
        for allowed in ({"try": {"checks"}}, {"other": {"issues"}}):
            self.assertEqual(look(text, allowed)[0], ["a pull request may change `issues` in the job `try`"])


if __name__ == "__main__":
    unittest.main()
