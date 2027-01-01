"""Fake OSV, pip, GitHub and the clock, for a project with more repairs than one pass has time for."""
import json
import os
from pathlib import Path
import sys
import time
import types

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "adapters"))
import test_news as fixtures

FORGE = "https://github.example/fixture/project"


def adapter(root, args):
    script = args.index("-c") + 1 if "-c" in args else 0
    if args[script + 1:script + 2] != ["--pypi-repair-all"]:
        os.execv(sys.executable, [sys.executable, *args])
    news = types.ModuleType("embedded_news")
    exec(compile(args[script], "<embedded news.py>", "exec"), vars(news))
    fixtures.news = news
    fixture = fixtures.RequirementsRepairTests()
    clock = [0]
    # The tests of the project take ten minutes each time.
    news.time = types.SimpleNamespace(**{**vars(time), "monotonic": lambda: clock[0]})
    try:
        fixture.setUp()
        lines = (root / "app" / "requirements.txt").read_text().splitlines()
        names = [line.partition("==")[0] for line in lines]
        fixture.registry = {name: {"1.0.0": {}, "1.0.1": {}} for name in names}
        fixture.fixes = {name: ["1.0.1"] for name in names}
        fixture.affected = {(name, "1.0.0") for name in (root / "holes").read_text().split()}
        pip = news.repair_command

        def slow(where, command, **options):
            clock[0] += 600 * ("unittest" in command)
            return pip(where, command, **options)

        news.repair_command = slow
        if (root / "hold").exists():
            (root / "held").touch()
            while (root / "hold").exists():
                time.sleep(0.02)
        return news.main(args[script + 1:])
    finally:
        fixture.doCleanups()


def forge(root, args):
    file = root / "pulls.json"
    pulls = json.loads(file.read_text()) if file.exists() else []
    head = args[args.index("--head") + 1] if "--head" in args else None
    if args[:2] == ["repo", "view"]:
        print(json.dumps({"url": FORGE}))
    elif args[:2] == ["pr", "list"]:
        print(json.dumps([row for row in pulls if head in (None, row["headRefName"])]))
    else:
        assert args[:2] == ["pr", "create"], args
        number = len(pulls) + 1
        pulls.append({"number": number, "url": f"{FORGE}/pull/{number}", "isCrossRepository": False, "state": "OPEN",
                      "baseRefName": "main", "headRefName": head, "title": args[args.index("--title") + 1],
                      "headRefOid": ""})
        file.write_text(json.dumps(pulls))
        print(pulls[-1]["url"])


if __name__ == "__main__":
    mode, folder, *rest = sys.argv[1:]
    sys.exit({"adapter": adapter, "forge": forge}[mode](Path(folder), rest))
