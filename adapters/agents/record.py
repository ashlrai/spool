#!/usr/bin/env python3
"""Give an agent of adapters/agents.json one small job and keep what it printed.

    python3 adapters/agents/record.py muse

It works in a new folder, inside Spool's fence, on the account it is signed in to.
When it did the job, adapters/agents/muse.json holds the run and its line in the table
says which version did it. Read the file before you hand it in: your name and your
folders are taken out, but only you know what else is private."""
from contextlib import contextmanager
import getpass
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
TABLE = HERE.parent / "agents.json"
sys.path.insert(0, str(TABLE.parent))
import worker  # noqa: E402


def clean(text, *folders):
    for path in sorted({str(p) for folder in folders for p in (folder, Path(folder).resolve())}, key=len, reverse=True):
        text = text.replace(path, "~")
    # The copy that it worked in, and a program in a home that is not this one.
    temps = tempfile.gettempdir(), "/tmp"
    for folder in sorted({str(p) for temp in temps for p in (temp, Path(temp).resolve())}, key=len, reverse=True):
        text = re.sub(rf"{re.escape(folder)}/spool-\w+", "~", text)
    text = re.sub(r"(?<![\w.~-])/(?:home|Users)/[\w.-]+", "~", text)
    text = re.sub(r"[\w.+-]+@[\w-]+(\.[\w-]+)+", "someone", text)
    return re.sub(rf"\b{re.escape(getpass.getuser())}\b", "someone", text)


def replay(row, kept):
    """What the worker reads from it: the model, the last words and the tokens."""
    # Some name their model only in the words that started them.
    models = [worker.own_settings(SimpleNamespace(provider=row["kind"], program=kept["argv"]), None, {})["model"]]
    with tempfile.TemporaryFile() as output:
        output.write(kept["stdout"].encode())
        output.seek(0)
        steps = worker.Steps()
        steps.on, steps.write = True, lambda line: models.append(line.get("model"))
        if row["kind"] == "acp":
            (said, _), tokens = worker.acp_reply(io.BytesIO(), iter(output.readlines()), "", Path("/"), Path("/")), None
        else:
            said, tokens = worker.one_object(output, steps, program=kept["argv"]) or worker.stream_reply(row["kind"], output) or (None, None)
        with steps.follow(output, "/"):
            pass
    tokens = tokens or worker.total(steps.used())
    return dict(model=([model for model in models if model] or [None])[-1], said=said, tokens=tokens)


def main(name):
    row = next((row for row in json.loads(TABLE.read_text(encoding="utf-8")) if row["id"] == name and "kind" in row), None)
    if not row:
        sys.exit(f"{name} is not in adapters/agents.json")
    version = subprocess.run([row["program"], "--version"], capture_output=True, text=True, stdin=subprocess.DEVNULL).stdout
    version = re.search(r"\d+(\.\d+)+", version)
    printed, follow = [], worker.Steps.follow

    @contextmanager
    def keep(steps, output, room):
        with follow(steps, output, room):
            yield
        output.seek(0)
        printed.append(output.read().decode())

    worker.Steps.follow = keep
    with tempfile.TemporaryDirectory(dir="/var/tmp") as room:
        repo = Path(room, "repo")
        repo.mkdir()
        (repo / "answer.txt").write_text("\n")
        for words in ("init", "-q"), ("add", "-A"), ("-c", "user.name=a", "-c", "user.email=a", "-c", "commit.gpgsign=false", "commit", "-qm", "First"):
            subprocess.run(["git", *words], cwd=repo, check=True)
        task = dict(version=1, role="writer", goal="Write the word OK into answer.txt. Then say that you are done.",
                    files={"answer.txt": "\n"}, briefs=[], writable=["answer.txt"], feedback="")
        folders = [folder for folder in row["keep"] if Path(folder).expanduser().is_dir()]
        sys.argv = ["worker.py", row["kind"], "--allow-remote", "--project", str(repo),
                    *(word for folder in folders for word in ("--keep", folder)), "--", row["program"], *row["args"]]
        sys.stdin = io.TextIOWrapper(io.BytesIO(json.dumps(task).encode()))
        out, answer = sys.stdout, io.TextIOWrapper(io.BytesIO())
        sys.stdout = answer
        try:
            worker.main()
        finally:
            sys.stdout = out
        reply = json.loads(answer.buffer.getvalue())
        if "OK" not in reply["edits"].get("answer.txt", "") or not version:
            sys.exit(f"{row['name']} ended, but did not do the job")
        kept = dict(agent=name, version=version[0], argv=worker.filled([row["program"], *row["args"]]), stdout=clean(printed[0], room, Path.home()))
        kept["expect"] = replay(row, kept)
    (HERE / f"{name}.json").write_text(json.dumps(kept, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    lines = [re.sub(r'(, "tried": "[^"]*")?\}(,?)$', rf', "tried": "{version[0]}"}}\2', line) if f'"id": "{name}"' in line else line
             for line in TABLE.read_text(encoding="utf-8").splitlines()]
    TABLE.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"{row['name']} {version[0]} did it. Read adapters/agents/{name}.json, then hand it in with adapters/agents.json.")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) == 2 else sys.exit(__doc__))
