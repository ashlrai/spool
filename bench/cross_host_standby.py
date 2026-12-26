"""Rehearse a Git-fenced takeover with two independent offline Spool queues."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

from first_change import run_process
from standby import TARGET_SECONDS, elapsed, ready, scratch_environment, write_json


REF = "refs/heads/spool-standby"
TTL = 1
WORKER = """
import time

started = time.monotonic_ns()

import json
from pathlib import Path
import sys

root = Path(__file__).parent
key = json.load(sys.stdin)["goal"].splitlines()[0]
with (root / "effects").open("a", encoding="ascii") as effects:
    print(key, file=effects)
pending = root / (key + ".pending")
pending.write_text(str(started), encoding="ascii")
pending.replace(root / (key + ".started"))
if key == "interrupted" and (root / "hold").exists():
    deadline = time.monotonic() + 30
    while (root / "hold").exists() and time.monotonic() < deadline:
        time.sleep(0.02)
print(json.dumps(dict(brief="Fixed", edits={"code": "fixed"})))
"""


class Journal:
    def __init__(self, root, remote, owner):
        self.root, self.remote, self.owner = root, remote, owner
        self.env = scratch_environment(root)
        self.env.update(GIT_CONFIG_NOSYSTEM="1", GIT_TERMINAL_PROMPT="0")
        self.git("init", "--quiet")

    def git(self, *args, data=""):
        out = subprocess.run(
            ["git", "-c", "user.name=Spool", "-c", "user.email=spool@example.invalid", *args],
            cwd=self.root, env=self.env, input=data, encoding="utf-8",
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=TARGET_SECONDS,
        )
        if out.returncode:
            raise ValueError(f"journal git {args[0]}: {out.stderr.strip()}")
        return out.stdout.strip()

    def snapshot(self):
        self.git("fetch", "--quiet", "--no-tags", self.remote, REF)
        head = self.git("rev-parse", "FETCH_HEAD")
        return head, json.loads(self.git("show", f"{head}:state.json"))

    def publish(self, parent, state):
        blob = self.git("hash-object", "-w", "--stdin", data=json.dumps(state, sort_keys=True))
        tree = self.git("mktree", data=f"100644 blob {blob}\tstate.json\n")
        ancestry = ("-p", parent) if parent else ()
        commit = self.git("commit-tree", tree, *ancestry, "-m", "Standby journal")
        self.git("push", "--quiet", self.remote, f"{commit}:{REF}")

    def initialize(self, now, duration):
        self.publish(None, dict(owner=self.owner, epoch=1, expires=now + duration, receipts={}))
        return 1

    def take(self, now, duration):
        head, state = self.snapshot()
        if now < state["expires"]:
            return None
        for row in state["receipts"].values():
            if row["status"] == "running":
                row["status"] = "uncertain"
        state.update(owner=self.owner, epoch=state["epoch"] + 1, expires=now + duration)
        self.publish(head, state)
        return state["epoch"]

    def owned(self, epoch, now):
        head, state = self.snapshot()
        if state["owner"] != self.owner or state["epoch"] != epoch or now >= state["expires"]:
            raise ValueError("stale standby fence")
        return head, state

    def expire_at(self, epoch, now, deadline):
        head, state = self.owned(epoch, now)
        state["expires"] = deadline
        self.publish(head, state)

    def hand_back(self, epoch, now, owner, duration):
        head, state = self.owned(epoch, now)
        if any(row["status"] == "running" for row in state["receipts"].values()):
            raise ValueError("handback needs settled receipts")
        state.update(owner=owner, epoch=epoch + 1, expires=now + duration)
        self.publish(head, state)
        return state["epoch"]

    def start(self, key, epoch, now):
        head, state = self.owned(epoch, now)
        if key in state["receipts"]:
            return False
        state["receipts"][key] = dict(status="running", epoch=epoch)
        self.publish(head, state)
        return True

    def finish(self, key, epoch, now):
        head, state = self.owned(epoch, now)
        row = state["receipts"][key]
        if row != dict(status="running", epoch=epoch):
            raise ValueError("no matching dispatch intent")
        row["status"] = "verified"
        self.publish(head, state)


class Installation:
    def __init__(self, root, spool, remote, owner):
        root.mkdir()
        self.root = root
        self.args = [spool, "--json", "--pool", "pool.json", "queue"]
        self.journal = Journal(root, remote, owner)
        self.env = self.journal.env
        worker = root / "worker.py"
        worker.write_text(WORKER, encoding="utf-8")
        write_json(root / "pool.json", {
            "version": 1, "default": "fake",
            "groups": {"fake": {"billing": "local", "slots": 2, "limit": 10}},
            "resources": {"fake": {"group": "fake", "units": 1, "context_bytes": 8192,
                                   "command": [sys.executable, "-I", "-S", str(worker)]}},
            "actions": {"fake": {"writer": "fake"}},
        })

    def queue(self, *args):
        out = run_process([*self.args, *args], self.root, self.env, TARGET_SECONDS)
        if out.returncode:
            raise ValueError(f"queue {args[0]}: {out.stderr or out.stdout}")
        return json.loads(out.stdout)

    def add(self, key):
        local_id = f"{self.journal.owner}-{key}"
        place = self.root / local_id
        place.mkdir()
        (place / "code").write_text("broken", encoding="ascii")
        write_json(place / "mission.json", {
            "version": 1, "family": "repair", "goal": key, "root": ".", "files": ["code"],
            "writable": ["code"], "budget": 1, "timeout_ms": 60_000,
            "verify": [sys.executable, "-I", "-S", "-c",
                       "from pathlib import Path; raise SystemExit(Path('code').read_bytes() != b'fixed')"],
        })
        self.queue("add", f"{local_id}/mission.json", "--id", local_id)
        return local_id

    def run(self, key, epoch):
        if epoch is not None and not self.journal.start(key, epoch, time.monotonic()):
            return
        local_id = self.add(key)
        self.queue("work", "--jobs", "1")
        if self.queue("status", local_id)["status"] != "verified":
            raise ValueError(f"{local_id} did not verify")
        if epoch is not None:
            self.journal.finish(key, epoch, time.monotonic())


def measure(spool, control=False):
    executable = shutil.which(spool)
    if executable is None:
        raise ValueError("Spool executable not found")
    with tempfile.TemporaryDirectory(prefix="spool-cross-host-") as scratch:
        root = Path(scratch).resolve()
        remote = root / "remote.git"
        subprocess.run(["git", "init", "--bare", "--quiet", remote], cwd=root,
                       env=scratch_environment(root), check=True, timeout=TARGET_SECONDS)
        primary = Installation(root / "primary", Path(executable).absolute(), remote, "primary")
        standby = Installation(root / "standby", Path(executable).absolute(), remote, "standby")
        epoch = None if control else primary.journal.initialize(time.monotonic(), TARGET_SECONDS)
        primary.run("done", epoch)
        if not control:
            primary.journal.start("interrupted", epoch, time.monotonic())
        primary.add("interrupted")
        hold = primary.root / "hold"
        hold.touch()
        with subprocess.Popen([*primary.args, "work", "--jobs", "1"], cwd=primary.root,
                              env=primary.env, stdout=subprocess.DEVNULL) as shift:
            try:
                if ready(primary.root / "interrupted.started", time.monotonic() + TARGET_SECONDS,
                         shift) is None:
                    raise ValueError("primary did not start the interrupted job")
                if not control:
                    now = time.monotonic()
                    primary.journal.expire_at(epoch, now, now + TTL)
                cut = time.monotonic_ns()
            finally:
                if shift.poll() is None:
                    shift.kill()
                shift.wait(timeout=5)
                hold.unlink()
        reserve = None
        if not control:
            until = cut / 1_000_000_000 + TARGET_SECONDS
            while reserve is None:
                reserve = standby.journal.take(time.monotonic(), TARGET_SECONDS)
                if time.monotonic() >= until:
                    raise ValueError("standby did not take the fence in time")
                if reserve is None:
                    time.sleep(0.05)
        for key in ("done", "interrupted", "standby"):
            standby.run(key, reserve)
        restored = time.monotonic_ns()
        returned = None if control else standby.journal.hand_back(
            reserve, time.monotonic(), "primary", TARGET_SECONDS,
        )
        primary.run("returned", returned)
        effects = [
            key for host in (primary, standby)
            for key in (host.root / "effects").read_text(encoding="ascii").splitlines()
        ]
        return {
            "mode": "manual_unfenced" if control else "fenced_rehearsal",
            "target_seconds": TARGET_SECONDS,
            "timing": "worker_start_upper_bound",
            "takeover_seconds": elapsed(cut, ready(standby.root / "standby.started", 0)),
            "handback_seconds": elapsed(restored, ready(primary.root / "returned.started", 0)),
            "duplicate_effects": len(effects) - len(set(effects)),
            "effects": {key: effects.count(key) for key in sorted(set(effects))},
            "receipts": {} if control else primary.journal.snapshot()[1]["receipts"],
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--spool", default="spool", help="Spool executable")
    parser.add_argument("--control", action="store_true", help="manually switch without a journal")
    args = parser.parse_args()
    try:
        print(json.dumps(measure(args.spool, args.control), indent=2))
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
