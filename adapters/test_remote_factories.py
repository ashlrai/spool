"""Offline fixtures for remote_factories. No network, no real account,
nothing outside a temporary folder: a stand-in answers in place of SSH."""

import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import unittest
from unittest.mock import patch

import remote_factories as rf


GOOD = {"counts": {"queued": 2, "running": 1}, "units": 3,
        "paused": False, "consumer_active": True, "unreadable": []}
OTHER = {"counts": {"queued": 5}, "units": 5,
         "paused": True, "consumer_active": False, "unreadable": ["job-7"]}
OLD = {"counts": {"queued": 7, "held": 1}, "units": 8,
       "paused": False, "consumer_active": True, "unreadable": 0,
       "read_at": "2026-01-01T00:00:00+00:00"}


class Out:
    def __init__(self, stdout="", returncode=0):
        self.stdout, self.returncode = stdout, returncode


class FakeSSH:
    """The stand-in for SSH: keyed answers per computer, every argv recorded."""

    def __init__(self, answers, delay=0):
        self.answers, self.delay, self.calls = answers, delay, []

    def __call__(self, argv, timeout):
        self.calls.append(list(argv))
        host = argv[-2]
        if self.delay:
            time.sleep(self.delay)
        answer = self.answers.get(host, Out(""))
        if isinstance(answer, BaseException):
            raise answer
        return answer

    def commands(self):
        return [call[-1] for call in self.calls]


class Base(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.config = self.root / "remote-factories.json"
        self.readings = self.root / rf.READINGS

    def write_config(self, factories):
        self.config.write_text(json.dumps({"factories": factories}),
                               encoding="utf-8")

    def write_readings(self, **key_values):
        self.readings.write_text(json.dumps(key_values), encoding="utf-8")

    def rows(self, fake):
        with patch.object(rf, "invoke", fake):
            return rf.report(self.config)["factories"]


class OneList(Base):
    def setUp(self):
        super().setUp()
        self.factories = [
            {"host": "mini", "pool": "/home/mini/factory"},
            {"host": "studio", "pool": "/srv/spool/pool"},
            {"host": "slow", "pool": "/home/slow/pool"},
            {"host": "weird", "pool": "/home/weird/pool"},
        ]
        self.write_config(self.factories)

    @unittest.skipUnless(os.environ.get("SPOOL_BIN"), "set SPOOL_BIN for the real queue")
    def test_every_field_of_the_real_answer_is_read(self):
        spool = Path(os.environ["SPOOL_BIN"]).resolve(strict=True)
        with tempfile.TemporaryDirectory() as home:
            pool = Path(home) / "pool.json"
            pool.write_text(json.dumps({
                "version": 1, "default": "solo", "groups": {"offline": {"billing": "local", "slots": 1}},
                "resources": {"worker": {"group": "offline", "command": ["never-run"], "units": 1, "context_bytes": 8192}},
                "actions": {"solo": {"writer": "worker"}}}))
            # The remote command, without the PATH of the other computer.
            words = rf.remote_command(home).partition("exec spool ")[2].split()
            done = subprocess.run([spool, *words], capture_output=True, encoding="utf-8", timeout=30, env={**os.environ, "HOME": home})
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(rf.read_counts(done.stdout),
                         {"counts": {}, "units": 0, "unreadable": 0, "paused": False, "consumer_active": False})

    def test_two_factories_one_timeout_one_unreadable_in_one_list(self):
        fake = FakeSSH({
            "mini": Out(json.dumps(GOOD)),
            "studio": Out("Welcome\n\n* Ask us first.\n" + json.dumps(OTHER, indent=2)),  # As its shell greets.
            "slow": subprocess.TimeoutExpired("ssh", 15),
            "weird": Out("this is not a report"),
        })
        rows = self.rows(fake)
        self.assertEqual(len(rows), 4)

        mini, studio, slow, weird = rows
        for row in (mini, studio):
            self.assertEqual(row["state"], "ok")
        self.assertEqual(mini["computer"], "mini")
        self.assertEqual(mini["factory"], "factory")
        self.assertEqual(studio["factory"], "pool")
        self.assertEqual(mini["counts"], {"queued": 2, "running": 1})
        self.assertEqual(studio["counts"], {"queued": 5})
        self.assertEqual(mini["units"], 3)
        self.assertIs(mini["paused"], False)
        self.assertIs(studio["paused"], True)
        self.assertEqual((mini["unreadable"], studio["unreadable"]), (0, 1))
        self.assertTrue(mini["read_at"])

        self.assertEqual(slow["state"], "unknown")
        self.assertEqual(slow["reason"], "timeout")
        self.assertEqual(weird["state"], "unknown")
        self.assertEqual(weird["reason"], "unreadable")

    def test_the_unknown_ones_keep_their_earlier_reading(self):
        self.write_readings(**{"slow|/home/slow/pool": OLD,
                               "weird|/home/weird/pool": OLD})
        fake = FakeSSH({
            "mini": Out(json.dumps(GOOD)),
            "studio": Out(json.dumps(OTHER)),
            "slow": subprocess.TimeoutExpired("ssh", 15),
            "weird": Out("<html>proxy error</html>"),
        })
        rows = self.rows(fake)
        for row in rows[2:]:
            self.assertEqual(row["state"], "unknown")
            # The last good reading stands, never a zero.
            self.assertEqual(row["counts"], {"queued": 7, "held": 1})
            self.assertEqual(row["units"], 8)
            self.assertEqual(row["read_at"], "2026-01-01T00:00:00+00:00")

    def test_a_computer_that_never_answered_shows_no_numbers(self):
        fake = FakeSSH({"slow": subprocess.TimeoutExpired("ssh", 15)})
        self.write_config([{"host": "slow", "pool": "/home/slow/pool"}])
        (row,) = self.rows(fake)
        self.assertEqual(row["state"], "unknown")
        self.assertIsNone(row["counts"])
        self.assertIsNone(row["read_at"])

    def test_only_a_computer_that_ssh_did_not_reach_is_unreachable(self):
        self.write_config([{"host": "mini", "pool": "/home/mini/factory"}])
        for code, reason in ((255, "unreachable"), (127, "no_spool"), (1, "refused"), (126, "refused")):
            (row,) = self.rows(FakeSSH({"mini": Out("", code)}))
            self.assertEqual((row["state"], row["reason"]), ("unknown", reason), code)

    def test_a_good_reading_is_kept_for_the_next_call(self):
        self.write_config([{"host": "mini", "pool": "/home/mini/factory"}])
        (row,) = self.rows(FakeSSH({"mini": Out(json.dumps(GOOD))}))
        when = row["read_at"]
        (row,) = self.rows(FakeSSH({"mini": Out("gone")}))
        self.assertEqual(row["state"], "unknown")
        self.assertEqual(row["counts"], GOOD["counts"])
        self.assertEqual(row["read_at"], when)


class NothingButFixedReads(Base):
    def test_an_alias_or_folder_of_shell_shape_runs_nothing(self):
        self.write_config([
            {"host": "-oProxyCommand=evil", "pool": "/home/a/pool"},
            {"host": "mini", "pool": "/home/a/pool; rm -rf /"},
            {"host": "mini", "pool": "/home/a/$(whoami)"},
            {"host": "mini", "pool": "/home/a/pool with space"},
            {"host": "good", "pool": "/home/good/pool"},
        ])
        fake = FakeSSH({"good": Out(json.dumps(GOOD))})
        rows = self.rows(fake)

        for row in rows[:4]:
            self.assertEqual(row["state"], "invalid")
        self.assertEqual(rows[4]["state"], "ok")
        # SSH was asked once, for the good entry alone.
        self.assertEqual(len(fake.calls), 1)
        argv = fake.calls[0]
        self.assertEqual(argv[:len(rf.SSH)], rf.SSH)
        self.assertIn("-oBatchMode=yes", argv)
        self.assertIn("-oControlMaster=no", argv)
        self.assertEqual(argv[-2], "good")
        self.assertEqual(argv[-1],
                         rf.remote_command("/home/good/pool"))
        self.assertTrue(argv[-1].endswith("queue status --json --all"))
        self.assertIn("--pool /home/good/pool/pool.json", argv[-1])

    def test_every_command_sent_is_the_one_read(self):
        self.write_config([
            {"host": "a", "pool": "/home/a/one"},
            {"host": "b", "pool": "/home/b/two"},
        ])
        fake = FakeSSH({"a": Out(json.dumps(GOOD)),
                        "b": Out(json.dumps(OTHER))})
        self.rows(fake)
        self.assertEqual(
            sorted(fake.commands()),
            sorted([rf.remote_command("/home/a/one"),
                    rf.remote_command("/home/b/two")]))


class TheList(Base):
    def test_entries_the_owner_miswrote_are_named_not_run(self):
        self.write_config([
            {"host": "mini"},                       # no pool
            {"pool": "/home/a/pool"},               # no host
            {"host": "mini", "pool": "relative"},   # not absolute
            {"host": "mini", "pool": "/x", "timeout": 999},
            42,
        ])
        fake = FakeSSH({})
        rows = self.rows(fake)
        for row in (rows[0], rows[2]):
            self.assertEqual(row["reason"], "pool is the folder of the factory there, such as ~/spool-home")
        self.assertEqual(len(rows), 5)
        for row in rows:
            self.assertEqual(row["state"], "invalid")
        self.assertEqual(fake.calls, [])

    def test_reads_run_side_by_side(self):
        hosts = [{"host": f"h{i}", "pool": f"/home/h{i}/pool"}
                 for i in range(4)]
        self.write_config(hosts)
        fake = FakeSSH({f"h{i}": Out(json.dumps(GOOD)) for i in range(4)},
                       delay=0.25)
        began = time.monotonic()
        rows = self.rows(fake)
        self.assertLess(time.monotonic() - began, 0.7)  # not 4 x 0.25
        self.assertEqual(len(rows), 4)
        self.assertEqual(len(fake.calls), 4)

    def test_an_empty_or_missing_list_still_prints_a_list(self):
        missing = self.rows(FakeSSH({}))
        self.assertEqual(missing, [])
        self.config.write_text("not json", encoding="utf-8")
        self.assertEqual(self.rows(FakeSSH({})), [])
        self.config.write_text(json.dumps({"other": []}), encoding="utf-8")
        self.assertEqual(self.rows(FakeSSH({})), [])


if __name__ == "__main__":
    unittest.main()
