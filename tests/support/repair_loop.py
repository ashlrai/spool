"""Fake only OSV, toolchains, and the forge for the improve loop fixture."""
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
import types

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "adapters"))
import test_news as fixtures


CASES = {
    "npm": (fixtures.NpmRepairTests, "npm", "example", "1.0.0", "1.0.1"),
    "go": (fixtures.GoRepairTests, "Go", "example.org/good", "1.0.0", "v1.0.1"),
    "cargo": (fixtures.CargoRepairTests, "crates.io", "good", "1.0.0", "1.0.1"),
    "pypi": (fixtures.PypiRepairTests, "PyPI", "good-pkg", "1.0", "1.1"),
    "rubygems": (fixtures.RubygemsRepairTests, "RubyGems", "good-gem", "1.0", "1.1"),
}
FORGE = "https://github.example/fixture/project"


def seed(app):
    for suite, *_ in CASES.values():
        fixture = suite()
        try:
            fixture.setUp()
            for source in fixture.root.iterdir():
                if source.is_file():
                    shutil.copyfile(source, app / source.name)
        finally:
            fixture.doCleanups()


def adapter(root, args):
    if "-c" not in args:
        os.execv(sys.executable, [sys.executable, *args])
    script = args.index("-c") + 1
    names = args[script + 1:]
    if not names or names[0] not in {f"--{key}-repair-all" for key in CASES}:
        os.execv(sys.executable, [sys.executable, *args])
    key = names[0].removeprefix("--").removesuffix("-repair-all")
    suite, ecosystem, package, vulnerable, fixed = CASES[key]
    advisory = f"OSV-{key}"
    publication = root / "published"
    stamp = int(publication.read_text()) if publication.exists() else None
    queries = root / f"{key}.queries"

    def osv(method, path, body=None):
        if (method, path) == ("POST", "/v1/querybatch"):
            with queries.open("a") as log:
                log.write(f"{int(stamp is not None)}\n")
            rows = []
            for query in json.loads(body)["queries"]:
                assert query["package"]["ecosystem"] == ecosystem, query
                matches = (stamp is not None and query["package"]["name"] == package
                           and query["version"] == vulnerable)
                rows.append({"vulns": [{"id": advisory}] if matches else []})
            return {"results": rows}
        assert stamp is not None and (method, path) == ("GET", f"/v1/vulns/{advisory}"), (method, path)
        return {
            "id": advisory,
            "published": datetime.fromtimestamp(stamp / 1e9, timezone.utc).isoformat(),
            "affected": [{"package": {"ecosystem": ecosystem, "name": package},
                          "ranges": [{"type": "ECOSYSTEM", "events": [{"introduced": "0"}, {"fixed": fixed}]}]}],
        }

    fixture = suite()
    try:
        fixture.setUp()
        news = types.ModuleType("embedded_news")
        exec(compile(args[script], "<embedded news.py>", "exec"), vars(news))
        fixtures.news = news
        fixture.command = news.repair_command
        if key != "npm":
            fixture.root = root / "project"
            fixture.checkout_depth = 0
        news.repair_command = fixture.commands
        news.osv_json = osv
        code = news.main(names)
        stop = root / "stop-after-npm"
        if key == "npm" and stop.exists():
            subprocess.run([stop.read_text(), "queue", "stop"], cwd=root, check=True, stdout=subprocess.DEVNULL)
            (root / "stop-sent").touch()
        if key == "rubygems" and stamp is None:
            assert all((root / f"{name}.queries").read_text() == "0\n" for name in CASES)
            subprocess.run(["git", "-C", root / "upstream", "push", "-q", root / "remote.git", "HEAD:main"],
                           check=True)
            publication.write_text(str(time.time_ns()))
        return code
    finally:
        fixture.doCleanups()


def stop_the_loop(root, once):
    """Only where the test asked for it, and only once."""
    stop = root / once
    if stop.exists():
        subprocess.run([stop.read_text(), "queue", "stop"], cwd=root, check=True, stdout=subprocess.DEVNULL)
        stop.unlink()


def forge(root, args):
    if (root / "stop-sent").exists():
        (root / "delivery-after-stop").touch()
    if args[:2] == ["repo", "view"]:
        print(json.dumps({"url": FORGE}))
        return
    assert args[:2] in (["pr", "create"], ["pr", "list"]), args
    if "--head" not in args:
        # The loop looks for open requests whose cause is gone. Here each of them stays.
        print("[]")
        return
    branch = args[args.index("--head") + 1]
    assert args[args.index("--repo") + 1] == FORGE.removeprefix("https://"), args
    name = branch.split("/")[1].removesuffix("-repair-prs")
    assert name in CASES, branch
    receipt = root / f"{name}.pull"
    row = {"number": list(CASES).index(name) + 1, "isCrossRepository": False, "baseRefName": "main"}
    row["url"] = f"{FORGE}/pull/{row['number']}"
    if args[1] == "list":
        exists = receipt.exists() and json.loads(receipt.read_text())["head"] == branch
        if exists and name == "rubygems":
            stop_the_loop(root, "stop-after-repeat")
        print(json.dumps([row] if exists else []))
        return
    assert args[args.index("--base") + 1] == "main"
    assert args[args.index("--body-file") + 1] == "-"
    body = sys.stdin.read()
    assert f"OSV-{name}" in body and "passed (exit 0)" in body, body
    subprocess.run(["git", "--git-dir", root / "remote.git", "show-ref", "--verify", "--quiet",
                    f"refs/heads/{branch}"], check=True)
    with receipt.open("x") as out:
        json.dump({"at": time.time_ns(), "head": branch, "body": body}, out)
    if name == "rubygems":
        stop_the_loop(root, "stop-after-opened")
    print(row["url"])


if __name__ == "__main__":
    mode, folder, *args = sys.argv[1:]
    root = Path(folder)
    if mode == "seed":
        seed(root)
    elif mode == "adapter":
        sys.exit(adapter(root, args))
    else:
        assert mode == "forge"
        forge(root, args)
