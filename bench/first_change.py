#!/usr/bin/env python3
"""Time Spool from factory setup to the first tested improvement."""

import argparse
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import time


WRITER = "first-change-writer"
GRANTS = {"subscription", "api", "credit", "ssh"}


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def write(path, value):
    path.write_text(json.dumps(value) + "\n", encoding="utf-8")


def missing_grants(pool, resource, allowed):
    billing = pool["groups"][resource["group"]]["billing"]
    required = [] if billing == "local" else [billing]
    if resource.get("host"):
        required.append("ssh")
    return [kind for kind in required if kind not in allowed]


def run_process(argv, cwd, env, timeout):
    with subprocess.Popen(argv, cwd=cwd, env=env, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, text=True,
                          start_new_session=os.name == "posix") as child:
        try:
            stdout, stderr = child.communicate(timeout=timeout)
        except (subprocess.TimeoutExpired, KeyboardInterrupt):
            if os.name == "posix":
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            else:
                child.kill()
            child.wait()
            raise
        return subprocess.CompletedProcess(argv, child.returncode, stdout, stderr)


def measure(args):
    spool = shutil.which(args.spool)
    if not spool:
        raise ValueError("Spool executable not found")
    spool = Path(spool).absolute()
    pool, plan = read(args.pool), read(args.plan)
    writer = pool["resources"].get(args.agent)
    if not writer or writer.get("disabled"):
        raise ValueError("--agent must name an enabled pool resource")
    missing = missing_grants(pool, writer, args.allow)
    if missing:
        raise ValueError(f"writer {args.agent} requires --allow {','.join(missing)}")
    for resource in pool["resources"].values():
        if WRITER in resource.get("capabilities", []):
            raise ValueError(f"{WRITER} is reserved for the benchmark")
    writer.setdefault("capabilities", []).append(WRITER)
    if any(value for key, value in plan.items()
           if key in ("ship", "issues", "newest", "offer", "cloud")
           or key.endswith(("_repairs", "_repair_prs"))):
        raise ValueError("use a local improvement plan without forge or repair actions")
    for area in plan["areas"]:
        area.setdefault("requires", []).append(WRITER)
    live_judge = False
    if any((area["judge"] if area.get("judge") is not None else plan.get("judge")) == "before"
           for area in plan["areas"]):
        solo = {action["writer"] for action in pool["actions"].values() if not action.get("readers")}
        judges = [(name, resource) for name, resource in pool["resources"].items()
                  if name in solo and not resource.get("disabled")
                  and resource["group"] != writer["group"]
                  and (not plan.get("judges") or name in plan["judges"])]
        grants = [(name, missing_grants(pool, resource, args.allow)) for name, resource in judges]
        if grants and all(missing for _, missing in grants):
            raise ValueError("; ".join(f"judge {name} requires --allow {','.join(missing)}"
                                       for name, missing in grants))
        live_judge = any(pool["resources"][name].get("probe") and not missing
                         for name, missing in grants)
    allow = ["--allow", ",".join(args.allow)] if args.allow else []
    branch = "spool/improve"
    plan.update(branch=branch, backlog=1)
    rows = []

    with tempfile.TemporaryDirectory(prefix="spool-first-change-") as scratch:
        root = Path(scratch)
        project, factory = root / "project", root / "factory"
        plan["repo"] = str(project)
        env = dict(os.environ, XDG_CACHE_HOME=str(root / "cache"),
                   XDG_CONFIG_HOME=str(root / "config"))
        deadline = None

        def run(argv, cwd=root):
            left = args.timeout if deadline is None else deadline - time.monotonic()
            if left <= 0:
                raise ValueError("timed out before the first proven change")
            out = run_process(argv, cwd, env, left)
            if out.returncode:
                raise ValueError(f"{Path(argv[0]).name} {argv[1]} exited {out.returncode}: "
                                 f"{out.stderr.strip() or out.stdout.strip()}")
            return out.stdout

        def git(*argv):
            return run(["git", "-c", "user.name=Spool benchmark",
                        "-c", "user.email=bench@example.invalid",
                        "-c", "commit.gpgsign=false", *argv], project).strip()

        def command(*argv, cwd=factory):
            return json.loads(run([spool, "--json", "--pool", factory / "pool.json", *argv], cwd))

        def stage(name, work):
            start = time.monotonic()
            result = work()
            rows.append({"stage": name, "seconds": time.monotonic() - start})
            return result

        run(["git", "clone", "-q", "--", args.project.resolve(), project])
        git("remote", "remove", "origin")
        if (project / "checks.json").exists() or (project / "checks.json").is_symlink():
            raise ValueError("the selected commit already has checks.json; start before the plan")
        began = time.monotonic()
        deadline = began + args.timeout

        def init():
            command("init", factory, cwd=root)
            write(factory / "pool.json", pool)
            write(factory / "improve.json", plan)

        def discover():
            report = command("check", "--write", cwd=project)
            if report.get("status") != "written" or not report.get("checks"):
                raise ValueError("check --write found no passing checks")
            git("add", "--", "checks.json")
            git("commit", "-qm", "Record the first check plan")

        def check():
            if command("check", cwd=project).get("status") != "passed":
                raise ValueError("the project checks did not pass")

        def improve():
            while True:
                report = command("improve", "run", "improve.json")
                if report["landed"]:
                    return git("rev-parse", branch)
                if not report.get("open"):
                    raise ValueError("improve stopped without a proven change")
                judging = any(change["state"] == "judging" for change in report["open"])
                live = live_judge if judging else writer.get("probe")
                command("queue", "work", *(["--live"] if live else []), *allow)

        stage("init", init)
        stage("check --write", discover)
        stage("check", check)
        commit = stage("improve", improve)
        return {"version": 1, "agent": args.agent, "commit": commit, "stages": rows,
                "total_seconds": time.monotonic() - began,
                "slowest": max(rows, key=lambda row: row["seconds"])["stage"]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", type=Path, help="local Git repository before checks.json")
    parser.add_argument("--spool", default="spool", help="Spool executable")
    parser.add_argument("--pool", required=True, type=Path, help="factory config for the workers")
    parser.add_argument("--agent", required=True, help="writer resource in the pool")
    parser.add_argument("--plan", required=True, type=Path, help="local improve.json template")
    parser.add_argument("--allow", default="", help="grant queue billing/SSH classes, comma-separated")
    parser.add_argument("--timeout", type=int, default=180, help="seconds allowed for the timed run")
    parser.add_argument("--format", choices=("json", "markdown"), default="json")
    args = parser.parse_args()
    if args.timeout < 1:
        parser.error("--timeout must be positive")
    args.allow = args.allow.split(",") if args.allow else []
    if set(args.allow) - GRANTS:
        parser.error("--allow accepts subscription, api, credit, and ssh")
    try:
        report = measure(args)
    except (KeyError, OSError, ValueError, subprocess.TimeoutExpired) as error:
        parser.exit(1, f"{error}\n")
    if args.format == "json":
        print(json.dumps(report, indent=2))
    else:
        print("| Stage | Seconds |\n|---|---:|")
        for row in report["stages"]:
            print(f"| {row['stage']} | {row['seconds']:.3f} |")
        print(f"| **Total** | **{report['total_seconds']:.3f}** |\n")
        print(f"Slowest: {report['slowest']}. First proven commit: `{report['commit']}`.")


if __name__ == "__main__":
    main()
