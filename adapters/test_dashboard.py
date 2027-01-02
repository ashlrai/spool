import ast
import contextlib
import datetime
import errno
from fractions import Fraction
import io
import json
import os
from pathlib import Path
import runpy
import tempfile
import tracemalloc
import unittest
from unittest import mock
from zoneinfo import ZoneInfo

D = runpy.run_path(str(Path(__file__).with_name("dashboard.py")))
ZONE = ZoneInfo("America/New_York")
NOW = int(datetime.datetime(2030, 1, 1, 12, tzinfo=ZONE).timestamp())


class Dashboard(unittest.TestCase):
    def test_no_rollover_during_ambiguous_reset_minute(self):
        for label in ("Resets Tuesday 12:00 PM", "Resets at 12:00 PM"):
            self.assertEqual(D["next_reset"](label, ZONE, NOW - 1), NOW)
            for second in (0, 1, 59):
                with self.assertRaises(ValueError):
                    D["next_reset"](label, ZONE, NOW + second)
        self.assertEqual(
            D["next_reset"]("Resets Tuesday 12:00 PM", ZONE, NOW + 60),
            NOW + 7 * 86400,
        )

    def test_command_says_when_a_meter_resets_this_minute(self):
        rows = [["This week", "100% used", "Resets Tuesday 12:00 PM"]]
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": lambda *args: rows}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("a meter resets this minute", raised.exception.code)
        self.assertNotIn("Check the focused page", raised.exception.code)

    def test_finished_dst_transition_does_not_block_next_valid_reset(self):
        for month, day, hour, minute, clock in (
            (3, 10, 2, 30, "2:30 AM"), (11, 3, 1, 15, "1:15 AM")
        ):
            today = datetime.datetime(2030, month, day, tzinfo=ZONE)
            before = int(today.timestamp())
            noon = int(today.replace(hour=12).timestamp())
            for prefix, days in (("at", 1), ("Sunday", 7)):
                label = f"Resets {prefix} {clock}"
                if month == 3:
                    # That time never comes.
                    with self.assertRaises(ValueError):
                        D["next_reset"](label, ZONE, before)
                else:
                    # It comes twice, and the earlier one gives nothing away.
                    first = int(today.replace(hour=hour, minute=minute, fold=0).timestamp())
                    self.assertEqual(D["next_reset"](label, ZONE, before), first)
                    if prefix == "Sunday":
                        early = int((today - datetime.timedelta(days=5)).timestamp())
                        self.assertEqual(D["next_reset"](label, ZONE, early), first)
                upcoming = today.replace(hour=hour, minute=minute) + datetime.timedelta(days=days)
                self.assertEqual(D["next_reset"](label, ZONE, noon), int(upcoming.timestamp()))
        # At 1:45 EDT the clock will still repeat 1:15 EST. Do not roll ahead.
        fold = datetime.datetime(2030, 11, 3, 1, 45, tzinfo=ZONE, fold=0)
        with self.assertRaises(ValueError):
            D["next_reset"]("Resets at 1:15 AM", ZONE, int(fold.timestamp()))

    def test_repeated_reset_minutes_are_reported_as_reset_due(self):
        for fold in (0, 1):
            moment = datetime.datetime(2030, 11, 3, 1, 15, tzinfo=ZONE, fold=fold)
            with self.assertRaises(D["ResetDue"]):
                D["next_reset"]("Resets at 1:15 AM", ZONE, int(moment.timestamp()))

    def test_spring_forward_skip_is_over_when_the_clock_has_jumped(self):
        # 2:30 AM does not occur. Once the clock shows 3:15, that reset is finished.
        jumped = datetime.datetime(2030, 3, 10, 3, 15, tzinfo=ZONE)
        now = int(jumped.timestamp())
        self.assertEqual(
            D["next_reset"]("Resets at 2:30 AM", ZONE, now),
            int(datetime.datetime(2030, 3, 11, 2, 30, tzinfo=ZONE).timestamp()),
        )
        self.assertEqual(
            D["next_reset"]("Resets Sunday 2:30 AM", ZONE, now),
            int(datetime.datetime(2030, 3, 17, 2, 30, tzinfo=ZONE).timestamp()),
        )
        pending = datetime.datetime(2030, 3, 10, 1, 45, tzinfo=ZONE)
        with self.assertRaises(ValueError):
            D["next_reset"]("Resets at 2:30 AM", ZONE, int(pending.timestamp()))

    def test_english_labels_do_not_use_locale_dependent_parsing(self):
        class NoLocaleParse(datetime.datetime):
            @classmethod
            def strptime(cls, *args):
                raise AssertionError("locale-dependent parse")

        stamped = int(
            datetime.datetime(2030, 2, 4, 19, 23, tzinfo=ZoneInfo("UTC")).timestamp()
        )
        with mock.patch.dict(D["normalize"].__globals__, {"datetime": NoLocaleParse}):
            self.assertEqual(
                D["next_reset"]("Resets Tuesday 12:00 PM", ZONE, NOW - 1), NOW
            )
            self.assertEqual(
                D["date_time"]("Feb 4, 2030, 2:23 PM EST", ZONE), stamped
            )

    def test_meter_numbers_do_not_build_fraction_objects(self):
        calls = []

        def counted(value):
            calls.append(value)
            return Fraction(value)

        rows = [
            [
                f"Meter {i}",
                "$3.48 / $15 USD used",
                "Resets Thursday 6:00 PM",
            ]
            for i in range(20)
        ]
        mappings = [f"Meter {i}=win_{i}" for i in range(20)]
        with mock.patch.dict(D["normalize"].__globals__, {"Fraction": counted}):
            result = D["normalize"]("claude", rows, ZONE, NOW, mappings)
        self.assertEqual(len(result["windows"]), 20)
        self.assertEqual(result["windows"]["win_0"]["remaining_bps"], 7680)
        self.assertEqual(calls, [])

    def test_claude_meter_rejects_leading_zero_percentages(self):
        self.assertEqual(D["claude_meter"]("0% used"), 10000)
        self.assertEqual(D["claude_meter"]("0.5% used"), 9950)
        for value in ("00% used", "01% used", "007.5% used"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                D["claude_meter"](value)

    def test_claude_meter_keeps_fraction_subtraction_expression(self):
        tree = ast.parse(Path(__file__).with_name("dashboard.py").read_text())
        fn = next(
            n for n in tree.body
            if isinstance(n, ast.FunctionDef) and n.name == "claude_meter"
        )
        matches = [
            n for n in ast.walk(fn)
            if isinstance(n, ast.BinOp)
            and isinstance(n.op, ast.Sub)
            and ast.unparse(n.right) == "Fraction(used) * 100"
        ]
        self.assertEqual(len(matches), 1)
        self.assertEqual(D["claude_meter"]("36.123% used"), 6387)
        self.assertEqual(D["claude_meter"]("100% used"), 0)

    def test_claude_daily_reset_never_borrows_a_weekly_deadline(self):
        def read(key, label):
            rows = [[key, "0% used", label]]
            return D["normalize"]("claude", rows, ZONE, NOW, [f"{key}=window"])["windows"]["window"]

        self.assertEqual(read("24-hour limit", "Resets Wed 12:00 PM")["reset_at"], NOW + 86400)
        for label in ("Resets Wed 12:01 PM", "Resets Monday 9:00 AM"):
            with self.assertRaises(ValueError):
                read("24-hour limit", label)
            self.assertEqual(read("This week", label)["remaining_bps"], 10000)

    def test_a_day_of_duet_that_nobody_used_yet_does_not_hide_the_others(self):
        """Its 24 hours start with the first use, so the page names no end before."""
        week = ["This week", "38% used", "Resets Friday 12:00 PM"]
        maps = ["This week=week", "24-hour limit=day"]

        def read(used):
            return D["normalize"]("claude", [week, ["24-hour limit", used, ""]], ZONE, NOW, maps)["windows"]

        for used in ("$0 / $12 USD used", "$0.00 / $12 USD used", "0% used"):
            windows = read(used)
            self.assertEqual(windows["week"]["remaining_bps"], 6200)
            self.assertEqual(windows["day"], {"remaining_bps": 10000, "reset_at": NOW + 900})
        for used in ("$0.01 / $12 USD used", "$0.01 / $1,000 USD used", "0.001% used", "100% used"):
            with self.subTest(used=used), self.assertRaises(ValueError):
                read(used)

    def test_claude_weekly_meter_without_a_reset_is_malformed(self):
        rows = [["This week", "0% used", ""]]
        with self.assertRaises(ValueError):
            D["normalize"]("claude", rows, ZONE, NOW, ["This week=main"])

    def test_claude_daily_reset_crossing_fall_back_is_not_rejected(self):
        start = int(datetime.datetime(2030, 11, 2, 9, 9, tzinfo=ZONE).timestamp())
        end = int(datetime.datetime(2030, 11, 3, 9, 8, tzinfo=ZONE).timestamp())
        self.assertGreater(end - start, 86400)
        rows = [["24-hour limit", "0% used", "Resets at 9:08 AM"]]
        result = D["normalize"]("claude", rows, ZONE, start, ["24-hour limit=day"])
        self.assertEqual(result["windows"]["day"]["reset_at"], end)

    def test_claude_daily_reset_crossing_spring_forward_is_not_rejected(self):
        start = int(datetime.datetime(2030, 3, 9, 9, 8, tzinfo=ZONE).timestamp())
        end = int(datetime.datetime(2030, 3, 10, 10, 8, tzinfo=ZONE).timestamp())
        self.assertEqual(end - start, 86400)
        rows = [["24-hour limit", "0% used", "Resets Sunday 10:08 AM"]]
        result = D["normalize"]("claude", rows, ZONE, start, ["24-hour limit=day"])
        self.assertEqual(result["windows"]["day"]["reset_at"], end)

    def test_grok_included_plan_reset_is_distinct_from_api_credit(self):
        def read(value, reset="Resets Jan 7, 2030 (UTC)"):
            return D["normalize"](
                "grok", [["weekly", value, reset]], ZONE, NOW, ["weekly=plan"]
            )["windows"]["plan"]

        self.assertEqual(read("100% used")["remaining_bps"], 0)
        self.assertEqual(read("1% used")["remaining_bps"], 9900)
        self.assertEqual(
            read("1% used")["reset_at"],
            int(datetime.datetime(2030, 1, 7, tzinfo=ZoneInfo("UTC")).timestamp()),
        )
        for other in ("1% remaining", "$0.00 / $10 USD used", "101% used"):
            with self.assertRaises(ValueError):
                read(other)
        for invalid in ("Dec 31, 2029 (UTC)", "Jan 9, 2030 (UTC)", "Jan 7, 2030 (EST)"):
            with self.assertRaises(ValueError):
                read("1% used", "Resets " + invalid)

    def test_the_last_day_of_a_grok_week_is_read_until_another_day_stands_there(self):
        """The page names only the day, and the week ends at some hour of it."""
        midnight = int(datetime.datetime(2030, 1, 7, tzinfo=ZoneInfo("UTC")).timestamp())

        def end(now):
            rows = [["weekly", "60% used", "Resets Jan 7, 2030 (UTC)"]]
            week = D["normalize"]("grok", rows, ZONE, now, ["weekly=plan"])["windows"]["plan"]
            self.assertEqual(week["remaining_bps"], 4000)
            return week["reset_at"]

        self.assertEqual(end(midnight - 1), midnight)
        for now in (midnight, midnight + 12 * 3600):
            self.assertEqual(end(now), now + 900)
        self.assertEqual(end(midnight + 86400 - 60), midnight + 86400)
        with self.assertRaises(ValueError):
            end(midnight + 86400)

    def test_grok_reads_the_mapped_meter_beside_unmapped_meters(self):
        rows = [
            ["5-hour limit", "100% used", "Resets Jan 2, 2030 (UTC)"],
            ["weekly", "1% used", "Resets Jan 7, 2030 (UTC)"],
        ]
        result = D["normalize"]("grok", rows, ZONE, NOW, ["weekly=plan"])
        self.assertEqual(result["windows"]["plan"]["remaining_bps"], 9900)
        with self.assertRaises(D["MeterMissing"]):
            D["normalize"]("grok", [rows[0]], ZONE, NOW, ["weekly=plan"])
        with self.assertRaises(ValueError):
            D["normalize"]("grok", rows + [rows[1]], ZONE, NOW, ["weekly=plan"])

    def test_grok_included_plan_is_a_command_line_source(self):
        rows = [["weekly", "1% used", "Resets Jan 7, 2030 (UTC)"]]
        argv = [
            "dashboard.py", "grok", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "weekly=plan",
        ]
        visible = {"capture_dashboard": lambda *args: rows}
        output = io.StringIO()
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                contextlib.redirect_stdout(output):
            D["main"]()
        result = json.loads(output.getvalue())
        self.assertEqual(result["windows"]["plan"]["remaining_bps"], 9900)

    def test_slow_capture_never_moves_old_usage_past_a_reset(self):
        clock = [NOW - 1]

        def capture(browser, source, account):
            clock[0] = NOW + 60
            return [["This week", "100% used", "Resets Tuesday 12:00 PM"]]

        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        output = io.StringIO()
        with mock.patch.object(D["runpy"], "run_path", return_value={"capture_dashboard": capture}), \
                mock.patch.object(D["time"], "time", lambda: clock[0]), \
                mock.patch.object(D["sys"], "argv", argv), \
                contextlib.redirect_stdout(output):
            D["main"]()
        result = json.loads(output.getvalue())
        self.assertEqual(result["observed_at"], NOW - 1)
        self.assertEqual(result["windows"]["main"], {"remaining_bps": 0, "reset_at": NOW})

    def test_command_says_when_the_page_reader_fails_during_capture(self):
        def capture(browser, source, account):
            raise RuntimeError("connection closed")

        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": capture}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("page reader raised an error before returning readings", raised.exception.code)
        self.assertNotIn("Check the focused page, account, grant", raised.exception.code)

    def test_command_says_when_page_rows_are_malformed(self):
        rows = [["This week", None, "Resets Thursday 6:00 PM"]]
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": lambda *args: rows}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("rows do not match the provider's format", raised.exception.code)
        self.assertIn("Check the focused page", raised.exception.code)

    def test_page_reader_exit_is_reported_as_a_capture_failure(self):
        def capture(browser, source, account):
            raise SystemExit("page secret: hidden meter")

        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": capture}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("page reader raised an error before returning readings", raised.exception.code)
        self.assertNotIn("page secret", raised.exception.code)
        error = raised.exception
        while error is not None:
            self.assertNotIn("page secret", str(error))
            error = error.__context__ or error.__cause__

    def test_page_reader_import_noise_never_reaches_the_observation_stream(self):
        rows = [["This week", "100% used", "Resets Thursday 6:00 PM"]]

        def load(path):
            print(f"import noise: {rows[0][0]}")
            print(f"import secret: {rows[0][0]}", file=D["sys"].stderr)
            return {"capture_dashboard": lambda *args: rows}

        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        output = io.StringIO()
        errors = io.StringIO()
        with mock.patch.object(D["runpy"], "run_path", side_effect=load), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                contextlib.redirect_stdout(output), \
                contextlib.redirect_stderr(errors):
            D["main"]()
        result = json.loads(output.getvalue())
        self.assertEqual(errors.getvalue(), "")
        self.assertNotIn("import noise", output.getvalue())
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 0)

    def test_page_reader_output_never_reaches_the_observation_stream(self):
        rows = [["This week", "100% used", "Resets Thursday 6:00 PM"]]

        def capture(browser, source, account):
            print(f"page noise: {rows[0][0]}")
            return rows

        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        output = io.StringIO()
        with mock.patch.object(D["runpy"], "run_path", return_value={"capture_dashboard": capture}), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                contextlib.redirect_stdout(output):
            D["main"]()
        result = json.loads(output.getvalue())
        self.assertNotIn("page noise", output.getvalue())
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 0)

    def test_page_reader_stderr_never_reaches_the_log(self):
        rows = [["This week", "100% used", "Resets Thursday 6:00 PM"]]

        def capture(browser, source, account):
            print(f"page secret: {rows[0][0]}", file=D["sys"].stderr)
            return rows

        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        output = io.StringIO()
        errors = io.StringIO()
        with mock.patch.object(D["runpy"], "run_path", return_value={"capture_dashboard": capture}), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                contextlib.redirect_stdout(output), \
                contextlib.redirect_stderr(errors):
            D["main"]()
        result = json.loads(output.getvalue())
        self.assertEqual(errors.getvalue(), "")
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 0)

    def test_unencodable_page_reader_noise_never_fails_the_capture(self):
        rows = [["This week", "100% used", "Resets Thursday 6:00 PM"]]

        def capture(browser, source, account):
            # Half of an emoji, as left behind by text cut in the middle.
            print("page noise \ud83d")
            print("page secret \ud83d", file=D["sys"].stderr)
            return rows

        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        output = io.StringIO()
        with mock.patch.object(D["runpy"], "run_path", return_value={"capture_dashboard": capture}), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                contextlib.redirect_stdout(output):
            D["main"]()
        result = json.loads(output.getvalue())
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 0)

    def test_page_reader_file_descriptor_noise_never_reaches_output_or_log(self):
        rows = [["This week", "100% used", "Resets Thursday 6:00 PM"]]

        def capture(browser, source, account):
            os.write(1, rows[0][0].encode() + b"\n")
            os.write(2, rows[0][0].encode() + b"\n")
            return rows

        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        output = io.StringIO()
        errors = io.StringIO()
        with tempfile.TemporaryFile() as noise, tempfile.TemporaryFile() as secrets:
            saved = []
            try:
                for fd, target in ((1, noise), (2, secrets)):
                    saved.append((fd, os.dup(fd)))
                    os.dup2(target.fileno(), fd)
                with mock.patch.object(D["runpy"], "run_path", return_value={"capture_dashboard": capture}), \
                        mock.patch.object(D["time"], "time", lambda: NOW), \
                        mock.patch.object(D["sys"], "argv", argv), \
                        contextlib.redirect_stdout(output), \
                        contextlib.redirect_stderr(errors):
                    D["main"]()
            finally:
                for fd, copy in saved:
                    os.dup2(copy, fd)
                    os.close(copy)
            noise.seek(0)
            secrets.seek(0)
            self.assertEqual(noise.read(), b"")
            self.assertEqual(secrets.read(), b"")
        result = json.loads(output.getvalue())
        self.assertEqual(errors.getvalue(), "")
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 0)

    def test_unusable_mappings_never_capture_the_page(self):
        captures = []

        def capture(browser, source, account):
            captures.append(source)
            return [["This week", "100% used", "Resets Thursday 6:00 PM"]]

        def run(source, *mappings):
            argv = ["dashboard.py", source, "--browser", "safari", "--timezone", "America/New_York"]
            if source == "openai":
                argv += ["--account", "Example"]
            for mapping in mappings:
                argv += ["--map", mapping]
            with mock.patch.object(D["runpy"], "run_path", return_value={"capture_dashboard": capture}), \
                    mock.patch.object(D["time"], "time", lambda: NOW), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    contextlib.redirect_stdout(io.StringIO()):
                D["main"]()

        for source, *mappings in (
            ("claude", "This week"),
            ("claude", "=main"),
            ("claude", " =main"),
            ("claude", "This week\n=main"),
            ("claude", "This week=bad name"),
            ("claude", "This week=main", "This week=other"),
            ("claude", "This week=main", "24-hour limit=main"),
            ("openai", "weekly=main"),
        ):
            with self.subTest(source=source, mappings=mappings):
                with self.assertRaises(ValueError):
                    run(source, *mappings)
                self.assertEqual(len(captures), 0)
        run("claude", "This week=main")
        self.assertEqual(len(captures), 1)

    def test_claude_three_independent_meters(self):
        rows = [
            ["This week", "36.123% used", "Resets Thursday 6:00 PM"],
            ["Claude Duet credit", "$3.48 / $15 USD used", "Resets Thu 6:00 PM"],
            ["24-hour limit", "$3.21 / $20 USD used", "Resets at 9:08 AM"],
        ]
        result = D["normalize"](
            "claude",
            rows,
            ZONE,
            NOW,
            ["This week=main", "Claude Duet credit=duet", "24-hour limit=day"],
        )
        win = result["windows"]
        self.assertEqual(win["main"]["remaining_bps"], 6387)
        self.assertEqual(win["duet"]["remaining_bps"], 7680)
        self.assertEqual(win["day"]["remaining_bps"], 8395)
        self.assertEqual(win["main"]["reset_at"], win["duet"]["reset_at"])
        self.assertEqual(win["day"]["reset_at"] - NOW, (21 * 60 + 8) * 60)
        for bad in [
            rows + rows,
            rows[1:],
            [["This week", "101% used", "Resets Thu 5:00 PM"]],
        ]:
            with self.assertRaises(ValueError):
                D["normalize"]("claude", bad, ZONE, NOW, ["This week=main"])

    def test_grant_expiry_and_scope(self):
        grant = [
            "Promo",
            "$43.22 of $150.00",
            "API, Batch API",
            "Feb 4, 2030, 2:23 PM EST",
            "Dec 4, 2029",
        ]
        prior = ["Promo", "$0.00 of $150.00", "API", "Dec 8, 2029", "Nov 1, 2029"]

        def observe(rows):
            return D["normalize"](
                "anthropic", rows, ZONE, NOW, ["credit=promo"], "Promo"
            )

        self.assertEqual(
            observe([grant, prior])["windows"]["promo"]["remaining_bps"], 2881
        )
        for bad in [[grant, grant], [prior], [grant[:2] + ["Batch API"] + grant[3:]]]:
            with self.assertRaises(ValueError):
                observe(bad)

    def test_inactive_grants_have_no_authority(self):
        inactive = ["Nov 1, 2029", "Inactive", "$0.00 / $120.00", "-"]
        active = ["Dec 1, 2029", "Active", "$54.00 / $120.00", "Jan 4, 2030"]

        def observe(rows):
            return D["normalize"]("openai", rows, ZONE, NOW, ["credit=grant"])

        self.assertEqual(
            observe([inactive, active])["windows"]["grant"]["remaining_bps"], 4500
        )
        for bad in [
            [inactive],
            [active, active],
            [active[:3] + ["-"]],
            [active[:3] + ["Never"]],
            [active[:3] + ["Dec 1, 2029"]],
        ]:
            with self.assertRaises(ValueError):
                observe(bad)

    def test_closed_grants_are_distinct_from_a_broken_or_unrelated_table(self):
        closed = ["Nov 1, 2029", "Inactive", "$0.00 / $120.00", "-"]
        grant = ["Promo", "$0.00 of $100", "API", "Jan 5, 2030", "Dec 1, 2029"]
        for source, table in [
            ("openai", [closed]),
            ("openai", [["Dec 1, 2029", "Active", "$0 / $12", "Jan 5, 2030"]]),
            ("anthropic", [grant]),
            ("anthropic", [["Promo", "$12 of $50", "API", "Dec 1, 2029", "Nov 1, 2029"]]),
        ]:
            with self.assertRaises(D["NoEligibleGrant"]):
                D["grants"](source, table, ZONE, NOW, "Promo")
        for source, table in [
            ("openai", [closed, closed]),
            ("openai", [["?", *closed[1:]]]),
            ("openai", [[*closed[:3], "unknown"]]),
            ("openai", [closed, [closed[0], "Pending", *closed[2:]]]),
            ("anthropic", [["Elsewhere", *grant[1:]]]),
            ("anthropic", [[*grant[:2], "Batch API", *grant[3:]]]),
            ("anthropic", []),
        ]:
            with self.assertRaises(ValueError) as raised:
                D["grants"](source, table, ZONE, NOW, "Promo")
            self.assertNotIsInstance(raised.exception, D["NoEligibleGrant"])

    def test_grants_calculates_basis_points_only_for_the_selected_grant(self):
        calculations = 0
        real_dollars = D["dollars"]

        class Cents(int):
            def __mul__(self, factor):
                nonlocal calculations
                calculations += 1
                return super().__mul__(factor)

        def counted(value):
            return Cents(real_dollars(value))

        rows = [
            ["Dec 1, 2029", "Active", f"${i} / $40", f"Jan {i + 2}, 2030"]
            for i in range(20, -1, -1)
        ]
        with mock.patch.dict(D["grants"].__globals__, {"dollars": counted}):
            result = D["grants"]("openai", rows, ZONE, NOW, None)
        self.assertEqual(result, (250, NOW + 86400 + 43200))
        self.assertEqual(calculations, 1)

    def test_grant_table_rows_are_scanned_once_each(self):
        scans = 0

        class Row(list):
            def __iter__(self):
                nonlocal scans
                scans += 1
                return super().__iter__()

        row = Row(["Dec 1, 2029", "Active", "$40 / $40", "Jan 5, 2030"])
        self.assertEqual(
            D["grants"]("openai", [row], ZONE, NOW, None),
            (10000, NOW + 3 * 86400 + 43200),
        )
        self.assertEqual(scans, 1)

    def test_shared_grant_balances_are_scanned_once_per_table(self):
        scans = 0
        real_fullmatch = D["re"].fullmatch

        def counted(pattern, value):
            nonlocal scans
            if value.startswith("$"):
                scans += 1
            return real_fullmatch(pattern, value)

        class Regex:
            @staticmethod
            def fullmatch(pattern, value):
                return counted(pattern, value)

        rows = [
            [f"Nov {day}, 2029", "Inactive", "$0.00 / $120.00", "-"]
            for day in range(1, 21)
        ]
        with mock.patch.dict(D["dollars"].__globals__, {"re": Regex}), \
                self.assertRaises(D["NoEligibleGrant"]):
            D["grants"]("openai", rows, ZONE, NOW, None)
        self.assertEqual(scans, 2)

    def test_shared_grant_amounts_are_parsed_once_per_table(self):
        calls = []
        real_dollars = D["dollars"]

        def counted(value):
            calls.append(value)
            return real_dollars(value)

        rows = [
            [f"Nov {day}, 2029", "Inactive", f"${day} / $120", "-"]
            for day in range(1, 21)
        ]
        with mock.patch.dict(D["grants"].__globals__, {"dollars": counted}), \
                self.assertRaises(D["NoEligibleGrant"]):
            D["grants"]("openai", rows, ZONE, NOW, None)
        self.assertEqual(len(calls), 21)
        self.assertEqual(calls.count("$120"), 1)

    def test_shared_grant_scopes_are_parsed_once_per_table(self):
        splits = 0

        class Scope(str):
            def split(self, sep=None, maxsplit=-1):
                nonlocal splits
                splits += 1
                return super().split(sep, maxsplit)

        rows = [
            [
                "Promo",
                f"${i}.00 of $150.00",
                Scope("API, Batch API"),
                f"Jan {i + 2}, 2030",
                "Dec 1, 2029",
            ]
            for i in range(1, 21)
        ]
        result = D["grants"]("anthropic", rows, ZONE, NOW, "Promo")
        self.assertEqual(
            result,
            (66, int(datetime.datetime(2030, 1, 3, tzinfo=ZONE).timestamp())),
        )
        self.assertEqual(splits, 1)

    def test_shared_grant_cells_are_validated_once_per_table(self):
        calls = []
        real_require_text = D["require_text"]

        def counted(value, limit=128, compact=False):
            calls.append(value)
            return real_require_text(value, limit, compact)

        rows = [
            [f"Nov {day}, 2029", "Inactive", "$0.00 / $120.00", "-"]
            for day in range(1, 21)
        ]
        with mock.patch.dict(D["grants"].__globals__, {"require_text": counted}), \
                self.assertRaises(D["NoEligibleGrant"]):
            D["grants"]("openai", rows, ZONE, NOW, None)
        self.assertEqual(len(calls), 23)
        with self.assertRaises(ValueError):
            D["grants"]("openai", [[[], "Inactive", "$0.00 / $120.00", "-"]], ZONE, NOW, None)

    def test_command_says_when_the_grant_table_is_empty(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        for source, options, message in (
            (
                "openai",
                ["--account", "Example"],
                "every matching grant is spent, inactive or expired",
            ),
            (
                "anthropic",
                ["--account", "Example", "--grant", "Promo"],
                "no API grant named 'Promo' is visible",
            ),
        ):
            argv = [
                "dashboard.py", source, "--browser", "safari", *options,
                "--timezone", "America/New_York", "--map", "credit=grant",
            ]
            visible = {"capture_dashboard": lambda *args: []}
            with self.subTest(source=source), \
                    mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                    mock.patch.object(D["time"], "time", lambda: NOW), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertIn(message, raised.exception.code)
            self.assertNotIn("rows do not match", raised.exception.code)

    def test_command_says_when_a_readable_table_has_no_usable_grant(self):
        closed = ["Nov 1, 2029", "Inactive", "$0.00 / $120.00", "-"]
        argv = [
            "dashboard.py", "openai", "--browser", "safari", "--account", "Example",
            "--timezone", "America/New_York", "--map", "credit=grant",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        for row, message in (
            (closed, "every matching grant is spent, inactive or expired"),
            (["Dec 1, 2029", "Active", "$0.01 / $120", "Jan 5, 2030"], "less than 0.01%"),
            (["?", *closed[1:]], "Check the focused page"),
            (["Dec 1, 2029, 2:23 PM GMT+24", *closed[1:]], "rows do not match"),
            (["Dec 1, 2029, 2:23 PM UTC-3:60", *closed[1:]], "rows do not match"),
            (["Dec 1, 2029, 2:23 PM GMT+5:30", *closed[1:]], "Correct --timezone"),
        ):
            visible = {"capture_dashboard": lambda *args: [row]}
            output = io.StringIO()
            with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                    mock.patch.object(D["time"], "time", lambda: NOW), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    contextlib.redirect_stdout(output), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertIn(message, raised.exception.code)
            if row == closed:
                self.assertIn("Select an account or grant with available credit, then run again", raised.exception.code)
            self.assertEqual(output.getvalue(), "")

    def test_command_says_when_its_own_options_are_wrong(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        zone = ["--timezone", "America/New_York"]
        for source, *options in (
            ("claude", "--timezone", "America/Nowhere", "--map", "This week=main"),
            ("claude", *zone, "--map", "This week"),
            ("claude", *zone),
            ("claude", *zone, "--map", "This week=main", "--unknown"),
            ("openai", *zone, "--map", "credit=grant"),
            ("anthropic", *zone, "--map", "credit=grant", "--account", "Example"),
        ):
            capture = mock.Mock()
            argv = ["dashboard.py", source, "--browser", "safari", *options]
            with self.subTest(source=source, options=options):
                with mock.patch.object(D["runpy"], "run_path", return_value={"capture_dashboard": capture}), \
                        mock.patch.object(D["sys"], "argv", argv), \
                        self.assertRaises(SystemExit) as raised:
                    run(path, run_name="__main__")
                self.assertIn("the command is invalid", raised.exception.code)
                self.assertNotIn("Check the focused page", raised.exception.code)
                capture.assert_not_called()

    def test_positive_grants_require_receipt_before_expiration_and_observation(self):
        for source in ("openai", "anthropic"):
            def read(received, expires="Jan 5, 2030"):
                row = (
                    ["Promo", "$40 of $40", "API", expires, received]
                    if source == "anthropic"
                    else [received, "Active", "$40 / $40", expires]
                )
                return D["grants"](source, [row], ZONE, NOW, "Promo")

            for start in ("Dec 31, 2029", "Jan 1, 2030", "Jan 1, 2030, 12:00 PM EST"):
                self.assertEqual(read(start), (10000, NOW + 3 * 86400 + 43200))
            for start in ("Jan 1, 2030, 12:01 PM EST", "Jan 2, 2030", "Jan 6, 2030", "unknown"):
                with self.subTest(source=source, start=start), self.assertRaises(ValueError):
                    read(start)
            with self.assertRaises(ValueError):
                read("Dec 31, 2029", "Jan 1, 2030, 12:00 PM EST")

    def test_outside_north_america_a_browser_writes_the_offset(self):
        for name, month, clock, shown in (
            ("Europe/London", 2, "2:23 PM", "GMT"),
            ("Europe/London", 2, "2:23 PM", "GMT+0"),
            ("Europe/Lisbon", 2, "2:23 PM", "GMT"),
            ("Europe/Berlin", 2, "3:23 PM", "GMT+1"),
            ("Europe/Berlin", 7, "4:23 PM", "GMT+2"),
            ("Asia/Kolkata", 2, "7:53 PM", "GMT+5:30"),
            ("America/St_Johns", 2, "10:53 AM", "GMT-3:30"),
        ):
            time = datetime.datetime(2030, month, 4, 14, 23, tzinfo=ZoneInfo("UTC"))
            label = f"{time:%b} 4, 2030, {clock} "
            with self.subTest(name=name, shown=shown):
                self.assertEqual(D["date_time"](label + shown, ZoneInfo(name)), time.timestamp())
                for other in ("GMT+3", "GMT-1", "GMT+5", "GMT+10", "GMT+", "EST"):
                    with self.assertRaises(ValueError):
                        D["date_time"](label + other, ZoneInfo(name))

    def test_padded_numeric_offsets_match_the_same_iana_zone(self):
        stamp = int(datetime.datetime(2030, 2, 4, 14, 23, tzinfo=ZoneInfo("UTC")).timestamp())
        zone = ZoneInfo("Europe/Berlin")
        for shown in ("GMT+01", "GMT+1:00", "GMT+01:00", "UTC+1", "UTC+01:00"):
            with self.subTest(shown=shown):
                self.assertEqual(D["date_time"](f"Feb 4, 2030, 3:23 PM {shown}", zone), stamp)

    def test_shared_numeric_time_zone_suffixes_are_canonicalized_once(self):
        scans = 0
        real_fullmatch = D["re"].fullmatch

        def counted(pattern, value):
            nonlocal scans
            if pattern.startswith("(?:GMT|UTC)([+-])"):
                scans += 1
            return real_fullmatch(pattern, value)

        class Regex:
            @staticmethod
            def fullmatch(pattern, value):
                return counted(pattern, value)

        rows = [
            [
                "Dec 1, 2029",
                "Active",
                "$40 / $40",
                f"Jan 5, 2030, 2:{minute:02d} PM UTC-5",
            ]
            for minute in range(20)
        ]
        getattr(D["offset_key"], "cache_clear", lambda: None)()
        with mock.patch.dict(D["grants"].__globals__, {"re": Regex}):
            result = D["grants"]("openai", rows, ZONE, NOW, None)
        self.assertEqual(
            result,
            (10000, int(datetime.datetime(2030, 1, 5, 19, tzinfo=ZoneInfo("UTC")).timestamp())),
        )
        self.assertEqual(scans, 1)

    def test_command_says_when_the_displayed_time_zone_does_not_match(self):
        row = ["Dec 1, 2029", "Active", "$40 / $40", "Jan 5, 2030, 2:23 PM GMT"]
        argv = [
            "dashboard.py", "openai", "--browser", "safari", "--account", "Example",
            "--timezone", "America/New_York", "--map", "credit=grant",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": lambda *args: [row]}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("displayed time zone does not match", raised.exception.code)
        self.assertIn("--timezone 'America/New_York'", raised.exception.code)
        self.assertIn("Correct --timezone", raised.exception.code)
        self.assertNotIn("Check the focused page", raised.exception.code)

    def test_mismatched_date_suffix_never_reaches_the_log(self):
        row = ["Dec 1, 2029", "Active", "$40 / $40", "Jan 5, 2030, 2:23 PM TOKEN"]
        argv = [
            "dashboard.py", "openai", "--browser", "safari", "--account", "Example",
            "--timezone", "America/New_York", "--map", "credit=grant",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": lambda *args: [row]}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertNotIn("TOKEN", raised.exception.code)
        self.assertIn("displayed time zone does not match", raised.exception.code)

    def test_unexpected_date_suffix_never_leaks_page_text_to_the_log(self):
        row = ["Dec 1, 2029", "Active", "$40 / $40", "Jan 5, 2030, 2:23 PM page-secret-token"]
        argv = [
            "dashboard.py", "openai", "--browser", "safari", "--account", "Example",
            "--timezone", "America/New_York", "--map", "credit=grant",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": lambda *args: [row]}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertNotIn("page-secret-token", raised.exception.code)
        self.assertIn("Check the focused page", raised.exception.code)

    def test_clock_and_currency_ambiguity_fail_closed(self):
        for value in [
            "Mar 10, 2030, 2:35 AM EST",
            "Nov 3, 2030, 1:15 AM EDT",
            "Feb 4, 2030, 1:01 PM UTC",
        ]:
            with self.assertRaises(ValueError):
                D["date_time"](value, ZONE)
        for value in ["1,20", "-$1.23", "$4.3", "$20,19.50", "USD 50", "1/3", "$1E2"]:
            with self.assertRaises(ValueError):
                D["dollars"](value)

    def test_dst_boundary_suffix_is_not_reported_as_a_time_zone_mismatch(self):
        for value in ("Nov 3, 2030, 1:15 AM EST", "Mar 10, 2030, 2:35 AM EDT"):
            with self.subTest(value=value), self.assertRaises(ValueError) as raised:
                D["date_time"](value, ZONE)
            self.assertNotIsInstance(raised.exception, D["TimeZoneMismatch"])
        with self.assertRaises(D["TimeZoneMismatch"]):
            D["date_time"]("Nov 3, 2030, 1:15 AM GMT", ZONE)

    def test_date_times_reject_browser_text_with_the_wrong_case_or_spacing(self):
        valid = "Feb 4, 2030, 2:23 PM EST"
        self.assertEqual(
            D["date_time"](valid, ZONE),
            int(datetime.datetime(2030, 2, 4, 19, 23, tzinfo=ZoneInfo("UTC")).timestamp()),
        )
        for value in (
            "feb 4, 2030, 2:23 PM EST",
            "Feb 4, 2030, 2:23 pm EST",
            "Feb  4, 2030, 2:23 PM EST",
        ):
            with self.subTest(value=value), self.assertRaises(ValueError):
                D["date_time"](value, ZONE)

    def test_date_only_grants_stop_at_the_first_instant_of_a_dst_date(self):
        # Havana skips midnight in March and repeats it in November.
        havana = ZoneInfo("America/Havana")
        for label, month, day, hour in (("Mar 10, 2030", 3, 10, 5), ("Nov 3, 2030", 11, 3, 4)):
            first = int(datetime.datetime(2030, month, day, hour, tzinfo=ZoneInfo("UTC")).timestamp())
            self.assertEqual(D["date_time"](label, havana), first)
            row = ["Dec 1, 2029", "Active", "$40 / $40", label]
            self.assertEqual(D["grants"]("openai", [row], havana, NOW, None), (10000, first))
        for value in ("Mar 10, 2030, 12:30 AM CST", "Nov 3, 2030, 12:30 AM CDT"):
            with self.assertRaises(ValueError):
                D["date_time"](value, havana)

    def test_date_only_grants_reject_a_skipped_calendar_date(self):
        apia = ZoneInfo("Pacific/Apia")
        now = int(datetime.datetime(2011, 12, 1, tzinfo=apia).timestamp())
        row = ["Nov 1, 2011", "Active", "$40 / $40", "Dec 30, 2011"]
        with self.assertRaises(ValueError):
            D["grants"]("openai", [row], apia, now, None)
        row[3] = "Dec 31, 2011"
        self.assertEqual(
            D["grants"]("openai", [row], apia, now, None),
            (10000, int(datetime.datetime(2011, 12, 31, tzinfo=apia).timestamp())),
        )

    def test_expired_grants_must_expire_by_observation_time(self):
        active = ["Dec 1, 2029", "Active", "$54.00 / $120.00", "Jan 4, 2030"]
        for expires in ("-", "\u2013", "\u2014", "Never", "None", "N/A", "Dec 31, 2029", "Jan 1, 2030, 12:00 PM EST"):
            expired = ["Nov 1, 2029", "Expired", "$0.00 / $120.00", expires]
            self.assertEqual(
                D["grants"]("openai", [expired, active], ZONE, NOW, None)[0], 4500
            )
            with self.assertRaises(D["NoEligibleGrant"]):
                D["grants"]("openai", [expired], ZONE, NOW, None)
        for expires in ("unknown", "Jan 1, 2030, 12:01 PM EST", "Jan 5, 2030"): 
            expired = ["Nov 1, 2029", "Expired", "$0.00 / $120.00", expires]
            for table in ([expired], [expired, active]):
                with self.assertRaises(ValueError) as raised:
                    D["grants"]("openai", table, ZONE, NOW, None)
                self.assertNotIsInstance(raised.exception, D["NoEligibleGrant"])

    def test_empty_meter_page_names_the_missing_meter(self):
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": lambda *args: []}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("no meter labeled 'This week' is visible", raised.exception.code)
        self.assertNotIn("Check the focused page", raised.exception.code)

    def test_command_names_a_mapped_meter_missing_from_the_page(self):
        rows = [["Unmapped meter", "0% used", "Resets Thursday 6:00 PM"]]
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": lambda *args: rows}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("no meter labeled 'This week' is visible", raised.exception.code)
        self.assertIn("correct the LABEL in --map", raised.exception.code)
        self.assertNotIn("Check the focused page", raised.exception.code)

    def test_stdout_write_failure_is_reported_before_success(self):
        rows = [["This week", "100% used", "Resets Thursday 6:00 PM"]]

        class ShortWrite(io.StringIO):
            def write(self, text):
                return super().write(text[:1])

        class Closing:
            def write(self, text):
                return len(text)

            def flush(self):
                raise BrokenPipeError()

        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": lambda *args: rows}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv):
            for output in (Closing(), ShortWrite()):
                with self.subTest(output=output), contextlib.redirect_stdout(output):
                    with self.assertRaises(SystemExit) as raised:
                        run(path, run_name="__main__")
                    self.assertIn("could not be written to standard output", raised.exception.code)
                    self.assertNotIn("Check the focused page", raised.exception.code)

    def test_closed_stdout_is_never_reported_as_success(self):
        rows = [["This week", "100% used", "Resets Thursday 6:00 PM"]]
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": lambda *args: rows}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                mock.patch.object(D["sys"], "stdout", None), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("could not be written to standard output", raised.exception.code)

    def test_stdout_write_failure_says_what_to_do_next(self):
        rows = [["This week", "100% used", "Resets Thursday 6:00 PM"]]
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": lambda *args: rows}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                mock.patch.object(D["sys"], "stdout", None), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("Check the output destination or pipe, then run again.", raised.exception.code)

    def test_command_says_when_the_page_reader_cannot_be_loaded(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        for broken in (
            FileNotFoundError(),
            SyntaxError(),
            SystemExit(0),
            SystemExit("loader secret"),
            {},
            {"capture_dashboard": None},
        ):
            with self.subTest(broken=broken):
                with mock.patch.object(D["runpy"], "run_path", side_effect=[broken]), \
                        mock.patch.object(D["sys"], "argv", argv), \
                        self.assertRaises(SystemExit) as raised:
                    run(path, run_name="__main__")
                self.assertIn("visible.py could not be loaded", raised.exception.code)
                self.assertNotIn("loader secret", raised.exception.code)
                self.assertNotIn("Check the focused page", raised.exception.code)

    def test_malformed_account_or_grant_never_reaches_page_capture(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        zone = ["--timezone", "America/New_York"]
        for source, *options in (
            ("openai", *zone, "--map", "credit=grant", "--account", "Example\nExtra"),
            ("openai", *zone, "--map", "credit=grant", "--account", " Example "),
            ("openai", *zone, "--map", "credit=grant", "--account", "a" * 129),
            ("anthropic", *zone, "--map", "credit=grant", "--account", "Example", "--grant", "Promo\nExtra"),
            ("anthropic", *zone, "--map", "credit=grant", "--account", "Example", "--grant", "a" * 129),
            ("claude", *zone, "--map", "This week=main", "--account", ""),
        ):
            capture = mock.Mock()
            argv = ["dashboard.py", source, "--browser", "safari", *options]
            with self.subTest(source=source, options=options):
                with mock.patch.object(D["runpy"], "run_path", return_value={"capture_dashboard": capture}), \
                        mock.patch.object(D["sys"], "argv", argv), \
                        self.assertRaises(SystemExit) as raised:
                    run(path, run_name="__main__")
                self.assertIn("the command is invalid", raised.exception.code)
                capture.assert_not_called()

    def test_timezone_keys_cannot_reach_files_outside_the_zone_database(self):
        keys = []

        def load(key):
            keys.append(key)
            raise ValueError()

        for key in (
            "../Outside",
            "/outside",
            "America//New_York",
            "America/../New_York",
            "America/New_York/",
        ):
            keys.clear()
            argv = [
                "dashboard.py", "claude", "--browser", "safari",
                "--timezone", key, "--map", "This week=main",
            ]
            with self.subTest(key=key), \
                    mock.patch.dict(D["main"].__globals__, {"ZoneInfo": load}), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(D["InvalidCommand"]) as raised:
                D["main"]()
            self.assertIn("not a valid IANA time zone", str(raised.exception))
            self.assertEqual(keys, [])

    def test_help_explains_credit_mapping_for_api_grants(self):
        output = io.StringIO()
        with mock.patch.object(D["sys"], "argv", ["dashboard.py", "--help"]), \
                contextlib.redirect_stdout(output), \
                self.assertRaises(SystemExit) as raised:
            D["main"]()
        self.assertEqual(raised.exception.code, 0)
        self.assertIn("credit=WINDOW", output.getvalue())

    def test_command_parses_each_valid_mapping_once(self):
        splits = 0

        class Mapping(str):
            def split(self, sep=None, maxsplit=-1):
                nonlocal splits
                splits += 1
                return super().split(sep, maxsplit)

        rows = [
            [f"Meter {i}", "0% used", "Resets Thursday 6:00 PM"]
            for i in range(20)
        ]
        mappings = [Mapping(f"Meter {i}=win_{i}") for i in range(20)]
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York",
        ]
        for mapping in mappings:
            argv += ["--map", mapping]
        output = io.StringIO()
        visible = {"capture_dashboard": lambda *args: rows}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                contextlib.redirect_stdout(output):
            D["main"]()
        result = json.loads(output.getvalue())
        self.assertEqual(len(result["windows"]), 20)
        self.assertEqual(splits, 20)

    def test_claude_normalize_scans_rows_once_for_multiple_mappings(self):
        scans = 0

        class Rows(list):
            def __iter__(self):
                nonlocal scans
                scans += 1
                return super().__iter__()

        rows = Rows(
            [
                ["This week", "36.123% used", "Resets Thursday 6:00 PM"],
                ["Claude Duet credit", "$3.48 / $15 USD used", "Resets Thu 6:00 PM"],
                ["24-hour limit", "$3.21 / $20 USD used", "Resets at 9:08 AM"],
            ]
        )
        result = D["normalize"](
            "claude",
            rows,
            ZONE,
            NOW,
            ["This week=main", "Claude Duet credit=duet", "24-hour limit=day"],
        )
        self.assertEqual(set(result["windows"]), {"main", "duet", "day"})
        self.assertEqual(scans, 1)

    def test_claude_normalize_indexes_each_mapped_meter_once(self):
        hashes = 0

        class Label(str):
            def __hash__(self):
                nonlocal hashes
                hashes += 1
                return super().__hash__()

        rows = [
            [Label(f"Meter {i}"), "0% used", "Resets Thursday 6:00 PM"]
            for i in range(20)
        ]
        mappings = [f"Meter {i}=win_{i}" for i in range(20)]
        result = D["normalize"]("claude", rows, ZONE, NOW, mappings)
        self.assertEqual(len(result["windows"]), 20)
        self.assertEqual(hashes, 40)

    def test_claude_normalize_reads_each_mapped_meter_once(self):
        hashes = 0

        class Key(str):
            def __hash__(self):
                nonlocal hashes
                hashes += 1
                return super().__hash__()

        rows = [
            [f"Meter {i}", "0% used", "Resets Thursday 6:00 PM"]
            for i in range(20)
        ]
        mapped = {Key(f"Meter {i}"): f"win_{i}" for i in range(20)}
        hashes = 0
        result = D["normalize"](
            "claude", rows, ZONE, NOW, [], mapped=mapped
        )
        self.assertEqual(len(result["windows"]), 20)
        self.assertEqual(hashes, 20)

    def test_claude_normalize_resolves_a_shared_reset_once(self):
        class CountedZone(datetime.tzinfo):
            def __init__(self, inner):
                self.inner = inner
                self.conversions = 0

            def utcoffset(self, dt):
                return self.inner.utcoffset(dt)

            def dst(self, dt):
                return self.inner.dst(dt)

            def tzname(self, dt):
                return self.inner.tzname(dt)

            def fromutc(self, dt):
                self.conversions += 1
                return self.inner.fromutc(dt.replace(tzinfo=self.inner)).replace(
                    tzinfo=self
                )

        zone = CountedZone(ZONE)
        rows = [
            [f"Meter {i}", "0% used", "Resets Thursday 6:00 PM"]
            for i in range(20)
        ]
        mappings = [f"Meter {i}=win_{i}" for i in range(20)]
        result = D["normalize"]("claude", rows, zone, NOW, mappings)
        self.assertEqual(len(result["windows"]), 20)
        self.assertLessEqual(zone.conversions, 4)

    def test_claude_normalize_indexes_each_reset_once(self):
        hashes = 0

        class Reset(str):
            def __hash__(self):
                nonlocal hashes
                hashes += 1
                return super().__hash__()

        rows = [
            [f"Meter {i}", "0% used", Reset(f"Resets Thursday 1:{i:02d} PM")]
            for i in range(20)
        ]
        mappings = [f"Meter {i}=win_{i}" for i in range(20)]
        result = D["normalize"]("claude", rows, ZONE, NOW, mappings)
        self.assertEqual(len(result["windows"]), 20)
        self.assertEqual(hashes, 20)

    def test_claude_normalize_computes_local_today_once_across_resets(self):
        class CountedZone(datetime.tzinfo):
            def __init__(self, inner):
                self.inner = inner
                self.conversions = 0

            def utcoffset(self, dt):
                return self.inner.utcoffset(dt)

            def dst(self, dt):
                return self.inner.dst(dt)

            def tzname(self, dt):
                return self.inner.tzname(dt)

            def fromutc(self, dt):
                self.conversions += 1
                return self.inner.fromutc(dt.replace(tzinfo=self.inner)).replace(
                    tzinfo=self
                )

        zone = CountedZone(ZONE)
        rows = [
            [f"Meter {i}", "0% used", f"Resets Thursday 1:{i:02d} PM"]
            for i in range(20)
        ]
        mappings = [f"Meter {i}=win_{i}" for i in range(20)]
        result = D["normalize"]("claude", rows, zone, NOW, mappings)
        self.assertEqual(len(result["windows"]), 20)
        self.assertEqual(zone.conversions, 1)

    def test_claude_same_day_resets_convert_only_the_observation_time(self):
        rows = [
            [f"Meter {i}", "0% used", f"Resets at 1:{i:02d} PM"]
            for i in range(20)
        ]
        mappings = [f"Meter {i}=win_{i}" for i in range(20)]
        clock = mock.Mock(wraps=datetime.datetime)
        with mock.patch.dict(D["normalize"].__globals__, {"datetime": clock}):
            result = D["normalize"]("claude", rows, ZONE, NOW, mappings)
        clock.fromtimestamp.assert_called_once_with(NOW, ZONE)
        for i in range(20):
            self.assertEqual(result["windows"][f"win_{i}"]["reset_at"], NOW + 3600 + i * 60)

    def test_claude_normalize_reads_shared_meter_values_once(self):
        calls = []
        real_meter = D["claude_meter"]

        def counted(value):
            calls.append(value)
            return real_meter(value)

        rows = [
            [f"Meter {i}", "0% used", "Resets Thursday 6:00 PM"]
            for i in range(20)
        ]
        mappings = [f"Meter {i}=win_{i}" for i in range(20)]
        with mock.patch.dict(D["normalize"].__globals__, {"claude_meter": counted}):
            result = D["normalize"]("claude", rows, ZONE, NOW, mappings)
        self.assertEqual(len(result["windows"]), 20)
        self.assertEqual(calls, ["0% used"])

    def test_claude_normalize_parses_shared_meter_amounts_once(self):
        calls = []
        real_dollars = D["dollars"]

        def counted(value):
            calls.append(value)
            return real_dollars(value)

        rows = [
            [f"Meter {i}", f"${i} / $25 USD used", "Resets Thursday 6:00 PM"]
            for i in range(1, 21)
        ]
        mappings = [f"Meter {i}=win_{i}" for i in range(1, 21)]
        with mock.patch.dict(D["normalize"].__globals__, {"dollars": counted}):
            result = D["normalize"]("claude", rows, ZONE, NOW, mappings)
        self.assertEqual(len(result["windows"]), 20)
        self.assertEqual(result["windows"]["win_1"]["remaining_bps"], 9600)
        self.assertEqual(len(calls), 21)
        self.assertEqual(calls.count("$25"), 1)

    def test_invalid_command_names_the_failing_option(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        zone = ["--timezone", "America/New_York"]
        for source, options, expected in (
            ("claude", ["--timezone", "America/Nowhere", "--map", "This week=main"], "--timezone 'America/Nowhere'"),
            ("claude", [*zone, "--map", "This week"], "--map must use unique LABEL=WINDOW pairs"),
            (
                "claude", [*zone, "--map", "This week=main", "--map", "This week=other"],
                "--map repeats LABEL 'This week'. Map each label only once",
            ),
            (
                "claude", [*zone, "--map", "This week=main", "--map", "24-hour limit=main"],
                "--map repeats WINDOW 'main'. Give each label a different window",
            ),
            ("claude", [*zone], "required: --map"),
            ("claude", [*zone, "--map", "This week=main", "--unknown"], "unrecognized arguments: --unknown"),
            ("openai", [*zone, "--map", "credit=grant"], "--account is required"),
            ("anthropic", [*zone, "--map", "credit=grant", "--account", "Example"], "--grant is required"),
        ):
            argv = ["dashboard.py", source, "--browser", "safari", *options]
            with self.subTest(source=source, options=options):
                with mock.patch.object(D["sys"], "argv", argv), \
                        self.assertRaises(SystemExit) as raised:
                    run(path, run_name="__main__")
                self.assertIn(expected, raised.exception.code)

    def test_invalid_command_escapes_control_characters_in_error_output(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
            "--bad\nforged\x1b[31m",
        ]
        with mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertTrue(raised.exception.code.isprintable())
        self.assertNotIn("\n", raised.exception.code)
        self.assertNotIn("\x1b", raised.exception.code)
        self.assertIn("--bad\\nforged\\x1b[31m", raised.exception.code)

    def test_destinations_checks_unique_windows_without_linear_scans(self):
        comparisons = 0

        class Counted(str):
            def __eq__(self, other):
                nonlocal comparisons
                comparisons += 1
                return super().__eq__(other)

            __hash__ = str.__hash__

        class Mapping(str):
            def split(self, sep=None, maxsplit=-1):
                key, dest = super().split(sep, maxsplit)
                return [key, Counted(dest)]

        mappings = [Mapping(f"Meter {i}=win_{i}") for i in range(50)]
        result = D["destinations"]("claude", mappings)
        self.assertEqual(len(result), 50)
        self.assertLessEqual(comparisons, 5)
        with self.assertRaises(ValueError):
            D["destinations"]("claude", ["Meter 1=same", "Meter 2=same"])

    def test_destinations_indexes_each_window_once(self):
        hashes = 0

        class Window(str):
            def __hash__(self):
                nonlocal hashes
                hashes += 1
                return super().__hash__()

        class Mapping(str):
            def split(self, sep=None, maxsplit=-1):
                key, dest = super().split(sep, maxsplit)
                return [key, Window(dest)]

        mappings = [Mapping(f"Meter {i}=win_{i}") for i in range(20)]
        result = D["destinations"]("claude", mappings)
        self.assertEqual(len(result), 20)
        self.assertEqual(hashes, 20)

    def test_claude_malformed_rows_raise_value_error(self):
        valid = ["This week", "0% used", "Resets Thursday 6:00 PM"]
        for rows in (
            [[]],
            [[], valid],
            [[["This week"], "0% used", "Resets Thursday 6:00 PM"]],
            ["abc"],
        ):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                D["normalize"]("claude", rows, ZONE, NOW, ["This week=main"])

    def test_grok_malformed_rows_raise_value_error(self):
        for rows in (
            {"weekly": 1},
            [None],
            [["weekly", None, "Resets Jan 7, 2030 (UTC)"]],
            [["weekly", "1% used", None]],
            ["abc"],
        ):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                D["normalize"]("grok", rows, ZONE, NOW, ["weekly=plan"])

    def test_claude_non_string_meter_cells_raise_value_error(self):
        for rows in (
            [["This week", None, "Resets Thursday 6:00 PM"]],
            [["This week", "0% used", None]],
            123,
        ):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                D["normalize"]("claude", rows, ZONE, NOW, ["This week=main"])

    def test_map_error_and_help_say_what_a_window_may_contain(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        argv = [
            "dashboard.py", "claude", "--browser", "safari", "--timezone",
            "America/New_York", "--map", "This week=claude.main",
        ]
        with mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("1-96 letters, digits, '_' or '-'", raised.exception.code)
        self.assertNotIn("Check the focused page", raised.exception.code)
        output = io.StringIO()
        with mock.patch.object(D["sys"], "argv", ["dashboard.py", "--help"]), \
                contextlib.redirect_stdout(output), \
                self.assertRaises(SystemExit):
            D["main"]()
        self.assertIn("1-96letters,digits,'_'or'-'", "".join(output.getvalue().split()))

    def test_claude_normalize_only_indexes_mapped_meters(self):
        rows = [["This week", "0% used", "Resets Thursday 6:00 PM"]] + [
            [f"Unused meter {i}", "0% used", "Resets Thursday 6:00 PM"]
            for i in range(1000)
        ]
        D["normalize"]("claude", rows[:1], ZONE, NOW, ["This week=main"])
        was_tracing = tracemalloc.is_tracing()
        if not was_tracing:
            tracemalloc.start()
        try:
            tracemalloc.reset_peak()
            before, _ = tracemalloc.get_traced_memory()
            result = D["normalize"]("claude", rows, ZONE, NOW, ["This week=main"])
            _, peak = tracemalloc.get_traced_memory()
        finally:
            if not was_tracing:
                tracemalloc.stop()
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 10000)
        self.assertLess(peak - before, 10000)

    def test_claude_meter_labels_may_contain_equals_signs(self):
        rows = [["input=output", "0% used", "Resets Thursday 6:00 PM"]]
        result = D["normalize"](
            "claude", rows, ZONE, NOW, ["input=output=main"]
        )
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 10000)

    def test_destinations_malformed_mappings_raise_value_error(self):
        for mappings in (123, "This week=main", [None], ["This week=main", 1]):
            with self.subTest(mappings=mappings), self.assertRaises(ValueError):
                D["destinations"]("claude", mappings)

    def test_destinations_rejects_unknown_sources(self):
        for source in ("unknown", "", None):
            with self.subTest(source=source), self.assertRaises(ValueError):
                D["destinations"](source, ["credit=main"])

    def test_spring_forward_search_reads_lower_bound_offset_once(self):
        class CountedZone(datetime.tzinfo):
            def __init__(self, inner):
                self.inner = inner
                self.offsets = 0

            def utcoffset(self, dt):
                self.offsets += 1
                return self.inner.utcoffset(dt)

            def dst(self, dt):
                return self.inner.dst(dt)

            def tzname(self, dt):
                return self.inner.tzname(dt)

            def fromutc(self, dt):
                return self.inner.fromutc(dt.replace(tzinfo=self.inner)).replace(
                    tzinfo=self
                )

        zone = CountedZone(ZONE)
        now = int(datetime.datetime(2030, 3, 10, 3, 15, tzinfo=ZONE).timestamp())
        self.assertEqual(
            D["next_reset"]("Resets at 2:30 AM", zone, now),
            int(datetime.datetime(2030, 3, 11, 2, 30, tzinfo=ZONE).timestamp()),
        )
        self.assertLessEqual(zone.offsets, 22)

    def test_grants_resolves_shared_timestamps_once(self):
        calls = []
        real_date_time = D["date_time"]

        def counted(value, zone):
            calls.append(value)
            return real_date_time(value, zone)

        rows = [
            ["Dec 1, 2029, 12:00 PM EST", "Inactive", f"${i} / $100", "Jan 5, 2030, 2:23 PM EST"]
            for i in range(1, 20)
        ] + [
            ["Dec 1, 2029, 12:00 PM EST", "Active", "$40 / $100", "Jan 5, 2030, 2:23 PM EST"]
        ]
        with mock.patch.dict(D["grants"].__globals__, {"date_time": counted}):
            result = D["grants"]("openai", rows, ZONE, NOW, None)
        self.assertEqual(
            result,
            (4000, int(datetime.datetime(2030, 1, 5, 14, 23, tzinfo=ZONE).timestamp())),
        )
        self.assertEqual(
            calls,
            ["Dec 1, 2029, 12:00 PM EST", "Jan 5, 2030, 2:23 PM EST"],
        )

    def test_unambiguous_timestamps_do_not_round_trip(self):
        calls = []

        class CountedDatetime:
            @staticmethod
            def fromtimestamp(*args):
                calls.append(args)
                return datetime.datetime.fromtimestamp(*args)

        local = datetime.datetime(2030, 1, 1, 12)
        with mock.patch.dict(D["timestamp"].__globals__, {"datetime": CountedDatetime}):
            self.assertEqual(D["timestamp"](local, ZONE), NOW)
        self.assertEqual(calls, [])

    def test_map_error_and_help_explain_weekly_mapping_for_grok(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        argv = [
            "dashboard.py", "grok", "--browser", "safari", "--timezone",
            "America/New_York", "--map", "This week=plan",
        ]
        with mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("weekly=WINDOW for grok", raised.exception.code)
        self.assertNotIn("Check the focused page", raised.exception.code)
        output = io.StringIO()
        with mock.patch.object(D["sys"], "argv", ["dashboard.py", "--help"]), \
                contextlib.redirect_stdout(output), \
                self.assertRaises(SystemExit) as raised:
            D["main"]()
        self.assertEqual(raised.exception.code, 0)
        self.assertIn("weekly=WINDOWforgrok", "".join(output.getvalue().split()))

    def test_grok_validation_order_rejects_duplicates_and_bad_resets_first(self):
        weekly = ["weekly", "1% used", "Resets Jan 7, 2030 (UTC)"]
        seen = []
        real_meter_row = D["meter_row"]

        def counted_row(row):
            seen.append(row)
            return real_meter_row(row)

        with mock.patch.dict(D["normalize"].__globals__, {"meter_row": counted_row}):
            with self.assertRaises(ValueError):
                D["normalize"]("grok", [weekly, weekly, None], ZONE, NOW, ["weekly=plan"])
        self.assertEqual(len(seen), 2)

        meter_calls = []

        def counted_meter(value):
            meter_calls.append(value)
            return D["claude_meter"](value)

        with mock.patch.dict(D["normalize"].__globals__, {"claude_meter": counted_meter}):
            with self.assertRaises(ValueError):
                D["normalize"]("grok", [["weekly", "bad% used", "soon"]], ZONE, NOW, ["weekly=plan"])
        self.assertEqual(meter_calls, [])

    def test_discard_output_does_not_buffer_reader_noise(self):
        buffers = []
        real_string_io = io.StringIO

        def counted_buffer(*args, **kwargs):
            buffer = real_string_io(*args, **kwargs)
            buffers.append(buffer)
            return buffer

        with mock.patch.object(D["io"], "StringIO", side_effect=counted_buffer):
            with D["discard_output"]():
                for _ in range(10):
                    print("x" * 10000)
                    print("y" * 10000, file=D["sys"].stderr)
        self.assertEqual(buffers, [])

    def test_discard_output_redirects_original_streams_without_file_descriptors(self):
        for name in ("__stdout__", "__stderr__"):
            stream = io.StringIO()
            with self.subTest(name=name), mock.patch.object(D["sys"], name, stream):
                with self.assertRaises(RuntimeError), D["discard_output"]():
                    getattr(D["sys"], name).write("page secret")
                    raise RuntimeError()
                self.assertIs(getattr(D["sys"], name), stream)
                self.assertEqual(stream.getvalue(), "")

    def test_discard_output_drops_text_buffered_in_the_original_streams(self):
        for fd, name in ((1, "__stdout__"), (2, "__stderr__"), (1, "stdout"), (2, "stderr")):
            saved = os.dup(fd)
            try:
                with self.subTest(name=name), tempfile.TemporaryFile() as target:
                    os.dup2(target.fileno(), fd)
                    with open(fd, "w", closefd=False) as stream, \
                            mock.patch.object(D["sys"], name, stream):
                        with D["discard_output"]():
                            D["sys"].__dict__[name].write("page secret")
                            stream.write("saved stream secret")
                    target.seek(0)
                    self.assertEqual(target.read(), b"")
            finally:
                os.dup2(saved, fd)
                os.close(saved)

    def test_discard_output_preserves_text_buffered_before_entering(self):
        for fd, current, original in ((1, "stdout", "__stdout__"), (2, "stderr", "__stderr__")):
            saved = os.dup(fd)
            try:
                with self.subTest(stream=current), tempfile.TemporaryFile() as target:
                    os.dup2(target.fileno(), fd)
                    with open(fd, "w", closefd=False) as stream, \
                            mock.patch.object(D["sys"], current, stream), \
                            mock.patch.object(D["sys"], original, stream):
                        getattr(D["sys"], current).write("before ")
                        with D["discard_output"]():
                            getattr(D["sys"], current).write("during ")
                            getattr(D["sys"], original).write("secret ")
                        getattr(D["sys"], current).write("after")
                    target.seek(0)
                    self.assertEqual(target.read(), b"before after")
            finally:
                os.dup2(saved, fd)
                os.close(saved)

    def test_discard_output_stops_if_saving_an_open_descriptor_fails(self):
        error = OSError(errno.EPERM, "cannot duplicate output descriptor")
        with mock.patch.object(D["fcntl"], "fcntl", side_effect=error), \
                self.assertRaises(OSError) as raised:
            with D["discard_output"]():
                self.fail("page reader ran with unredirected output")
        self.assertIs(raised.exception, error)

    def test_output_redirection_failure_is_not_blamed_on_the_reader(self):
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        error = OSError(errno.EMFILE, "too many open files")
        with mock.patch.object(D["fcntl"], "fcntl", side_effect=error):
            with mock.patch.object(D["sys"], "argv", argv):
                with self.assertRaises(SystemExit) as raised:
                    run(path, run_name="__main__")
        self.assertIn("output redirection failed", raised.exception.code)
        self.assertIn("Close unused files or programs", raised.exception.code)
        self.assertNotIn("visible.py could not be loaded", raised.exception.code)
        self.assertNotIn("Check the focused page", raised.exception.code)

    def test_discard_output_recloses_standard_descriptors_reused_by_the_reader(self):
        saved = os.dup(2)
        try:
            os.close(2)
            with D["discard_output"]():
                reused = os.open(os.devnull, os.O_WRONLY)
                self.assertEqual(reused, 2)
            with self.assertRaises(OSError):
                os.fstat(2)
        finally:
            os.dup2(saved, 2)
            os.close(saved)

    def test_discard_output_handles_closed_standard_descriptors(self):
        saved = {fd: os.dup(fd) for fd in (1, 2)}
        try:
            os.close(1)
            os.close(2)
            with D["discard_output"]():
                pass
            for fd in (1, 2):
                with self.assertRaises(OSError):
                    os.fstat(fd)
        finally:
            for fd, copy in saved.items():
                os.dup2(copy, fd)
                os.close(copy)

    def test_redirect_fd_sets_close_on_exec_in_place(self):
        with tempfile.TemporaryFile() as target:
            fd = target.fileno()
            os.set_inheritable(fd, True)
            D["redirect_fd"](fd, fd, inheritable=False)
            self.assertFalse(os.get_inheritable(fd))

    def test_discard_output_preserves_open_and_closed_standard_descriptors(self):
        saved = {fd: os.dup(fd) for fd in (1, 2)}
        try:
            for open_fd, closed_fd in ((1, 2), (2, 1)):
                with self.subTest(open_fd=open_fd, closed_fd=closed_fd), \
                        tempfile.TemporaryFile() as target:
                    D["redirect_fd"](target.fileno(), open_fd, inheritable=False)
                    os.close(closed_fd)
                    with D["discard_output"]():
                        self.assertFalse(os.get_inheritable(open_fd))
                        os.write(open_fd, b"noise")
                        with self.assertRaises(OSError):
                            os.write(closed_fd, b"leak")
                    with self.assertRaises(OSError):
                        os.fstat(closed_fd)
                    self.assertFalse(os.get_inheritable(open_fd))
                    os.write(open_fd, b"ok")
                    target.seek(0)
                    self.assertEqual(target.read(), b"ok")
        finally:
            for fd, copy in saved.items():
                os.dup2(copy, fd)
                os.close(copy)

    def test_command_names_a_missing_anthropic_grant(self):
        argv = [
            "dashboard.py", "anthropic", "--browser", "safari",
            "--account", "Example", "--grant", "Promo",
            "--timezone", "America/New_York", "--map", "credit=promo",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        for row in (
            ["Elsewhere", "$40 of $100", "API", "Jan 5, 2030", "Dec 1, 2029"],
            ["Promo", "$40 of $100", "Batch API", "Jan 5, 2030", "Dec 1, 2029"],
        ):
            visible = {"capture_dashboard": lambda *args, row=row: [row]}
            with self.subTest(row=row), \
                    mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                    mock.patch.object(D["time"], "time", lambda: NOW), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertIn("no API grant named 'Promo' is visible", raised.exception.code)
            self.assertIn("correct --grant", raised.exception.code)
            self.assertNotIn("Check the focused page", raised.exception.code)

    def test_command_names_a_duplicate_mapped_meter(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        for source, row, mapping, label in (
            (
                "claude",
                ["This week", "0% used", "Resets Thursday 6:00 PM"],
                "This week=main",
                "This week",
            ),
            (
                "grok",
                ["weekly", "1% used", "Resets Jan 7, 2030 (UTC)"],
                "weekly=plan",
                "weekly",
            ),
        ):
            argv = [
                "dashboard.py", source, "--browser", "safari",
                "--timezone", "America/New_York", "--map", mapping,
            ]
            visible = {"capture_dashboard": lambda *args, row=row: [row, row]}
            with self.subTest(source=source), \
                    mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                    mock.patch.object(D["time"], "time", lambda: NOW), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertIn(f"more than one meter labeled {label!r} is visible", raised.exception.code)
            self.assertIn("unique LABEL in --map", raised.exception.code)
            self.assertNotIn("Check the focused page", raised.exception.code)

    def test_dates_and_resets_reject_non_ascii_digits(self):
        for value in (
            "Feb \uff14, 2030",
            "Feb 4, 2030, \uff12:23 PM EST",
            "Feb 4, 2030, 2:\uff123 PM EST",
        ):
            with self.subTest(value=value), self.assertRaises(ValueError):
                D["date_time"](value, ZONE)
        with self.assertRaises(ValueError) as raised:
            D["date_time"]("Jan 5, 2030, 2:23 PM GMT+\uff15", ZONE)
        self.assertNotIsInstance(raised.exception, D["TimeZoneMismatch"])
        for label in ("Resets at \uff19:08 AM", "Resets Tuesday 12:\uff100 PM"):
            with self.subTest(label=label), self.assertRaises(ValueError):
                D["next_reset"](label, ZONE, NOW)

    def test_claude_duplicate_mapped_meter_is_reported_before_later_rows(self):
        row = ["This week", "0% used", "Resets Thursday 6:00 PM"]
        with self.assertRaises(D["DuplicateMeter"]):
            D["normalize"]("claude", [row, row, None], ZONE, NOW, ["This week=main"])

    def test_spring_forward_check_does_not_binary_search_offsets(self):
        class CountedZone(datetime.tzinfo):
            def __init__(self, inner):
                self.inner = inner
                self.offsets = 0

            def utcoffset(self, dt):
                self.offsets += 1
                return self.inner.utcoffset(dt)

            def dst(self, dt):
                return self.inner.dst(dt)

            def tzname(self, dt):
                return self.inner.tzname(dt)

            def fromutc(self, dt):
                return self.inner.fromutc(dt.replace(tzinfo=self.inner)).replace(
                    tzinfo=self
                )

        expected = int(datetime.datetime(2030, 3, 11, 2, 30, tzinfo=ZONE).timestamp())
        for hour, minute, limit in ((3, 0, 10), (3, 15, 10), (12, 0, 8)):
            zone = CountedZone(ZONE)
            now = int(datetime.datetime(2030, 3, 10, hour, minute, tzinfo=ZONE).timestamp())
            with self.subTest(hour=hour, minute=minute):
                self.assertEqual(D["next_reset"]("Resets at 2:30 AM", zone, now), expected)
                self.assertLessEqual(zone.offsets, limit)

    def test_invalid_command_says_when_a_map_label_is_unusable(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        for label in ("This  week", "This week\n", "a" * 129):
            argv = [
                "dashboard.py", "claude", "--browser", "safari",
                "--timezone", "America/New_York", "--map", f"{label}=main",
            ]
            with self.subTest(label=label), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertIn(
                "--map LABEL must be 1-128 printable characters with single spaces",
                raised.exception.code,
            )

    def test_named_time_zone_suffixes_skip_offset_formatting(self):
        formats = 0

        class CountedDatetime(datetime.datetime):
            def strftime(self, fmt):
                nonlocal formats
                formats += 1
                return super().strftime(fmt)

        rows = [
            [
                "Dec 1, 2029",
                "Active",
                "$40 / $40",
                f"Jan 5, 2030, 2:{minute:02d} PM EST",
            ]
            for minute in range(20)
        ]
        with mock.patch.dict(D["date_time"].__globals__, {"datetime": CountedDatetime}):
            result = D["grants"]("openai", rows, ZONE, NOW, None)
        self.assertEqual(
            result,
            (10000, int(datetime.datetime(2030, 1, 5, 19, tzinfo=ZoneInfo("UTC")).timestamp())),
        )
        self.assertEqual(formats, 0)

    def test_claude_daily_reset_within_24_hours_skips_local_conversion(self):
        rows = [["24-hour limit", "0% used", "Resets at 9:08 AM"]]
        clock = mock.Mock(wraps=datetime.datetime)
        with mock.patch.dict(D["normalize"].__globals__, {"datetime": clock}):
            result = D["normalize"]("claude", rows, ZONE, NOW, ["24-hour limit=day"])
        self.assertEqual(result["windows"]["day"]["reset_at"], NOW + (21 * 60 + 8) * 60)
        clock.fromtimestamp.assert_called_once_with(NOW, ZONE)

    def test_date_only_grants_skip_round_trip_for_unambiguous_dates(self):
        rows = [
            ["Dec 1, 2029", "Active", "$40 / $40", f"Jan {day}, 2030"]
            for day in range(2, 22)
        ]
        clock = mock.Mock(wraps=datetime.datetime)
        with mock.patch.dict(D["date_time"].__globals__, {"datetime": clock}):
            result = D["grants"]("openai", rows, ZONE, NOW, None)
        self.assertEqual(
            result,
            (10000, int(datetime.datetime(2030, 1, 2, tzinfo=ZONE).timestamp())),
        )
        self.assertEqual(clock.fromtimestamp.call_count, 0)

    def test_date_only_grants_reject_a_skipped_date_with_no_zone(self):
        apia = ZoneInfo("Pacific/Apia")

        class LocalApia(datetime.datetime):
            def timestamp(self):
                if self.tzinfo is None:
                    return self.replace(tzinfo=apia).timestamp()
                return super().timestamp()

            @classmethod
            def fromtimestamp(cls, ts, tz=None):
                return datetime.datetime.fromtimestamp(ts, apia if tz is None else tz)

        with mock.patch.dict(D["date_time"].__globals__, {"datetime": LocalApia}):
            with self.assertRaises(ValueError):
                D["date_time"]("Dec 30, 2011", None)
            self.assertEqual(
                D["date_time"]("Dec 31, 2011", None),
                int(datetime.datetime(2011, 12, 31, tzinfo=apia).timestamp()),
            )
