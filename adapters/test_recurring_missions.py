"""Recurring mission tests. No worker, verifier, provider or real account access."""

import contextlib
from datetime import datetime, timezone
import errno
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import recurring_missions


FAKE = r"""
import hashlib, json, sys
from pathlib import Path

root = Path(__file__).parent
def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

_, queue, action, *args = sys.argv
assert queue == "queue" and action in ("inspect", "add", "status")
first, rest = args[0], args[1:]
options = dict(zip(rest[::2], rest[1::2]))
pool = Path(options.pop("--pool"))
if action == "status":
    record = root / "jobs" / first
    if not record.exists():
        print(json.dumps({"version": 1, "error": f"there is no job called {first}"}), file=sys.stderr)
        sys.exit(2)
    print(json.dumps({"version": 1, **json.loads(record.read_text())}))
    sys.exit(0)
mission = Path(first)
if (root / "offline").exists():
    print(json.dumps({"version": 1, "error": "GitHub does not say that this repository is public. Leave `public` out of the mission"}), file=sys.stderr)
    sys.exit(2)
if "budget" not in json.loads(mission.read_text()):
    print(json.dumps({"docs": "x", "error": f"parse {mission}: missing field `budget`"}), file=sys.stderr)
    sys.exit(2)
with (root / "calls").open("a") as log:
    print(action, mission.name, file=log)
reply = dict(version=1, input_sha256=digest(mission), pool_sha256=digest(pool),
             definition_sha256=digest(mission))
if action == "add":
    job = options.pop("--id")
    for field in ("input", "pool", "definition"):
        if options.pop("--expect-" + field) != reply[field + "_sha256"]:
            sys.exit(17)
    record = root / "jobs" / job
    reply.update(id=job, accepted=True, duplicate=record.exists())
    record.write_text(json.dumps({"status": "queued", "input_sha256": digest(mission)}))
assert not options
print(json.dumps(reply))
"""

# 2026-12-30 is a Wednesday.
WEDNESDAY = datetime(2026, 12, 30, tzinfo=timezone.utc)


def epoch(day=30, hour=0, minute=0, second=0):
    return datetime(2026, 12, day, hour, minute, second, tzinfo=timezone.utc).timestamp()


class RecurringTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="PRIVATE space ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.spool = self.root / "spool"
        self.spool.write_text(f"#!{sys.executable}\n" + FAKE)
        self.spool.chmod(0o700)
        (self.root / "jobs").mkdir()
        self.pool = self.root / "pool.json"
        self.pool.write_text('{"version":1}')
        self.mission = self.root / "mission.json"
        self.mission.write_text('{"version":1,"goal":"PRIVATE","budget":1}')
        self.check = self.root / "check.py"
        self.check.write_text(
            "import sys\n"
            "from pathlib import Path\n"
            "root = Path(__file__).parent\n"
            "(root / 'precheck_calls').open('a').write('x')\n"
            "sys.exit(int((root / 'verdict').read_text()))\n"
        )
        self.verdict = self.root / "verdict"
        self.verdict.write_text("0")
        self.schedules = self.root / "schedules.json"
        self.state = self.root / "state.json"

    def write_schedules(self, **over):
        item = dict(
            name="tidy",
            enabled=True,
            mission=self.mission.name,
            mission_sha256=hashlib.sha256(self.mission.read_bytes()).hexdigest(),
            schedule=dict(kind="hourly", minute=15),
            daily_limit=4,
            grace_seconds=3600,
            precheck=[sys.executable, str(self.check)],
        )
        item.update(over)
        self.schedules.write_text(
            json.dumps(dict(version=1, schedules=[item]))
        )

    def app(self):
        return SimpleNamespace(
            spool=str(self.spool),
            pool=str(self.pool),
            schedules=self.schedules,
            state=self.state,
            folder=str(self.root),
            said={},
        )

    def tick(self, now, app=None):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            recurring_missions.tick(app or self.app(), now)
        return [json.loads(line) for line in out.getvalue().splitlines()]

    def adds(self):
        try:
            return self.root.joinpath("calls").read_text().count("add ")
        except FileNotFoundError:
            return 0

    def prechecks(self):
        try:
            return len(self.root.joinpath("precheck_calls").read_text())
        except FileNotFoundError:
            return 0

    def finish(self, landed=True):
        """The jobs pass. Once a change has landed, the files are others than the job began with."""
        for job in self.root.joinpath("jobs").iterdir():
            began = {} if landed else {"input_sha256": json.loads(job.read_text())["input_sha256"]}
            job.write_text(json.dumps({"status": "verified", **began}))

    def test_one_job_for_one_due_time(self):
        self.write_schedules()
        (event,) = self.tick(epoch(hour=9, minute=20))
        self.assertEqual(event["event"], "queued")
        self.assertEqual(event["id"], "tidy-2026-12-30-0915")
        self.assertEqual(self.adds(), 1)
        self.assertEqual(self.prechecks(), 1)

    def test_disabled_schedule_adds_nothing(self):
        self.write_schedules(enabled=False)
        (event,) = self.tick(epoch(hour=9, minute=20))
        self.assertEqual((event["event"], event["reason"]), ("skipped", "disabled"))
        self.assertEqual(self.adds(), 0)
        self.assertEqual(self.prechecks(), 0)
        self.assertFalse(self.state.exists())

    def test_failed_precheck_adds_nothing(self):
        self.verdict.write_text("1")
        self.write_schedules()
        (event,) = self.tick(epoch(hour=9, minute=20))
        self.assertEqual(
            (event["event"], event["reason"], event["code"]),
            ("skipped", "precheck_failed", 1),
        )
        self.assertEqual(self.adds(), 0)
        # The run is consumed: the same due time does not probe again.
        self.assertEqual(self.tick(epoch(hour=9, minute=40)), [])
        self.assertEqual(self.prechecks(), 1)

    def test_one_job_after_a_long_sleep(self):
        self.write_schedules()
        self.tick(epoch(hour=9, minute=20))
        self.finish()
        # The computer slept through the 10:15 and 11:15 times; 11:15 is still in grace.
        (event,) = self.tick(epoch(hour=11, minute=40))
        self.assertEqual(event["event"], "queued")
        self.assertEqual(self.adds(), 2)

    def test_missed_time_older_than_grace_is_skipped(self):
        self.write_schedules(
            schedule=dict(kind="daily", at="09:00", offset="Z"),
            grace_seconds=3600,
        )
        # The 09:00 run is over an hour old, so the missed time is skipped.
        (event,) = self.tick(epoch(hour=10, minute=20))
        self.assertEqual((event["event"], event["reason"]), ("skipped", "missed"))
        self.assertEqual(self.adds(), 0)

    def test_no_second_job_while_previous_runs(self):
        self.write_schedules()
        self.tick(epoch(hour=9, minute=20))
        (event,) = self.tick(epoch(hour=10, minute=20))
        self.assertEqual((event["event"], event["reason"]), ("skipped", "in_flight"))
        self.assertEqual(self.adds(), 1)
        # Once the first job ends, a later due time runs again.
        self.finish()
        (event,) = self.tick(epoch(hour=10, minute=30))
        self.assertEqual(event["event"], "queued")
        self.assertEqual(self.adds(), 2)

    def test_unknown_job_status_blocks_the_next_due(self):
        self.write_schedules()
        self.tick(epoch(hour=9, minute=20))
        (job,) = self.root.joinpath("jobs").iterdir()
        job.write_text("half of a rec")
        (event,) = self.tick(epoch(hour=10, minute=20))
        self.assertEqual((event["event"], event["reason"]), ("skipped", "uncertain"))
        self.assertEqual(self.adds(), 1)
        # But one that the queue does not have cannot run any more.
        job.unlink()
        (event,) = self.tick(epoch(hour=10, minute=21))
        self.assertEqual(event["event"], "queued")

    def slow(self, action, times=1):
        """The next calls of this kind end without an answer, `add` after it did its work."""
        real, left = subprocess.run, [times]

        def run(argv, **more):
            if argv[1:3] != ["queue", action] or not left[0]:
                return real(argv, **more)
            left[0] -= 1
            if action == "add" and times == 1:
                real(argv, **more)
            raise subprocess.TimeoutExpired(argv, 10)

        return patch.object(recurring_missions.subprocess, "run", run)

    def test_a_public_mission_waits_for_the_network_inside_grace(self):
        self.write_schedules(
            schedule=dict(kind="daily", at="09:00", offset="Z"),
            grace_seconds=3600,
        )
        (self.root / "offline").write_text("1")
        with contextlib.redirect_stderr(io.StringIO()):
            (event,) = self.tick(epoch(hour=9, minute=1))
        self.assertEqual((event["event"], event["reason"]), ("skipped", "submission_failed"))
        (self.root / "offline").unlink()
        (event,) = self.tick(epoch(hour=9, minute=20))
        self.assertEqual(event["event"], "queued")
        self.assertEqual(self.adds(), 1)

    def test_a_look_while_the_clock_was_ahead_does_not_stop_later_times(self):
        self.write_schedules(grace_seconds=3600)
        (event,) = self.tick(epoch(hour=11, minute=20))
        self.assertEqual(event["event"], "queued")
        self.finish()
        events = self.tick(epoch(hour=9, minute=20))
        self.assertEqual(
            [(event["event"], event.get("reason")) for event in events],
            [("skipped", "clock_ahead"), ("queued", None)],
        )
        self.assertEqual(self.adds(), 2)

    def test_a_short_grace_still_runs_on_the_first_look_after_due(self):
        self.write_schedules(
            schedule=dict(kind="daily", at="09:00", offset="Z"),
            grace_seconds=30,
        )
        (event,) = self.tick(epoch(hour=9, minute=0, second=45))
        self.assertEqual(event["event"], "queued")
        self.assertEqual(self.adds(), 1)

    def test_a_slow_queue_costs_no_run(self):
        self.write_schedules(daily_limit=1)
        with self.slow("inspect"):
            (event,) = self.tick(epoch(hour=9, minute=20))
            self.assertEqual((event["reason"], event["code"]), ("submission_failed", 124))
            # The next look is still in time for the same run.
            (event,) = self.tick(epoch(hour=9, minute=21))
        self.assertEqual(event["event"], "queued")
        self.assertEqual(self.tick(epoch(hour=9, minute=22)), [])
        self.assertEqual(self.adds(), 1)

    def test_a_job_whose_receipt_came_too_late_is_found(self):
        self.write_schedules()
        with self.slow("add"):
            self.tick(epoch(hour=9, minute=20))
            (event,) = self.tick(epoch(hour=9, minute=21))
        self.assertEqual(event["event"], "queued")
        self.assertEqual((self.adds(), self.prechecks()), (1, 1))
        # One that never got there does not keep the later ones away.
        self.finish()
        with self.slow("add", times=2):
            self.tick(epoch(hour=10, minute=20))
            self.tick(epoch(hour=10, minute=21))
        (event,) = self.tick(epoch(hour=11, minute=20))
        self.assertEqual(event["event"], "queued")
        self.assertEqual(self.adds(), 2)

    def test_a_computer_with_too_much_to_do_is_asked_again(self):
        self.write_schedules()
        real = subprocess.run
        with patch.object(recurring_missions.subprocess, "run", side_effect=OSError(errno.EMFILE, "full")):
            (event,) = self.tick(epoch(hour=9, minute=20))
        self.assertEqual(event["reason"], "precheck_error")
        self.assertIs(subprocess.run, real)
        (event,) = self.tick(epoch(hour=9, minute=21))
        self.assertEqual(event["event"], "queued")

    def test_a_mission_that_changes_during_the_precheck_is_not_added(self):
        self.write_schedules()
        other = '{"version":1,"goal":"PRIVATE edit","budget":1}'
        self.check.write_text(f"from pathlib import Path\nPath({str(self.mission)!r}).write_text({other!r})\n")
        (event,) = self.tick(epoch(hour=9, minute=20))
        self.assertEqual((event["reason"], event["mission_sha256"]), ("mission_changed", hashlib.sha256(other.encode()).hexdigest()))
        self.assertEqual(self.adds(), 0)
        # Once it is approved, the same run goes on.
        self.check.write_text("")
        self.write_schedules()
        (event,) = self.tick(epoch(hour=9, minute=30))
        self.assertEqual(event["event"], "queued")

    def test_a_late_start_after_midnight_counts_for_the_day_before(self):
        self.write_schedules(schedule=dict(kind="daily", at="23:10", offset="Z"), daily_limit=1)
        (event,) = self.tick(epoch(day=30, hour=0, minute=5))
        self.assertEqual(event["event"], "queued")
        self.finish()
        (event,) = self.tick(epoch(day=30, hour=23, minute=11))
        self.assertEqual(event["event"], "queued")

    def test_two_files_can_name_the_same_schedule(self):
        ids = set()
        for name in ("one", "two"):
            self.schedules, self.state = self.root / f"{name}.json", self.root / f"{name}.state.json"
            self.write_schedules()
            (event,) = self.tick(epoch(hour=9, minute=20))
            self.assertEqual(event["event"], "queued")
            ids.add(event["id"])
        self.assertEqual(len(ids), 2)

    def test_a_job_is_called_by_its_schedule_and_the_time_there(self):
        self.write_schedules(name="Tidy.Up", schedule=dict(kind="daily", at="01:00", offset="+02:00"))
        (event,) = self.tick(epoch(day=29, hour=23, minute=5))
        # Another schedule can be called tidy-up.
        self.assertRegex(event["id"], r"^tidy-up-2026-12-30-0100-[0-9a-f]{6}$")

    def test_a_job_from_before_an_update_is_not_added_again(self):
        self.write_schedules()
        old = "recurring-" + hashlib.sha256(
            json.dumps([str(self.schedules), "tidy", int(epoch(hour=9, minute=15))], separators=(",", ":")).encode()
        ).hexdigest()
        (self.root / "jobs" / old).write_text(json.dumps({"status": "running"}))
        self.state.write_text(json.dumps(dict(version=1, schedules=dict(tidy=dict(job=old)))))
        (event,) = self.tick(epoch(hour=9, minute=20))
        self.assertEqual((event["event"], event["id"]), ("queued", old))
        self.assertEqual(self.adds(), 0)

    def test_work_whose_change_still_waits_is_not_done_again(self):
        self.write_schedules()
        (first,) = self.tick(epoch(hour=9, minute=20))
        self.finish(landed=False)
        (event,) = self.tick(epoch(hour=10, minute=20))
        self.assertEqual((event["event"], event["reason"], event["id"]), ("skipped", "unlanded", first["id"]))
        self.assertEqual(self.tick(epoch(hour=10, minute=21)), [])
        # A queue that cannot answer in between makes no difference.
        (self.root / "offline").touch()
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(self.tick(epoch(hour=11, minute=20))[0]["reason"], "submission_failed")
        (self.root / "offline").unlink()
        self.assertEqual(self.tick(epoch(hour=11, minute=21))[0]["reason"], "unlanded")
        self.assertEqual(self.adds(), 1)
        # Other files or another mission are other work.
        self.mission.write_text('{"version":1,"goal":"PRIVATE","budget":2}')
        self.write_schedules()
        self.assertEqual(self.tick(epoch(hour=12, minute=20))[0]["event"], "queued")
        self.assertEqual(self.adds(), 2)

    def test_the_minute_of_an_hour_is_on_the_clock_of_the_offset(self):
        self.write_schedules(schedule=dict(kind="hourly", minute=0, offset="+05:30"), grace_seconds=60)
        self.assertEqual(self.tick(epoch(hour=9, minute=0))[0]["reason"], "missed")
        (event,) = self.tick(epoch(hour=9, minute=30))
        self.assertEqual(event["event"], "queued")
        self.write_schedules(schedule=dict(kind="hourly", minute=0, offset="half past"))
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(recurring_missions.Refused):
            self.tick(epoch(hour=9, minute=40))

    def test_the_queue_finds_the_programs_and_the_home_of_the_person(self):
        self.write_schedules()
        real, seen = subprocess.run, []

        def run(argv, **more):
            seen.append(more.get("env"))
            return real(argv, **more)

        path = os.pathsep.join(["relative", "", str(self.root), os.environ["PATH"]])
        ways = {"HTTPS_PROXY": "http://proxy.invalid", "XDG_CONFIG_HOME": str(self.root / "settings")}
        with patch.dict(os.environ, {"PATH": path, "HOME": str(self.root), "MADE_UP_KEY": "PRIVATE", **ways}):
            with patch.object(recurring_missions.subprocess, "run", run):
                self.tick(epoch(hour=9, minute=20))
        for env in filter(None, seen):
            self.assertEqual(env["HOME"], str(self.root))
            self.assertEqual(env["PATH"].split(os.pathsep)[0], str(self.root))
            self.assertNotIn("MADE_UP_KEY", env)
            self.assertEqual({name: env.get(name) for name in ways}, ways)

    def test_no_job_twice_after_a_restart(self):
        self.write_schedules()
        self.tick(epoch(hour=9, minute=20))
        # A new process with the same state file adds nothing for the same time.
        self.assertEqual(self.tick(epoch(hour=9, minute=30)), [])
        self.assertEqual(self.adds(), 1)

    def test_a_mission_that_the_queue_refuses_says_why_on_standard_error(self):
        self.mission.write_text('{"version":1,"goal":"PRIVATE"}')
        self.write_schedules()
        with contextlib.redirect_stderr(io.StringIO()) as error:
            (event,) = self.tick(epoch(hour=9, minute=20))
        self.assertEqual((event["event"], event["reason"], event["code"]), ("skipped", "submission_failed", 2))
        self.assertNotIn("PRIVATE", json.dumps(event))
        self.assertEqual(error.getvalue(), f"parse {self.mission}: missing field `budget`\n")

    def test_changed_mission_adds_nothing(self):
        self.write_schedules()
        self.mission.write_text('{"version":1,"goal":"PRIVATE edit","budget":1}')
        (event,) = self.tick(epoch(hour=9, minute=20))
        self.assertEqual((event["event"], event["reason"]), ("skipped", "mission_changed"))
        # What the file would have to say for this mission.
        self.assertEqual(
            event["mission_sha256"], hashlib.sha256(self.mission.read_bytes()).hexdigest()
        )
        self.assertEqual(self.adds(), 0)
        # Approving the changed file again starts the schedule again.
        self.write_schedules()
        (event,) = self.tick(epoch(hour=9, minute=30))
        self.assertEqual(event["event"], "queued")
        self.assertEqual(self.adds(), 1)

    def test_a_mission_nobody_approved_is_named_before_its_time(self):
        self.write_schedules(schedule=dict(kind="daily", at="02:30", offset="Z"), mission_sha256="0" * 64)
        (event,) = self.tick(epoch(hour=20, minute=0))
        self.assertEqual((event["event"], event["reason"]), ("skipped", "mission_changed"))
        self.write_schedules(schedule=dict(kind="daily", at="02:30", offset="Z"))
        (event,) = self.tick(epoch(day=31, hour=2, minute=40))
        self.assertEqual(event["event"], "queued")

    def test_a_wrong_field_is_named_on_standard_error(self):
        self.write_schedules(daily_limit=0)
        with contextlib.redirect_stderr(io.StringIO()) as error:
            with self.assertRaises(recurring_missions.Refused):
                self.tick(epoch(hour=9, minute=20))
        self.assertEqual(error.getvalue(), 'schedule 1: "daily_limit" is missing or wrong\n')

    def test_used_up_daily_limit_adds_nothing(self):
        self.write_schedules(daily_limit=1)
        self.tick(epoch(hour=9, minute=20))
        self.finish()
        (event,) = self.tick(epoch(hour=10, minute=20))
        self.assertEqual((event["event"], event["reason"]), ("skipped", "daily_limit"))
        self.assertEqual(self.adds(), 1)
        # A new local day starts the count over.
        (event,) = self.tick(epoch(day=31, hour=9, minute=20))
        self.assertEqual(event["event"], "queued")
        self.assertEqual(self.adds(), 2)

    def test_daily_and_weekly_due_times(self):
        def item(when):
            data = dict(
                name="n",
                enabled=True,
                mission="m.json",
                mission_sha256="0" * 64,
                schedule=when,
                daily_limit=1,
                precheck=["/bin/true"],
            )
            return recurring_missions.schedule(data, self.root, 1)

        # Daily 09:30 at +02:00 is 07:30 UTC.
        daily = item(dict(kind="daily", at="09:30", offset="+02:00"))
        self.assertEqual(
            recurring_missions.latest_due(daily, epoch(hour=8)),
            epoch(hour=7, minute=30),
        )
        # On Wednesday the weekdays time is due, on Sunday Friday's was the last.
        weekdays = item(dict(kind="weekdays", at="10:00", offset="Z"))
        self.assertEqual(
            recurring_missions.latest_due(weekdays, epoch(day=30, hour=10, minute=1)),
            epoch(day=30, hour=10),
        )
        self.assertEqual(
            recurring_missions.latest_due(weekdays, epoch(day=27, hour=12)),
            epoch(day=25, hour=10),
        )
        # Weekly on Friday 17:00 UTC: on Monday morning Friday's was the last.
        weekly = item(
            dict(kind="weekly", weekday="friday", at="17:00", offset="UTC")
        )
        self.assertEqual(
            recurring_missions.latest_due(weekly, epoch(day=28, hour=8)),
            epoch(day=25, hour=17),
        )

    def test_weekdays_schedule_uses_local_day(self):
        self.write_schedules(
            schedule=dict(kind="weekdays", at="09:00", offset="+02:00"),
            grace_seconds=7200,
        )
        # 08:30 UTC is 10:30 at +02:00 on Wednesday: the 09:00 local run is due.
        (event,) = self.tick(epoch(day=30, hour=8, minute=30))
        self.assertEqual(event["event"], "queued")

    def test_once_command_line(self):
        self.write_schedules()
        result = subprocess.run(
            [
                sys.executable,
                "-I",
                "-B",
                str(Path(recurring_missions.__file__).resolve()),
                "--spool",
                str(self.spool),
                "--pool",
                str(self.pool),
                "--schedules",
                str(self.schedules),
                "--state",
                str(self.state),
                "--once",
            ],
            capture_output=True,
            timeout=15,
        )
        self.assertEqual(result.returncode, 0, (result.stdout, result.stderr))
        (event,) = [json.loads(line) for line in result.stdout.splitlines()]
        self.assertEqual(event["event"], "queued")
        self.assertEqual(self.adds(), 1)

    def test_watch_mode_repeats(self):
        self.write_schedules()
        times = iter([epoch(hour=9, minute=20), epoch(hour=10, minute=20)])
        clock = SimpleNamespace(time=lambda: next(times), sleep=lambda _: None)
        argv = [
            "recurring_missions",
            "--spool",
            str(self.spool),
            "--pool",
            str(self.pool),
            "--schedules",
            str(self.schedules),
            "--state",
            str(self.state),
            "--watch",
        ]
        out = io.StringIO()
        with patch.object(sys, "argv", argv), contextlib.redirect_stdout(out):
            with patch.object(recurring_missions, "time", clock):
                with self.assertRaises(StopIteration):
                    recurring_missions.main()
        events = [json.loads(line) for line in out.getvalue().splitlines()]
        self.assertEqual(
            [e["event"] for e in events], ["queued", "skipped"]
        )
        self.assertEqual(events[1]["reason"], "in_flight")


if __name__ == "__main__":
    unittest.main()
