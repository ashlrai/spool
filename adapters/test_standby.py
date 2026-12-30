"""Two computers with one queue: one sleeps, the other goes on, and the first takes its work back.

Both run the real supervisor, with a made-up worker, and the lease is the one that is deployed, on
this computer and with a quicker clock. No network."""

import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parent.parent
SPOOL = os.environ.get("SPOOL_BIN")
TOKEN = "lease-token-secret"
PACE = 5
WORKER = r'''
import json, sys, time
from pathlib import Path
root = Path(sys.argv[1])
request = json.load(sys.stdin)
name = next(name for name in request["writable"] if name.startswith("job-"))
with open(root / "calls", "a") as calls:
    calls.write(name + "\n")
while (root / "hold").exists():
    time.sleep(.02)
print(json.dumps(dict(brief="done", edits={name: "ok\n" for name in request["writable"]})))
'''


class Computer:
    def __init__(self, test):
        folder = tempfile.TemporaryDirectory()
        test.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        (self.root / "home").mkdir()
        (self.root / "worker.py").write_text(WORKER)
        self.pool = self.root / "pool.json"
        self.pool.write_text(json.dumps({
            "version": 1, "default": "one",
            "groups": {"local": {"slots": 1, "limit": 20, "billing": "local"}},
            "resources": {"cpu": {
                "group": "local", "units": 1, "context_bytes": 393_216,
                "command": [sys.executable, "-I", "-S", str(self.root / "worker.py"), str(self.root)]}},
            "actions": {"one": {"writer": "cpu"}}}))
        self.keep()
        self.supervisor, self.more = None, {}
        test.addCleanup(self.off)

    def keep(self):
        """What `spool service start queue work` writes. That also needs a system that starts it."""
        order = {"args": ["queue", "work"], "seconds": 14400, "folder": str(self.root),
                 "pool": str(self.pool), "path": os.environ["PATH"], "stops": 0, "turn": 1}
        (self.root / ".spool").mkdir(exist_ok=True)
        (self.root / ".spool/service.json").write_text(
            json.dumps({"version": 1, "program": SPOOL, "commands": {"queue": order}}))

    def environment(self, **more):
        kept = {name: value for name, value in os.environ.items() if not name.startswith("SPOOL_")}
        return {**kept, "HOME": str(self.root / "home"), "XDG_CONFIG_HOME": str(self.root / "config"),
                "SPOOL_TEST_TURNS": str(PACE), **self.more, **more}

    def spool(self, *args, refused=False, **more):
        out = subprocess.run([SPOOL, "--pool", str(self.pool), "--json", *args], cwd=self.root,
                             env=self.environment(**more), capture_output=True, text=True, timeout=30)
        assert refused == (out.returncode != 0), out.stdout + out.stderr
        assert TOKEN not in out.stdout + out.stderr
        return out.stderr if refused else json.loads(out.stdout)

    def add(self, name):
        folder = self.root / name
        folder.mkdir()
        file = "job-" + name
        (folder / file).write_text("not yet\n")
        check = f"raise SystemExit(open({file!r}).read() != 'ok\\n')"
        (folder / "mission.json").write_text(json.dumps({
            "version": 1, "family": "repair", "goal": "Make it ok.", "root": ".", "files": [file],
            "writable": [file], "budget": 2, "timeout_ms": 60_000, "verify": [sys.executable, "-c", check]}))
        self.spool("queue", "add", f"{name}/mission.json", "--id", name)

    def on(self):
        self.supervisor = subprocess.Popen(
            [SPOOL, "--pool", str(self.pool), "service", "run"], cwd=self.root,
            env=self.environment(), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def processes(self):
        rows = subprocess.run(["ps", "-A", "-o", "pid=,ppid="], capture_output=True, text=True, check=True)
        parents = [tuple(map(int, row.split())) for row in rows.stdout.splitlines()]
        found = [self.supervisor.pid]
        for one in found:
            found += [pid for pid, parent in parents if parent == one]
        return found

    def tell(self, sign):
        for pid in self.processes():
            try:
                os.kill(pid, sign)
            except ProcessLookupError:
                pass

    def off(self):
        if self.supervisor and self.supervisor.poll() is None:
            self.tell(signal.SIGKILL)
            self.supervisor.wait()

    def calls(self):
        file = self.root / "calls"
        return [name[4:] for name in file.read_text().split()] if file.exists() else []

    def jobs(self):
        return {job["id"]: job["status"] for job in self.spool("queue", "status")["jobs"]}

    def says(self):
        # There is no turn before the supervisor is there.
        return self.spool("service", "status").get("turn", {}).get("says", "")


@unittest.skipUnless(SPOOL and os.name == "posix" and shutil.which("node"), "needs an engine, Node and signals")
class StandbyTests(unittest.TestCase):
    maxDiff = None

    def setUp(self):
        self.lease = subprocess.Popen(
            ["node", str(ROOT / "cloudflare/stand-in.mjs")], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            env={**os.environ, "SPOOL_LEASE_TOKEN": TOKEN, "SPOOL_TEST_TURNS": str(PACE)}, text=True)
        self.addCleanup(self.gone)
        self.url = "http://127.0.0.1:" + self.lease.stdout.readline().strip()
        self.laptop, self.standby = Computer(self), Computer(self)
        first = self.laptop.spool("cloud", "standby", self.url, SPOOL_LEASE_TOKEN=TOKEN)
        self.assertEqual(first["host"], "laptop")
        self.assertIn(f"spool cloud standby {self.url} --for {first['name']}", first["summary"])
        second = self.standby.spool("cloud", "standby", self.url, "--for", first["name"], SPOOL_LEASE_TOKEN=TOKEN)
        self.assertEqual(second["host"], "standby")
        self.name = first["name"]

    def gone(self):
        self.lease.kill()
        self.lease.communicate()

    def until(self, what, true, seconds=40):
        end = time.monotonic() + seconds
        while not true():
            if time.monotonic() > end:
                sides = {side: (one.calls(), (one.root / ".spool/service.log").read_text()[-3000:])
                         for side, one in (("laptop", self.laptop), ("standby", self.standby))}
                self.fail(f"waited for {what}: {json.dumps(sides, indent=1)}")
            time.sleep(.1)

    def test_a_standby_goes_on_while_the_laptop_sleeps_and_gives_the_work_back(self):
        laptop, standby = self.laptop, self.standby
        laptop.add("first")
        laptop.on()
        self.until("the first job", lambda: laptop.jobs()["first"] == "verified")
        (laptop.root / "hold").touch()
        laptop.add("second")
        self.until("the second job", lambda: "second" in laptop.calls())
        laptop.add("third")
        standby.on()
        self.until("both to be there", lambda: "goes on once it is quiet" in standby.says())
        time.sleep(2)
        self.assertEqual(standby.calls(), [], "the laptop is there")
        # What the app and the leader say about it.
        seen = standby.spool("status")
        self.assertIn("goes on once it is quiet", seen["queue"]["kept"]["waits"])
        self.assertEqual(seen["next"], "other_computer")
        self.assertNotIn("waits", laptop.spool("status")["queue"]["kept"])

        laptop.tell(signal.SIGSTOP)
        # The laptop has the only place with its open call. That is over a minute after it left.
        self.until("the standby", lambda: sorted(standby.calls()) == ["second", "third"])
        self.until("both jobs", lambda: set(standby.jobs().values()) == {"verified"})

        # It wakes up in the middle of its second job, and must not begin with the third.
        laptop.tell(signal.SIGCONT)
        time.sleep(2)
        (laptop.root / "hold").unlink()
        self.until("the way back", lambda: laptop.jobs()["third"] == "verified")
        self.assertEqual(laptop.jobs(), {"first": "verified", "second": "verified", "third": "verified"})
        laptop.add("fourth")
        self.until("the laptop to go on", lambda: laptop.jobs()["fourth"] == "verified")
        self.assertEqual(laptop.calls(), ["first", "second", "fourth"])
        self.assertEqual(len(standby.calls()), 2)
        self.assertIn("This computer works", laptop.says())
        laptop.spool("queue", "pause")
        self.until("the word of the pause", lambda: "The queue is paused" in laptop.says())
        laptop.spool("queue", "resume")
        self.until("the end of that", lambda: "paused" not in laptop.says())

        # Without the lease nobody can know who works, so nobody begins.
        self.gone()
        time.sleep(PACE + 1)
        laptop.add("fifth")
        time.sleep(3)
        self.assertEqual(laptop.jobs()["fifth"], "queued")

    def test_a_standby_that_cannot_take_over_does_not_keep_the_laptop_out(self):
        laptop, standby = self.laptop, self.standby
        # Two queues that have nothing in common are never mixed.
        standby.add("other")
        laptop.add("first")
        laptop.on()
        self.until("the first job", lambda: laptop.jobs()["first"] == "verified")
        standby.on()
        self.until("both to be there", lambda: "goes on once it is quiet" in standby.says())
        laptop.tell(signal.SIGSTOP)
        self.until("the standby", lambda: "none that it shares" in standby.says())
        self.assertEqual(standby.calls(), [])
        laptop.tell(signal.SIGCONT)
        self.until("the end of its turn", lambda: "The standby finishes" in laptop.says())
        laptop.add("second")
        self.until("the laptop", lambda: laptop.jobs()["second"] == "verified")
        self.assertEqual(laptop.calls(), ["first", "second"])

    def test_a_laptop_that_a_person_stopped_is_not_replaced(self):
        laptop, standby = self.laptop, self.standby
        (laptop.root / "hold").touch()
        laptop.on()
        laptop.add("first")
        self.until("the first job", lambda: laptop.calls() == ["first"])
        laptop.add("second")
        standby.on()
        self.until("both to be there", lambda: "goes on once it is quiet" in standby.says())
        laptop.spool("service", "stop")
        time.sleep(2)
        (laptop.root / "hold").unlink()
        self.until("the end of the laptop", lambda: laptop.supervisor.poll() is not None)
        time.sleep(40 / PACE)
        self.assertEqual(standby.calls(), [])
        self.assertEqual(laptop.jobs(), {"first": "verified", "second": "queued"})

        # Once the laptop shares its queue no more, both are on their own.
        self.assertFalse(laptop.spool("cloud", "standby", "--off")["shared"])
        self.assertEqual(list((laptop.root / "config/spool").glob("lease-*")), [])

    def asleep(self):
        """The laptop sleeps in the middle of its second job, and the standby has begun with it."""
        laptop, standby = self.laptop, self.standby
        laptop.add("first")
        laptop.on()
        self.until("the first job", lambda: laptop.jobs()["first"] == "verified")
        standby.on()
        self.until("both to be there", lambda: "goes on once it is quiet" in standby.says())
        (laptop.root / "hold").touch()
        (standby.root / "hold").touch()
        laptop.add("second")
        self.until("the second job", lambda: "second" in laptop.calls())
        # Until the lease has that job.
        time.sleep(3 * 5 / PACE)
        laptop.tell(signal.SIGSTOP)
        self.until("the standby", lambda: standby.calls() == ["second"])

    def tell_lease(self, **words):
        ask = Request(f"{self.url}/lease/{self.name}", json.dumps(words).encode(), {"Authorization": "Bearer " + TOKEN})
        with urlopen(ask, timeout=5) as answer:
            return json.load(answer)

    def test_what_a_stopped_standby_did_last_is_not_done_again(self):
        self.asleep()
        laptop, standby = self.laptop, self.standby
        # What it does is not at the laptop yet, so neither of them leaves now.
        self.assertIn("the other computer works", laptop.spool("cloud", "standby", "--off", refused=True))
        self.assertIn("this computer has the queue", standby.spool("cloud", "standby", "--off", refused=True))

        def spoke():
            return self.tell_lease(op="status")["last_beat"]

        standby.spool("service", "stop")
        # The job ends right after its computer spoke to the lease, and the shift before it does again.
        last = spoke()
        self.until("the next beat", lambda: spoke() != last)
        time.sleep(.1)
        (standby.root / "hold").unlink()
        self.until("the end of the standby", lambda: standby.supervisor.poll() is not None)
        self.assertEqual(standby.jobs()["second"], "verified")
        # The laptop starts again, as after a night without power.
        laptop.off()
        (laptop.root / "hold").unlink()
        laptop.on()
        self.until("the result of the standby", lambda: laptop.jobs()["second"] == "verified")
        self.assertEqual(laptop.calls(), ["first", "second"])
        self.until("the queue at the laptop", lambda: "This computer works" in laptop.says())
        self.assertFalse(standby.spool("cloud", "standby", "--off")["shared"])
        # Without the lease nobody can know, and it goes on as somebody says.
        self.gone()
        self.assertFalse(laptop.spool("cloud", "standby", "--off")["shared"])

    def test_a_standby_ends_its_work_when_a_person_stops_the_laptop(self):
        self.asleep()
        laptop, standby = self.laptop, self.standby
        standby.add("third")
        laptop.tell(signal.SIGCONT)
        laptop.spool("service", "stop")
        (laptop.root / "hold").unlink()
        self.until("the end of the laptop", lambda: laptop.supervisor.poll() is not None)
        self.until("the word of it", lambda: "ended the work on the laptop" in standby.says())
        time.sleep(2)
        (standby.root / "hold").unlink()
        self.until("the end of its turn", lambda: "leaves it alone, too" in standby.says())
        time.sleep(40 / PACE)
        self.assertEqual(standby.jobs(), {"first": "verified", "second": "verified", "third": "queued"})

        # Whoever starts the laptop again gets all of it. It is there before it can take over, and the
        # standby must not begin again in between.
        for _ in range(12):
            self.tell_lease(op="beat", host="laptop", works=True)
            time.sleep(.25)
        self.assertEqual(standby.calls(), ["second"])
        laptop.keep()
        laptop.on()
        self.until("both jobs", lambda: laptop.jobs().get("third") == "verified")
        self.assertEqual(laptop.jobs()["second"], "verified")
        self.assertEqual(standby.calls(), ["second"])

    def test_a_second_standby_waits_until_the_first_is_gone(self):
        laptop, first, second = self.laptop, self.standby, Computer(self)
        laptop.add("one")
        laptop.on()
        self.until("the first job", lambda: laptop.jobs()["one"] == "verified")
        first.on()
        self.until("both to be there", lambda: "goes on once it is quiet" in first.says())
        join = ["cloud", "standby", self.url, "--for", self.name]
        said = second.spool(*join, refused=True, SPOOL_LEASE_TOKEN=TOKEN)
        self.assertIn("another computer is the standby of this queue", said)

        # The first one is off for a while, and its place is free.
        first.off()
        time.sleep(30 / PACE)
        second.spool(*join, SPOOL_LEASE_TOKEN=TOKEN)
        second.on()
        self.until("the second standby", lambda: "goes on once it is quiet" in second.says())
        first.on()
        self.until("the word of it", lambda: "another computer is the standby" in first.says())
        (laptop.root / "hold").touch()
        laptop.add("two")
        self.until("the next job", lambda: "two" in laptop.calls())
        time.sleep(3 * 5 / PACE)
        laptop.tell(signal.SIGSTOP)
        self.until("the work of the second standby", lambda: second.jobs().get("two") == "verified")
        self.assertEqual((first.calls(), second.calls()), ([], ["two"]))

    def test_a_new_computer_with_a_copy_goes_on_once_the_old_one_is_gone(self):
        old, new = self.laptop, Computer(self)
        old.add("one")
        old.on()
        self.until("the first job", lambda: old.jobs()["one"] == "verified")
        # What somebody copies who moves: the queue, and what is kept about the lease.
        for part in ("queue", "runs", "capacity.json"):
            kept = old.root / ".spool" / part
            (shutil.copytree if kept.is_dir() else shutil.copy)(kept, new.root / ".spool" / part)
        new.spool("cloud", "standby", self.url, SPOOL_LEASE_TOKEN=TOKEN)
        [mine], [theirs] = [list((one.root / "config/spool").glob("lease-*")) for one in (new, old)]
        shutil.copy(theirs, mine)
        old.add("two")
        self.until("the second job", lambda: old.jobs()["two"] == "verified")
        new.on()
        self.until("the word of it", lambda: "another computer is the laptop" in new.says())
        self.assertFalse(new.spool("service", "status")["turn"]["works"])
        new.add("three")
        time.sleep(30 / PACE)
        self.assertEqual(new.calls(), [])

        old.spool("service", "stop")
        self.until("the new computer", lambda: new.jobs().get("three") == "verified")
        self.assertEqual(new.jobs(), {"one": "verified", "two": "verified", "three": "verified"})
        self.assertEqual((old.calls(), new.calls()), (["one", "two"], ["three"]))

    def test_who_only_signed_in_waits_for_nobody(self):
        alone = Computer(self)
        alone.more = {"SPOOL_CLOUD_URL": self.url}
        home = alone.root / "config/spool"
        home.mkdir(parents=True)
        (home / "cloud.json").write_text(json.dumps({"token": TOKEN, "factory_id": "alone"}))
        # The stand-in is no site, so it has no answer to this. The network can be away, too.
        alone.add("first")
        alone.on()
        self.until("the job", lambda: alone.jobs()["first"] == "verified")
        self.assertTrue(alone.spool("service", "status")["turn"]["works"])


if __name__ == "__main__":
    unittest.main()
