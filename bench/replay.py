"""Replay the jobs of a factory with stand-ins for its agents.

    python3 bench/replay.py FACTORY old/spool target/debug/spool --since 2 --speed 20

FACTORY holds a pool.json and its .spool, and stays as it is. The jobs arrive as
they did there. A stand-in takes as long and ends as its agent did when that one
got the same job first, else as in one of its other calls for that kind of job.
--seed changes only those draws. Each line of output says how soon one program
had checked results. No agent is asked. Teams, usage limits and times when an
agent was away are not replayed.
"""

import argparse
import json
from pathlib import Path
import random
import statistics
import subprocess
import sys
import tempfile
import time

STOPS = ("worker_stopped", "proposal_rejected", "edit_rejected")
OPEN = {"queued", "running", "blocked", "paused"}


def load(path):
    return json.loads(path.read_text(encoding="utf-8"))


def read(factory, since=0):
    """When the jobs came, and how the calls of each agent went for each kind of job."""
    pool, jobs, agents = load(factory / "pool.json"), {}, {}
    for path in sorted(factory.glob(".spool/queue/jobs/*/receipt.json")):
        job, mission = load(path), load(path.with_name("mission.json"))
        kind = mission["family"]
        jobs[job["id"]] = dict(
            at=job["submitted_ns"] / 1e9, kind=kind, priority=job["priority"],
            limits={key: mission[key] for key in ("budget", "attempts") if key in mission},
            allow=mission.get("allow_resources", []))
        record = factory / ".spool/runs" / job["run"] / "record.json"
        turn = 0
        for event in load(record)["events"] if record.exists() else ():
            name, detail = event["event"], event["detail"]
            if name == "dispatch":
                turn += 1
                end, agent = None, detail["workers"][0]
            elif name in STOPS:
                end = "stop"
            elif name == "check":
                end = "pass" if detail["passed"] else "fail"
            elif name == "joined":
                # Nobody knows how long a call took that ended with its queue.
                seconds = detail.get("elapsed_ms", 0) / 1000
            if name in ("joined", "check") and end and seconds:
                group = pool["resources"][agent]["group"]
                calls = agents.setdefault(agent, dict(group=group, calls={}))["calls"]
                calls.setdefault(kind, []).append([seconds, end, job["id"] if turn == 1 else None])
    start = min(job["at"] for job in jobs.values()) + since * 3600
    for id, job in list(jobs.items()):
        job["at"] -= start
        known = [agent for agent in job["allow"] if agent in agents]
        if job["at"] < 0 or job["allow"] and not known:
            del jobs[id]
        job["allow"] = known
    groups = {}
    for id in {agent["group"] for agent in agents.values()}:
        # Work with a reset ahead goes first, so keep who had one.
        soon = dict(expires_at=int(time.time()) + 10**6) if pool["groups"][id].get("windows") else {}
        groups[id] = dict(slots=pool["groups"][id]["slots"], billing="subscription", limit=100_000, **soon)
    default = pool["default"] if pool["default"] in agents else min(agents)
    return dict(jobs=jobs, agents=agents, groups=groups, default=default)


def outcome(play, name, job, turn):
    """The seconds and the end of this call."""
    calls = play["agents"][name]["calls"]
    rows = calls.get(play["jobs"][job]["kind"]) or sum(calls.values(), [])
    same = [row for row in rows if turn == 1 and row[2] == job]
    return (same or [random.Random(f"{play['seed']} {name} {job} {turn}").choice(rows)])[0][:2]


def act(folder, name):
    """Be this agent for one call."""
    play, log = load(folder / "play.json"), folder / "calls"
    job = json.load(sys.stdin)["goal"].splitlines()[0]
    turn = 1 + sum(json.loads(line)["job"] == job for line in log.read_text().splitlines())
    began = time.time()
    seconds, end = outcome(play, name, job, turn)
    time.sleep(seconds / play["speed"])
    with log.open("a") as out:
        out.write(json.dumps(dict(job=job, agent=name, seconds=seconds, end=end, at=time.time())) + "\n")
    if end == "stop":
        print('{"version":1,"status":"worker_stopped"}')
        sys.exit(68)
    print(json.dumps(dict(brief="Replayed.", edits=dict(code="fixed" if end == "pass" else "wrong"))))


def replay(spool, play):
    """Let one program give out the jobs. Returns when each came and every call."""
    with tempfile.TemporaryDirectory() as temp:
        folder, jobs = Path(temp).resolve(), play["jobs"]

        def write(name, value):
            (folder / name).write_text(json.dumps(value))

        def cli(*args):
            return json.loads(subprocess.run([spool, *args], cwd=folder, check=True, stdout=subprocess.PIPE).stdout)

        me = [sys.executable, "-I", "-S", str(Path(__file__).resolve()), "--agent", str(folder)]
        python = [sys.executable, "-I", "-S", "-c", "import sys; sys.exit(open('code').read() != 'fixed')"]
        write("pool.json", dict(
            version=1, default=play["default"], groups=play["groups"],
            resources={name: dict(command=[*me, name], group=agent["group"], units=1, context_bytes=65536)
                       for name, agent in play["agents"].items()},
            actions={name: dict(writer=name) for name in play["agents"]}))
        (folder / "code").write_text("broken")
        (folder / "calls").write_text("")
        slots = sum(group["slots"] for group in play["groups"].values())
        began = time.time()
        write("play.json", play)
        work = subprocess.Popen(
            [spool, "queue", "work", "--all-in", "--learn", "--allow", "subscription", "--jobs", str(min(slots, 16)),
             "--for-seconds", "86400"], cwd=folder, stdout=subprocess.DEVNULL)
        came = {}
        for id in sorted(jobs, key=lambda id: jobs[id]["at"]):
            write("mission.json", dict(
                jobs[id]["limits"], version=1, family=jobs[id]["kind"], goal=id, root=".", files=["code"],
                writable=["code"], allow_resources=jobs[id]["allow"], timeout_ms=3_600_000, verify=python))
            time.sleep(max(0, began + jobs[id]["at"] / play["speed"] - time.time()))
            came[id] = time.time()
            cli("queue", "add", "mission.json", "--id", id, "--priority", str(jobs[id]["priority"]))
        while OPEN & set(cli("queue", "status")["counts"]):
            if work.poll() is not None:
                sys.exit("The queue ended early.")
            time.sleep(0.2)
        cli("queue", "stop")
        work.wait()
        return came, [json.loads(line) for line in (folder / "calls").read_text().splitlines()]


def summary(play, came, calls):
    """For each kind of job: how many got a checked result, how soon, and who worked on it."""
    report = {}
    for kind in sorted({play["jobs"][id]["kind"] for id in came}):
        mine = [call for call in calls if play["jobs"][call["job"]]["kind"] == kind]
        soon = sorted((call["at"] - came[call["job"]]) * play["speed"] for call in mine if call["end"] == "pass")
        row = report[kind] = dict(jobs=sum(play["jobs"][id]["kind"] == kind for id in came), checked=len(soon))
        if soon:
            row.update(mean_seconds=round(statistics.mean(soon)), median_seconds=round(statistics.median(soon)),
                       p90_seconds=round(soon[-(-9 * len(soon) // 10) - 1]))
        row["agent_seconds"] = round(sum(call["seconds"] for call in mine))
        row["calls"] = {name: sum(call["agent"] == name for call in mine) for name in sorted(play["agents"])}
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("factory", type=Path)
    parser.add_argument("spool", nargs="+", type=lambda path: str(Path(path).resolve(strict=True)))
    parser.add_argument("--since", type=float, default=0, metavar="HOURS", help="leave out the jobs before")
    parser.add_argument("--speed", type=float, default=20, help="how many times faster time goes by")
    parser.add_argument("--seed", type=int, default=0)
    args = parser.parse_args()
    play = dict(read(args.factory, args.since), speed=args.speed, seed=args.seed)
    for spool in args.spool:
        print(json.dumps(dict(spool=spool, **summary(play, *replay(spool, play)))), flush=True)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--agent"]:
        act(Path(sys.argv[2]), sys.argv[3])
    else:
        main()
