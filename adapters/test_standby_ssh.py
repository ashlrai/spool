"""Two computers with one queue, and the second one keeps the lease. The laptop reaches it over SSH.

Both run the real supervisor and the real lease, with a made-up worker and a quicker clock, and a
stand-in for `ssh`. No network."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest

from test_standby import PACE, SPOOL, Computer, Pair
import together

# Another computer over SSH. `there` says for each name what `ssh` finds. Once `cut` is there nothing
# comes through any more, and nobody hears of that: neither side of an open line ends.
SSH = r'''#!PYTHON
import json, os, subprocess, sys, threading, time
from pathlib import Path
net = Path(NET)
args = sys.argv[1:]
at = args.index("--")
host, command = args[at + 1:]
with open(net / "asked", "a") as asked:
    print(json.dumps(sys.argv[1:]), file=asked)
there = json.loads((net / "there").read_text()).get(host)
cut = (net / "cut").exists
if there is None or cut() or "-oBatchMode=yes" not in args[:at]:
    sys.exit(255)
child = subprocess.Popen(["sh", "-c", command], env=there, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                         stderr=subprocess.DEVNULL)
def pass_on(source, to):
    while some := os.read(source, 65536):
        while cut():
            time.sleep(60)
        os.write(to, some)
    os.close(to)
threading.Thread(target=pass_on, args=(0, child.stdin.fileno()), daemon=True).start()
pass_on(child.stdout.fileno(), 1)
code = child.wait()
sys.stdout = None
os._exit(code)
'''


class OverSsh(Pair):
    """The lease is on the standby, and the laptop reaches it over SSH."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.net = Path(folder.name).resolve()
        # One call of a laptop that is gone can keep its place, and the next job still begins.
        self.laptop, self.standby = Computer(self), Computer(self, slots=2)
        self.reach(desk=self.standby)
        ssh = self.net / "bin/ssh"
        ssh.parent.mkdir()
        ssh.write_text(SSH.replace("PYTHON", sys.executable).replace("NET", repr(str(self.net)), 1))
        ssh.chmod(0o755)
        self.laptop.more = {"PATH": f"{ssh.parent}:{os.environ['PATH']}"}
        self.put(self.standby, SPOOL)

    def reach(self, **hosts):
        (self.net / "there").write_text(json.dumps({name: one.environment() for name, one in hosts.items()}))

    def put(self, computer, program):
        place = computer.root / "home/.local/bin/spool"
        place.parent.mkdir(parents=True, exist_ok=True)
        place.unlink(missing_ok=True)
        place.symlink_to(Path(program).resolve())

    def cut(self):
        (self.net / "cut").touch()

    def mend(self):
        (self.net / "cut").unlink()

    def share(self):
        first = self.laptop.spool("cloud", "standby", "ssh:desk")
        self.assertEqual(first["host"], "laptop")
        self.assertIn(f"On desk, in the folder with the same pool: spool cloud standby --for {first['name']}",
                      first["summary"])
        second = self.standby.spool("cloud", "standby", "--for", first["name"])
        self.assertEqual((second["host"], second["holder"]), ("standby", "laptop"))
        self.lease = self.standby.root / "config/spool/leases" / first["name"]
        return first["name"]

    def both(self):
        """The laptop works, and the standby waits."""
        self.share()
        self.laptop.add("first")
        self.laptop.on()
        self.until("the first job", lambda: self.laptop.jobs()["first"] == "verified")
        self.standby.on()
        self.until("both to be there", lambda: "goes on once it is quiet" in self.standby.says()
                   and "goes on once it is quiet" in self.laptop.says())

    def stopped(self):
        """The laptop starts nothing more. Its supervisor looks twice a second whether it may."""
        self.until("the laptop to stop", lambda: not self.laptop.turn()["works"])
        time.sleep(2)


@unittest.skipUnless(SPOOL and os.name == "posix", "needs an engine in SPOOL_BIN and signals")
class OverSshTests(OverSsh):
    def fails(self, computer, *args):
        out = subprocess.run([SPOOL, "--pool", str(computer.pool), "--json", "cloud", "standby", *args],
                             cwd=computer.root, env=computer.environment(), stdin=subprocess.DEVNULL,
                             capture_output=True, text=True, timeout=15)
        self.assertEqual((out.returncode, out.stdout), (2, ""), out.stderr)
        return json.loads(out.stderr)["error"]

    def test_what_is_wrong_on_the_way_there_is_a_sentence(self):
        laptop, standby = self.laptop, self.standby
        for odd in ("ssh:", "ssh:my desk", "ssh:-oProxyCommand=touch", "ssh:desk;touch", "ssh:me@desk"):
            self.assertIn("~/.ssh/config", self.fails(laptop, odd), odd)
        self.assertFalse((self.net / "asked").exists())
        self.assertIn("Say there: spool cloud standby --for NAME", self.fails(laptop, "ssh:desk", "--for", "abc"))
        # No such computer, a key that is missing or one it does not know: `ssh` says 255 for each.
        self.assertIn("ssh -oBatchMode=yes elsewhere true", self.fails(laptop, "ssh:elsewhere"))
        (standby.root / "home/.local/bin/spool").unlink()
        self.assertIn("finds no Spool on desk", self.fails(laptop, "ssh:desk"))
        old = standby.root / "old"
        old.write_text("#!/bin/sh\necho \"error: unrecognized subcommand 'serve'\" >&2\nexit 2\n")
        old.chmod(0o755)
        self.put(standby, old)
        self.assertIn("the Spool on desk is too old", self.fails(laptop, "ssh:desk"))
        self.assertEqual(list((laptop.root / "config").rglob("lease-*")), [])
        # What the settings of a shell print there is no answer.
        chatty = standby.root / "chatty"
        chatty.write_text(f"#!/bin/sh\necho Welcome\necho 7\nexec {SPOOL} \"$@\"\n")
        chatty.chmod(0o755)
        self.put(standby, chatty)
        self.share()
        for line in (self.net / "asked").read_text().splitlines():
            asked = json.loads(line)
            self.assertIn("-oStrictHostKeyChecking=yes", asked)
            self.assertRegex(asked[-1], r' spool lease serve \w+$')

    def test_each_laptop_has_a_lease_of_its_own(self):
        name = self.share()
        # Said twice it is the same one.
        self.assertEqual(self.share(), name)
        other = Computer(self)
        other.more = self.laptop.more
        second = other.spool("cloud", "standby", "ssh:desk")["name"]
        self.assertNotEqual(second, name)
        self.assertEqual({one.name for one in self.lease.parent.iterdir()} - {"lock"}, {name, second})
        self.assertEqual(self.lease.stat().st_mode & 0o777, 0o700)
        # A name with a slip in it is none, and nobody waits for a laptop that will never come.
        self.assertIn("On the laptop: spool cloud standby ssh:HOST", self.fails(self.standby, "--for", name[1:]))
        # The one there would go on as soon as this one is quiet.
        self.reach(desk=self.standby, mini=self.standby)
        self.assertIn("spool cloud standby --off", self.fails(self.laptop, "ssh:mini"))

    def test_an_end_while_the_standby_has_the_queue_loses_nothing(self):
        laptop, standby = self.laptop, self.standby
        for first, second, only in ((standby, laptop, "is only here. spool peer --checkpoint writes that for the laptop"),
                                    (laptop, standby, "is only there. spool peer --checkpoint writes that there")):
            self.share()
            standby.spool("lease", "claim", "--host", "standby")
            self.assertEqual(laptop.spool("lease", "status")["holder"], "standby")
            self.assertIn("the other computer works on this queue now", self.fails(laptop, "--off"))
            self.assertIn("the laptop does not have what it did", self.fails(standby, "--off"))
            self.assertTrue(self.lease.exists())
            # Nothing has worked there for long. Then a person can end it, and hears where the rest is.
            standby.spool("lease", "--at", "1", "claim", "--host", "standby")
            self.assertIn(only, first.spool("cloud", "standby", "--off")["summary"])
            self.assertFalse(self.lease.exists())
            self.assertNotIn("is only", second.spool("cloud", "standby", "--off")["summary"])

    def copy(self, old):
        """A new computer with a copy of the home folder and of the queue of that one."""
        new = Computer(self, slots=2)
        new.more = old.more
        shutil.copytree(old.root / "config", new.root / "config")
        for part in ("queue", "runs", "capacity.json"):
            kept = old.root / ".spool" / part
            if kept.exists():
                (shutil.copytree if kept.is_dir() else shutil.copy)(kept, new.root / ".spool" / part)
        # Its name comes from the folder of the project, which is another one only here.
        [kept] = (new.root / "config/spool").glob("lease-*.json")
        folder = hashlib.sha256(str(new.root / ".spool").encode()).hexdigest()[:12]
        kept.rename(kept.with_name(f"lease-{folder}.json"))
        return new

    def test_a_copy_of_the_laptop_waits_until_the_first_one_is_gone(self):
        self.share()
        old = self.laptop
        old.add("one")
        old.on()
        self.until("the first job", lambda: old.jobs()["one"] == "verified")
        new = self.copy(old)
        self.assertIn("another computer is the laptop of this queue", self.fails(new, "ssh:desk"))
        old.add("two")
        self.until("the second job", lambda: old.jobs()["two"] == "verified")
        new.on()
        self.until("the word of it", lambda: "another computer is the laptop" in new.says())
        self.assertFalse(new.turn()["works"])
        new.add("three")
        time.sleep(30 / PACE)
        self.assertEqual(new.calls(), [])
        # It can go on alone, and the lease stays with the other one.
        other = self.copy(old)
        self.assertIn("Say the same on the other one", other.spool("cloud", "standby", "--off")["summary"])
        self.assertTrue(self.lease.exists())

        old.spool("service", "stop")
        self.until("the new one", lambda: new.jobs().get("three") == "verified")
        self.assertEqual(new.jobs(), {"one": "verified", "two": "verified", "three": "verified"})
        self.assertEqual((old.calls(), new.calls()), (["one", "two"], ["three"]))

    def test_a_copy_of_the_standby_does_nothing_before_the_laptop_speaks_to_it(self):
        self.both()
        laptop, old = self.laptop, self.standby
        new = self.copy(old)
        self.put(new, SPOOL)
        self.assertIn("a copy of one on another computer", self.fails(new, "--for", self.lease.name))
        new.on()
        self.until("the word of it", lambda: "a copy of one on another computer" in new.says())
        time.sleep(30 / PACE)
        self.assertFalse(new.turn()["works"])
        self.assertIn("This computer works", laptop.says())

        # It takes the place of the old one, under the same name.
        old.off()
        self.cut()
        time.sleep(2 * 5 / PACE)
        self.reach(desk=new)
        self.mend()
        self.until("both to be there", lambda: "goes on once it is quiet" in new.says())
        laptop.add("second")
        self.until("the second job", lambda: laptop.jobs()["second"] == "verified")
        (laptop.root / "hold").touch()
        laptop.add("third")
        self.until("the third job", lambda: "third" in laptop.calls())
        time.sleep(3 * 5 / PACE)
        laptop.off()
        self.until("the new standby", lambda: new.jobs().get("third") == "verified")
        self.assertEqual((old.calls(), new.calls()), ([], ["third"]))

    def test_a_laptop_whose_standby_never_began_waits_for_nobody(self):
        self.share()
        laptop = self.laptop
        laptop.on()
        self.until("its turn", lambda: "No second one was there yet" in laptop.says())
        self.cut()
        time.sleep(40 / PACE)
        laptop.add("one")
        self.until("the job", lambda: laptop.jobs()["one"] == "verified")

    def test_a_standby_goes_on_when_the_laptop_dies_and_gives_the_work_back(self):
        laptop, standby = self.laptop, self.standby
        for secret in ("remote.json", "vault.json"):
            (laptop.root / ".spool" / secret).write_text("never-to-travel")
        self.both()
        (laptop.root / "hold").touch()
        laptop.add("second")
        self.until("the second job", lambda: "second" in laptop.calls())
        laptop.add("third")
        time.sleep(3 * 5 / PACE)
        self.assertEqual(standby.calls(), [], "the laptop is there")

        self.cut()
        laptop.off()
        gone = time.time()
        # The job that waited goes on within half a minute. The one that was under way follows a
        # minute later.
        self.until("the next job", lambda: standby.calls())
        self.assertEqual(standby.calls(), ["third"])
        self.assertLess(standby.starts()[0] - gone, 30 / PACE + 4)
        self.until("both jobs", lambda: set(standby.jobs().values()) == {"verified"})
        self.assertEqual(standby.calls(), ["third", "second"])
        self.assertIn("The laptop is away", standby.says())

        (laptop.root / "hold").unlink()
        self.mend()
        laptop.on()
        self.until("the way back", lambda: laptop.jobs()["third"] == "verified")
        self.assertEqual(laptop.jobs(), {"first": "verified", "second": "verified", "third": "verified"})
        laptop.add("fourth")
        self.until("the laptop to go on", lambda: laptop.jobs()["fourth"] == "verified")
        self.assertEqual(laptop.calls(), ["first", "second", "fourth"])
        self.assertEqual(standby.calls(), ["third", "second"])
        kept = "".join(path.read_text() for path in self.lease.rglob("*") if path.is_file())
        self.assertIn("job-second", kept)
        self.assertNotIn("never-to-travel", kept)

    def test_with_the_way_between_them_broken_only_one_starts_jobs(self):
        self.both()
        laptop, standby = self.laptop, self.standby
        # The laptop is awake and could work. Its line is dead, and nothing tells it.
        self.cut()
        self.stopped()
        laptop.add("here")
        self.assertIn("go on alone: spool cloud standby --off", laptop.says())
        self.until("the standby", lambda: "The laptop is away" in standby.says())
        standby.add("there")
        self.until("its job", lambda: standby.jobs()["there"] == "verified")
        time.sleep(2)
        self.assertEqual((laptop.calls(), laptop.jobs()["here"]), (["first"], "queued"))

        self.mend()
        self.until("the way back", lambda: laptop.jobs()["here"] == "verified")
        self.assertEqual(laptop.jobs()["there"], "verified")
        self.assertEqual((laptop.calls(), standby.calls()), (["first", "here"], ["there"]))
        self.assertLess(standby.starts()[0], laptop.starts()[1])

    def test_a_laptop_goes_on_alone_only_when_a_person_says_so(self):
        self.both()
        laptop, standby = self.laptop, self.standby
        (laptop.root / "hold").touch()
        laptop.add("second")
        self.until("the second job", lambda: "second" in laptop.calls())
        laptop.add("third")
        time.sleep(3 * 5 / PACE)
        # Somebody turns the standby off.
        self.cut()
        standby.off()
        self.stopped()
        (laptop.root / "hold").unlink()
        self.until("the end of what it began", lambda: laptop.jobs()["second"] == "verified")
        time.sleep(3)
        self.assertEqual(laptop.jobs()["third"], "queued")
        waits = laptop.spool("status")["queue"]["kept"]["waits"]
        self.assertIn("It may be at work on this queue, so nothing new starts here", waits)

        said = laptop.spool("cloud", "standby", "--off")
        self.assertFalse(said["shared"])
        self.assertIn("desk does not answer", said["summary"])
        self.until("the third job", lambda: laptop.jobs()["third"] == "verified")

        # The standby has two of these jobs in what it was sent last. It hears of the end first.
        standby.on()
        self.mend()
        self.until("the word of it", lambda: not self.lease.exists())
        time.sleep(40 / PACE)
        self.assertEqual(standby.calls(), [])
        self.assertIn("the laptop goes on alone, so nothing starts here", standby.says())
        self.assertEqual(laptop.calls(), ["first", "second", "third"])
        self.assertEqual(list((laptop.root / "config/spool").glob("lease-*")), [])
        # With both there, one word on the laptop is enough.
        self.assertIn("no other one", laptop.spool("cloud", "standby", "--off")["summary"])

    def test_the_laptop_ends_it_at_once_if_the_standby_hears_that(self):
        self.both()
        laptop, standby = self.laptop, self.standby
        self.assertIn("desk leaves its queue alone", laptop.spool("cloud", "standby", "--off")["summary"])
        self.assertFalse(self.lease.exists())
        laptop.add("second")
        self.until("the second job", lambda: laptop.jobs()["second"] == "verified")
        laptop.off()
        time.sleep(40 / PACE)
        self.assertEqual(standby.calls(), [])

    def test_a_standby_that_starts_again_goes_on_with_its_turn(self):
        self.both()
        laptop, standby = self.laptop, self.standby
        # A clock that somebody sets there makes nobody quiet.
        book = self.lease / "lease.json"
        epoch = json.loads(book.read_text())["epoch"]
        end = time.monotonic() + 3
        while time.monotonic() < end:
            old = {**json.loads(book.read_text()), "last_beat": 1}
            (self.lease / "new").write_text(json.dumps(old))
            os.replace(self.lease / "new", book)
            time.sleep(.05)
        self.assertEqual(json.loads(book.read_text())["epoch"], epoch)
        # It was off for longer than the laptop may be quiet. The laptop still speaks first.
        standby.off()
        time.sleep(30 / PACE)
        standby.on()
        time.sleep(2)
        self.assertEqual(json.loads(book.read_text())["epoch"], epoch)

        self.cut()
        laptop.off()
        self.until("the standby", lambda: "The laptop is away" in standby.says())
        standby.off()
        standby.add("second")
        standby.on()
        self.until("the second job", lambda: standby.jobs()["second"] == "verified")
        self.assertEqual(standby.calls(), ["second"])

        # Half a file is no lease, and then nobody may guess.
        text = book.read_text()
        book.write_text(text[:len(text) // 2])
        self.until("the end of its turn", lambda: not standby.turn()["works"])
        # Its supervisor sees that up to half a second later, and its shift lets go once it heard of it.
        self.until("the end of its shift", lambda: not standby.spool("queue", "status")["consumer_active"])
        self.assertIn("Say spool cloud standby --off on both computers", standby.says())
        standby.add("third")
        time.sleep(3)
        self.assertEqual(standby.jobs()["third"], "queued")
        self.assertIn("shares its queue no more", standby.spool("cloud", "standby", "--off")["summary"])
        self.assertFalse(self.lease.exists())
        self.until("the third job", lambda: standby.jobs()["third"] == "verified")


def load_tests(loader, tests, pattern):
    return together.suite(tests)


if __name__ == "__main__":
    unittest.main()
