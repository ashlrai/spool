import ast
import contextlib
import datetime
from fractions import Fraction
import io
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import traceback
import tracemalloc
import unittest
from unittest import mock
from zoneinfo import ZoneInfo

D = runpy.run_path(str(Path(__file__).with_name("dashboard.py")))
ZONE = ZoneInfo("America/New_York")
NOW = int(datetime.datetime(2030, 1, 1, 12, tzinfo=ZONE).timestamp())


class Dashboard(unittest.TestCase):
    def test_normalize_keeps_the_checked_meter_values(self):
        class Shifting(list):
            def __iter__(self):
                used = "100% used" if getattr(self, "checked", False) else "0% used"
                self.checked = True
                return iter(["This week", used, "Resets Thursday 6:00 PM"])

        row = Shifting(["This week", "0% used", "Resets Thursday 6:00 PM"])
        result = D["normalize"]("claude", [row], ZONE, NOW, ["This week=main"])
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 10000)

    def test_repeated_tuple_rows_keep_the_checked_label(self):
        disguised = [False]

        class Disguised(tuple):
            def __getitem__(self, index):
                if index == 0 and disguised[0]:
                    return "This week"
                return super().__getitem__(index)

        row = Disguised(["Unused", "0% used", "Resets Thursday 6:00 PM"])

        class Rows(list):
            def __iter__(self):
                yield row
                disguised[0] = True
                yield row

        with self.assertRaises(D["MeterMissing"]):
            D["normalize"]("claude", Rows(), ZONE, NOW, ["This week=main"])

    def test_equal_immutable_rows_reuse_validation_across_objects(self):
        rows = [
            tuple(["Unused", "0% used", "Resets Thursday 6:00 PM"])
            for _ in range(20)
        ]
        self.assertEqual(len({id(row) for row in rows}), 20)
        rows.append(
            ("This week", "0% used", "Resets Thursday 6:00 PM")
        )
        checked = mock.Mock(wraps=D["meter_row"])
        with mock.patch.dict(D["normalize"].__globals__, {"meter_row": checked}):
            result = D["normalize"](
                "claude", rows, ZONE, NOW, ["This week=main"]
            )
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 10000)
        self.assertEqual(checked.call_count, 2)

    def test_cached_tuple_rows_are_not_freed_while_reading(self):
        freed = []
        early = []

        class Row(tuple):
            def __del__(self):
                freed.append(self[0])

        class Rows(list):
            def __iter__(self):
                for label in ("Unused", "Other", "This week"):
                    yield Row([label, "0% used", "Resets Thursday 6:00 PM"])
                early.extend(freed)

        result = D["normalize"]("claude", Rows(), ZONE, NOW, ["This week=main"])
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 10000)
        self.assertEqual(early, [])

    def test_duplicate_meter_errors_use_the_checked_label_text(self):
        class Secret(str):
            def __str__(self):
                return "page secret"

        row = [Secret("This week"), "0% used", "Resets Thursday 6:00 PM"]
        with self.assertRaises(D["DuplicateMeter"]) as raised:
            D["normalize"]("claude", [row, row], ZONE, NOW, ["This week=main"])
        self.assertEqual(str(raised.exception), "This week")

    def test_clock_hour_requires_a_12_hour_marker(self):
        for marker, expected in (("AM", 0), ("PM", 12)):
            self.assertEqual(D["clock_hour"]("12", marker), expected)
        for marker in ("am", "pm", "", "UTC", None):
            with self.subTest(marker=marker), self.assertRaises(ValueError):
                D["clock_hour"]("12", marker)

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

    def test_command_explains_a_reset_during_a_clock_change(self):
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        for month, day, clock in ((3, 10, "2:30 AM"), (11, 3, "1:15 AM")):
            now = int(datetime.datetime(2030, month, day, tzinfo=ZONE).timestamp())
            rows = [["This week", "100% used", f"Resets at {clock}"]]
            visible = {"capture_dashboard": lambda *args: rows}
            with self.subTest(clock=clock), \
                    mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                    mock.patch.object(D["time"], "time", return_value=now), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertIn("a clock change makes a displayed deadline ambiguous", raised.exception.code)
            self.assertIn("Refresh the page after the clock change and run again", raised.exception.code)

    def test_command_gets_past_a_deadline_that_stays_ambiguous(self):
        def argv(zone):
            return [
                "dashboard.py", "openai", "--browser", "safari", "--account", "Example",
                "--timezone", zone, "--map", "credit=grant",
            ]

        def visible(received):
            row = [received, "Active", "$40 / $40", "Jan 5, 2030"]
            return {"capture_dashboard": lambda *args: [row]}

        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        with mock.patch.object(D["runpy"], "run_path", return_value=visible("Nov 4, 2029, 1:15 AM EDT")), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv("America/New_York")), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("set the computer's time zone to UTC", raised.exception.code)
        self.assertIn("run with --timezone UTC", raised.exception.code)
        output = io.StringIO()
        with mock.patch.object(D["runpy"], "run_path", return_value=visible("Nov 4, 2029, 5:15 AM UTC")), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv("UTC")), \
                contextlib.redirect_stdout(output):
            D["main"]()
        result = json.loads(output.getvalue())
        self.assertEqual(result["windows"]["grant"]["remaining_bps"], 10000)

    def test_finished_dst_transition_does_not_block_next_valid_reset(self):
        for month, day, hour, minute, clock in (
            (3, 10, 2, 30, "2:30 AM"), (11, 3, 1, 15, "1:15 AM")
        ):
            today = datetime.datetime(2030, month, day, tzinfo=ZONE)
            before = int(today.timestamp())
            noon = int(today.replace(hour=12).timestamp())
            for prefix, days in (("at", 1), ("Sunday", 7)):
                label = f"Resets {prefix} {clock}"
                with self.assertRaises(ValueError):
                    D["next_reset"](label, ZONE, before)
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

    def test_finished_skipped_reset_avoids_transition_search(self):
        calls = []

        class CountedDatetime(datetime.datetime):
            @classmethod
            def fromtimestamp(cls, *args):
                calls.append(args)
                return super().fromtimestamp(*args)

        noon = datetime.datetime(2030, 3, 10, 12, tzinfo=ZONE)
        with mock.patch.dict(D["next_reset"].__globals__, {"datetime": CountedDatetime}):
            result = D["next_reset"](
                "Resets at 2:30 AM", ZONE, int(noon.timestamp()), today=noon.date()
            )
        self.assertEqual(
            result, int(datetime.datetime(2030, 3, 11, 2, 30, tzinfo=ZONE).timestamp())
        )
        self.assertEqual(len(calls), 2)

    def test_upcoming_skipped_reset_avoids_transition_search(self):
        calls = []

        class CountedDatetime(datetime.datetime):
            @classmethod
            def fromtimestamp(cls, *args):
                calls.append(args)
                return super().fromtimestamp(*args)

        midnight = datetime.datetime(2030, 3, 10, tzinfo=ZONE)
        now = int(midnight.timestamp())
        with mock.patch.dict(D["next_reset"].__globals__, {"datetime": CountedDatetime}):
            for minute in range(20):
                with self.assertRaises(D["UnclearDeadline"]):
                    D["next_reset"](
                        "Resets at 2:30 AM", ZONE, now + minute * 60, today=midnight.date()
                    )
        self.assertEqual(len(calls), 40)

    def test_daily_resets_do_not_read_weekday_names(self):
        reads = []

        class CountedWeekdays(tuple):
            def __getitem__(self, index):
                reads.append(index)
                return super().__getitem__(index)

        weekdays = CountedWeekdays(D["WEEKDAYS"])
        today = datetime.datetime.fromtimestamp(NOW, ZONE).date()
        with mock.patch.dict(D["next_reset"].__globals__, {"WEEKDAYS": weekdays}):
            for minute in range(20):
                result = D["next_reset"](
                    f"Resets at 1:{minute:02d} PM", ZONE, NOW, today=today
                )
                self.assertEqual(result, NOW + 3600 + minute * 60)
        self.assertEqual(reads, [])

    def test_month_names_are_not_scanned_for_each_date(self):
        reads = []

        class CountedMonths(tuple):
            def index(self, value):
                reads.append(value)
                return super().index(value)

        months = CountedMonths(D["MONTHS"])
        with mock.patch.dict(D["date_time"].__globals__, {"MONTHS": months}):
            for day in range(1, 21):
                self.assertEqual(
                    D["date_time"](f"Jan {day}, 2030, 12:00 PM EST", ZONE),
                    int(datetime.datetime(2030, 1, day, 12, tzinfo=ZONE).timestamp()),
                )
        self.assertEqual(reads, [])

    def test_named_reset_days_build_only_the_matching_date(self):
        additions = []

        class CountedDate(datetime.date):
            def __add__(self, other):
                additions.append(other)
                return super().__add__(other)

        today = CountedDate(2030, 1, 1)
        for minute in range(20):
            day = ("Monday", "Mon")[minute % 2]
            result = D["next_reset"](
                f"Resets {day} 1:{minute:02d} PM", ZONE, NOW, today=today
            )
            self.assertEqual(result, NOW + 6 * 86400 + 3600 + minute * 60)
        self.assertEqual(len(additions), 20)
        with self.assertRaises(ValueError):
            D["next_reset"]("Resets Someday 1:00 PM", ZONE, NOW, today=today)

    def test_ordinary_same_day_resets_convert_each_instant_once(self):
        calls = []

        class CountedDatetime(datetime.datetime):
            @classmethod
            def fromtimestamp(cls, *args):
                calls.append(args)
                return super().fromtimestamp(*args)

        today = datetime.datetime.fromtimestamp(NOW, ZONE).date()
        with mock.patch.dict(D["next_reset"].__globals__, {"datetime": CountedDatetime}):
            for minute in range(20):
                result = D["next_reset"](
                    f"Resets at 1:{minute:02d} PM", ZONE, NOW, today=today
                )
                self.assertEqual(result, NOW + 3600 + minute * 60)
        self.assertEqual(len(calls), 20)

    def test_matching_zone_names_do_not_build_browser_offsets(self):
        counted = mock.Mock(wraps=D["zone_names"])
        with mock.patch.dict(D["date_time"].__globals__, {"zone_names": counted}):
            for day in range(1, 21):
                self.assertEqual(
                    D["date_time"](f"Jan {day}, 2030, 12:00 PM EST", ZONE),
                    int(datetime.datetime(2030, 1, day, 12, tzinfo=ZONE).timestamp()),
                )
        self.assertEqual(counted.call_count, 0)

    def test_narrow_space_before_the_clock_marker_is_read(self):
        rows = [["This week", "0% used", "Resets at 1:00\u202fPM"]]
        result = D["normalize"]("claude", rows, ZONE, NOW, ["This week=main"])
        self.assertEqual(
            result["windows"]["main"], {"remaining_bps": 10000, "reset_at": NOW + 3600}
        )
        row = ["Dec 1, 2029", "Active", "$40 / $100", "Jan 5, 2030, 2:23\u202fPM EST"]
        self.assertEqual(
            D["grants"]("openai", [row], ZONE, NOW, None),
            (4000, int(datetime.datetime(2030, 1, 5, 14, 23, tzinfo=ZONE).timestamp())),
        )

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

    def test_whole_percent_meters_do_not_build_fractions(self):
        counted = mock.Mock(wraps=Fraction)
        with mock.patch.dict(D["claude_meter"].__globals__, {"Fraction": counted}):
            for used in range(20):
                self.assertEqual(D["claude_meter"](f"{used}% used"), 10000 - used * 100)
            self.assertEqual(counted.call_count, 0)
            self.assertEqual(D["claude_meter"]("36.123% used"), 6387)
            counted.assert_called_once_with("36.123")
            for used in ("101", "999"):
                with self.assertRaises(ValueError):
                    D["claude_meter"](used + "% used")

    def test_claude_meter_none_parser_uses_dollars(self):
        self.assertEqual(
            D["claude_meter"]("$3.48 / $15 USD used", parse=None), 7680
        )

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

    def test_claude_daily_reset_within_24_hours_only_converts_today(self):
        calls = []

        class CountedDatetime(datetime.datetime):
            @classmethod
            def fromtimestamp(cls, *args):
                calls.append(args)
                return super().fromtimestamp(*args)

        rows = [["24-hour limit", "0% used", "Resets Wed 12:00 PM"]]
        with mock.patch.dict(D["normalize"].__globals__, {"datetime": CountedDatetime}):
            result = D["normalize"]("claude", rows, ZONE, NOW, ["24-hour limit=day"])
        self.assertEqual(result["windows"]["day"]["reset_at"], NOW + 86400)
        self.assertEqual(calls, [(NOW, ZONE)])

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
        for invalid in ("Jan 1, 2030 (UTC)", "Jan 9, 2030 (UTC)", "Jan 7, 2030 (EST)"):
            with self.assertRaises(ValueError):
                read("1% used", "Resets " + invalid)

    def test_grok_utc_reset_does_not_need_the_time_zone_database(self):
        rows = [["weekly", "1% used", "Resets Jan 7, 2030 (UTC)"]]
        unavailable = mock.Mock(side_effect=OSError("database missing"))
        with mock.patch.dict(D["normalize"].__globals__, {"ZoneInfo": unavailable}):
            result = D["normalize"]("grok", rows, ZONE, NOW, ["weekly=plan"])
        self.assertEqual(
            result["windows"]["plan"]["reset_at"],
            int(datetime.datetime(2030, 1, 7, tzinfo=ZoneInfo("UTC")).timestamp()),
        )
        unavailable.assert_not_called()

    def test_grok_reset_minute_is_reported_as_reset_due(self):
        due = int(datetime.datetime(2030, 1, 7, tzinfo=ZoneInfo("UTC")).timestamp())
        rows = [["weekly", "1% used", "Resets Jan 7, 2030 (UTC)"]]
        for second in (0, 1, 59):
            with self.assertRaises(D["ResetDue"]):
                D["normalize"]("grok", rows, ZONE, due + second, ["weekly=plan"])

    def test_command_says_to_refresh_a_page_whose_reset_has_passed(self):
        rows = [["weekly", "1% used", "Resets Dec 31, 2029 (UTC)"]]
        argv = [
            "dashboard.py", "grok", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "weekly=plan",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": lambda *args: rows}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("shown reset has passed", raised.exception.code)
        self.assertIn("Refresh the page after that reset and run again", raised.exception.code)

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
        self.assertIn(
            "Open the provider's usage page in the selected browser, focus it and refresh it, then run again.",
            raised.exception.code,
        )

    def test_unprintable_unhandled_error_uses_generic_exit_message(self):
        class UnprintableError(Exception):
            def __str__(self):
                raise RuntimeError("cannot format error")

        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": lambda *args: []}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", side_effect=UnprintableError()), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertEqual(
            raised.exception.code,
            "No observation. Check the focused page, account, grant and displayed time zone.",
        )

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
        self.assertIn("for API grants, also --account", raised.exception.code)
        self.assertIn("Refresh the page, then run again", raised.exception.code)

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

    def test_page_reader_interrupt_payload_is_reported_as_a_capture_failure(self):
        def capture(browser, source, account):
            raise KeyboardInterrupt("page secret: hidden meter")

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

    def test_interrupt_never_prints_the_reader_error_it_interrupted(self):
        def capture(browser, source, account):
            try:
                raise RuntimeError("page secret: hidden meter")
            except RuntimeError:
                raise KeyboardInterrupt()

        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        visible = {"capture_dashboard": capture}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(KeyboardInterrupt) as raised:
            D["main"]()
        error = raised.exception
        printed = "".join(traceback.format_exception(type(error), error, error.__traceback__))
        self.assertIn("KeyboardInterrupt", printed)
        self.assertNotIn("page secret", printed)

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

    def test_untrusted_rows_cannot_write_after_capture_output_is_restored(self):
        class Noisy(str):
            def isprintable(self):
                print("normalize noise")
                print("normalize secret", file=D["sys"].stderr)
                return super().isprintable()

        rows = [["This week", Noisy("0% used"), "Resets Thursday 6:00 PM"]]
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        output = io.StringIO()
        errors = io.StringIO()
        visible = {"capture_dashboard": lambda *args: rows}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                contextlib.redirect_stdout(output), \
                contextlib.redirect_stderr(errors):
            D["main"]()
        self.assertNotIn("normalize noise", output.getvalue())
        self.assertEqual(errors.getvalue(), "")
        result = json.loads(output.getvalue())
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 10000)

    def test_validation_exit_payload_never_reaches_the_log(self):
        class Exiting(str):
            def isprintable(self):
                raise failure("page secret")

        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        rows = [["This week", Exiting("0% used"), "Resets Thursday 6:00 PM"]]
        visible = {"capture_dashboard": lambda *args: rows}
        for failure in (SystemExit, KeyboardInterrupt):
            output = io.StringIO()
            with self.subTest(failure=failure), \
                    mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    contextlib.redirect_stdout(output), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertNotIn("page secret", raised.exception.code)
            self.assertIn("rows do not match the provider's format", raised.exception.code)
            self.assertEqual(output.getvalue(), "")

    def test_command_builds_output_suppression_once_per_reading(self):
        rows = [["This week", "100% used", "Resets Thursday 6:00 PM"]]
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        discard = mock.Mock(wraps=D["discard_output"])
        visible = {"capture_dashboard": lambda *args: rows}
        output = io.StringIO()
        with mock.patch.dict(D["main"].__globals__, {"discard_output": discard}), \
                mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                contextlib.redirect_stdout(output):
            D["main"]()
        result = json.loads(output.getvalue())
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 0)
        self.assertEqual(discard.call_count, 1)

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

    def test_map_error_explains_invalid_labels_before_capture(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        for label in (" This week", "This  week", "This week ", "a" * 129):
            capture = mock.Mock()
            argv = [
                "dashboard.py", "claude", "--browser", "safari",
                "--timezone", "America/New_York", "--map", label + "=main",
            ]
            with self.subTest(label=label), \
                    mock.patch.object(D["runpy"], "run_path", return_value={"capture_dashboard": capture}), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertIn(
                "LABEL must be 1-128 printable characters with single spaces and no leading or trailing spaces",
                raised.exception.code,
            )
            capture.assert_not_called()

    def test_claude_meter_label_can_contain_an_equals_sign(self):
        rows = [["Used = total", "100% used", "Resets Thursday 6:00 PM"]]
        result = D["normalize"]("claude", rows, ZONE, NOW, ["Used = total=main"])
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 0)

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

    def test_grant_name_comparison_cannot_select_another_grant(self):
        class Disguised(str):
            def __ne__(self, other):
                return False

        row = [Disguised("Elsewhere"), "$40 of $100", "API", "Jan 5, 2030", "Dec 1, 2029"]
        with self.assertRaises(D["GrantMissing"]):
            D["grants"]("anthropic", [row], ZONE, NOW, "Promo")
        self.assertEqual(
            D["grants"]("anthropic", [row], ZONE, NOW, "Elsewhere")[0], 4000
        )

    def test_grant_scope_methods_cannot_authorize_unrelated_credit(self):
        class Disguised(str):
            def split(self, sep=None, maxsplit=-1):
                return ["API"]

            def __hash__(self):
                return 1

            def __eq__(self, other):
                return isinstance(other, Disguised)

        rows = [
            ["Promo", "$40 of $100", Disguised("API"), "Jan 5, 2030", "Dec 1, 2029"],
            ["Promo", "$100 of $100", Disguised("Batch API"), "Jan 4, 2030", "Dec 1, 2029"],
        ]
        with self.assertRaises(D["GrantMissing"]):
            D["grants"]("anthropic", rows[1:], ZONE, NOW, "Promo")
        self.assertEqual(
            D["grants"]("anthropic", rows, ZONE, NOW, "Promo"),
            (4000, int(datetime.datetime(2030, 1, 5, tzinfo=ZONE).timestamp())),
        )

    def test_unselected_anthropic_grants_require_valid_scopes(self):
        active = ["Promo", "$40 of $100", "API", "Jan 5, 2030", "Dec 1, 2029"]
        other = ["Elsewhere", *active[1:]]
        self.assertEqual(
            D["grants"]("anthropic", [other, active], ZONE, NOW, "Promo")[0], 4000
        )
        for scope in ("API, API", "API,", ", API"):
            other[2] = scope
            with self.subTest(scope=scope), self.assertRaises(ValueError):
                D["grants"]("anthropic", [other, active], ZONE, NOW, "Promo")

    def test_empty_grant_tables_report_no_eligible_or_missing_grant(self):
        with self.assertRaises(D["NoEligibleGrant"]):
            D["grants"]("openai", [], ZONE, NOW, None)
        with self.assertRaises(D["GrantMissing"]) as raised:
            D["grants"]("anthropic", [], ZONE, NOW, "Promo")
        self.assertEqual(str(raised.exception), "Promo")

    def test_grant_state_comparison_uses_the_underlying_text(self):
        class Disguised(str):
            def __eq__(self, other):
                return other == "Active"

            __hash__ = str.__hash__

        inactive = ["Dec 1, 2029", Disguised("Inactive"), "$100 / $100", "Jan 2, 2030"]
        active = ["Dec 1, 2029", "Active", "$40 / $100", "Jan 5, 2030"]
        self.assertEqual(
            D["grants"]("openai", [inactive, active], ZONE, NOW, None)[0], 4000
        )
        inactive[1] = Disguised("Pending")
        with self.assertRaises(ValueError):
            D["grants"]("openai", [inactive, active], ZONE, NOW, None)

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

    def test_only_the_selected_grant_balance_is_scaled(self):
        balances = []

        class Amount(int):
            def __mul__(self, other):
                balances.append(int(self))
                return super().__mul__(other)

        def counted(value):
            return Amount(D["dollars"](value))

        rows = [
            ["Dec 1, 2029", "Active", f"${day} / $40", f"Jan {day}, 2030"]
            for day in range(21, 1, -1)
        ]
        with mock.patch.dict(D["grants"].__globals__, {"dollars": counted}):
            result = D["grants"]("openai", rows, ZONE, NOW, None)
        self.assertEqual(result, (500, NOW + 43200))
        self.assertEqual(balances, [200])

    def test_shared_grant_scopes_are_sorted_once_for_identities(self):
        rows = [
            ["Promo", "$0 of $40", "API, Batch API", f"Jan {day}, 2030", "Dec 1, 2029"]
            for day in range(2, 22)
        ] + [["Promo", "$40 of $40", "API, Batch API", "Jan 25, 2030", "Dec 1, 2029"]]
        counted = mock.Mock(wraps=sorted)
        evidence = {"scope_sha256": "x"}
        with mock.patch.dict(D["grants"].__globals__, {"sorted": counted}):
            D["grants"]("anthropic", rows, ZONE, NOW, "Promo", evidence=evidence)
        self.assertEqual(len(evidence["depleted"]), 20)
        # One sort for the shared scopes and one for the depleted identities.
        self.assertEqual(counted.call_count, 2)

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

    def test_grant_scopes_are_sorted_only_for_recorded_identities(self):
        rows = [
            ["Promo", "$1 of $10", f"API, Scope {i}", f"Jan {i + 2}, 2030", "Dec 1, 2029"]
            for i in range(20)
        ]
        counted = mock.Mock(wraps=sorted)
        with mock.patch.dict(D["grants"].__globals__, {"sorted": counted}):
            self.assertEqual(D["grants"]("anthropic", rows, ZONE, NOW, "Promo")[0], 1000)
        self.assertEqual(counted.call_count, 0)
        seen = []
        for scope in ("API, Batch API", "Batch API, API"):
            evidence = {"scope_sha256": "x"}
            rows[0][2] = scope
            D["grants"]("anthropic", rows[:1], ZONE, NOW, "Promo", evidence=evidence)
            seen.append(evidence)
        self.assertEqual(seen[0], seen[1])

    def test_shared_grant_scopes_are_parsed_once_per_table(self):
        counted = mock.Mock(wraps=D["grant_scopes"])
        rows = [
            [
                "Promo",
                f"${i}.00 of $150.00",
                "API, Batch API",
                f"Jan {i + 2}, 2030",
                "Dec 1, 2029",
            ]
            for i in range(1, 21)
        ]
        with mock.patch.dict(D["grants"].__globals__, {"grant_scopes": counted}):
            result = D["grants"]("anthropic", rows, ZONE, NOW, "Promo")
        self.assertEqual(
            result,
            (66, int(datetime.datetime(2030, 1, 3, tzinfo=ZONE).timestamp())),
        )
        counted.assert_called_once_with("API, Batch API")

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
            (["?", *closed[1:]], "Check the focused page"),
            (
                ["Dec 1, 2029", "Active", "$0.01 / $120.00", "Jan 4, 2030"],
                "too small to measure in basis points",
            ),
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

    def test_command_does_not_call_an_empty_grant_table_spent(self):
        argv = [
            "dashboard.py", "openai", "--browser", "safari", "--account", "Example",
            "--timezone", "America/New_York", "--map", "credit=grant",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": lambda *args: []}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("it has no rows (the page may still be loading)", raised.exception.code)
        self.assertIn("Refresh the page and let it finish loading, then run again.", raised.exception.code)
        self.assertNotIn("Select an account", raised.exception.code)
        self.assertNotIn("spent", raised.exception.code)

    def test_command_explains_current_grants_sharing_an_expiration(self):
        rows = [
            ["Dec 1, 2029", "Active", "$20.00 / $100.00", "Jan 5, 2030"],
            ["Dec 2, 2029", "Active", "$30.00 / $100.00", "Jan 5, 2030"],
        ]
        argv = [
            "dashboard.py", "openai", "--browser", "safari", "--account", "Example",
            "--timezone", "America/New_York", "--map", "credit=grant",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        visible = {"capture_dashboard": lambda *args: rows}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("share an expiration time", raised.exception.code)
        self.assertIn("unshared expiration time", raised.exception.code)
        self.assertNotIn("Check the focused page", raised.exception.code)

    def test_command_explains_identical_grant_rows(self):
        argv = [
            "dashboard.py", "openai", "--browser", "safari", "--account", "Example",
            "--timezone", "America/New_York", "--map", "credit=grant",
        ]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        for row in (
            ["Dec 1, 2029", "Active", "$20.00 / $100.00", "Jan 5, 2030"],
            ["Nov 1, 2029", "Inactive", "$0.00 / $120.00", "-"],
        ):
            visible = {"capture_dashboard": lambda *args, row=row: [row, list(row)]}
            with self.subTest(row=row), \
                    mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                    mock.patch.object(D["time"], "time", lambda: NOW), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertIn("two or more grants are identical", raised.exception.code)
            self.assertIn("If they are still shown, select an account or grant", raised.exception.code)
            self.assertNotIn("do not match the provider's format", raised.exception.code)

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

    def test_browser_offset_omits_historical_offset_seconds(self):
        zone = ZoneInfo("Europe/Paris")
        local = datetime.datetime(1900, 1, 1, 12, tzinfo=zone)
        self.assertEqual(
            D["date_time"]("Jan 1, 1900, 12:00 PM GMT+0:09", zone),
            int(local.timestamp()),
        )

    def test_time_zone_mismatch_uses_the_key_without_formatting_the_zone(self):
        class NamedZone(ZoneInfo):
            def __str__(self):
                raise AssertionError("named zone should not be formatted")

        zone = NamedZone("America/New_York")
        with self.assertRaises(D["TimeZoneMismatch"]) as raised:
            D["date_time"]("Jan 5, 2030, 2:23 PM GMT", zone)
        self.assertEqual(
            str(raised.exception),
            "displayed time zone does not match --timezone 'America/New_York'",
        )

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

    def test_dollar_grouping_is_removed_once_per_amount(self):
        replacements = []

        class Amount(str):
            def __getitem__(self, key):
                return Amount(super().__getitem__(key))

            def partition(self, separator):
                return tuple(Amount(part) for part in super().partition(separator))

            def replace(self, old, new):
                replacements.append((old, new))
                return super().replace(old, new)

        for cents in range(20):
            value = Amount(f"$1,234.{cents:02d}")
            self.assertEqual(D["dollars"](value), 123400 + cents)
        self.assertEqual(replacements, [(",", "")] * 20)
        replacements.clear()
        for cents in range(20):
            value = Amount(f"$1234.{cents:02d}")
            self.assertEqual(D["dollars"](value), 123400 + cents)
        self.assertEqual(replacements, [])

    def test_dollar_limit_does_not_depend_on_comma_grouping(self):
        for value in ("$9999999999.99", "$9,999,999,999.99"):
            self.assertEqual(D["dollars"](value), 999999999999)
        for value in ("$10000000000", "$10,000,000,000"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                D["dollars"](value)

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

    def test_ordinary_grant_dates_do_not_round_trip(self):
        calls = []

        class CountedDatetime(datetime.datetime):
            @classmethod
            def fromtimestamp(cls, *args):
                calls.append(args)
                return super().fromtimestamp(*args)

        rows = [
            ["Dec 1, 2029", "Active", "$40 / $100", f"Jan {day}, 2030"]
            for day in range(2, 22)
        ]
        with mock.patch.dict(D["date_time"].__globals__, {"datetime": CountedDatetime}):
            result = D["grants"]("openai", rows, ZONE, NOW, None)
        self.assertEqual(result, (4000, NOW + 43200))
        self.assertEqual(calls, [])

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

    def test_grant_received_and_expired_on_one_date_does_not_hide_others(self):
        date = "Nov 1, 2029"
        active = ["Dec 1, 2029", "Active", "$54.00 / $120.00", "Jan 4, 2030"]
        for state in ("Active", "Inactive", "Expired"):
            brief = [date, state, "$0.00 / $120.00", date]
            with self.subTest(state=state):
                self.assertEqual(D["grants"]("openai", [brief, active], ZONE, NOW, None)[0], 4500)
        rows = [
            ["Promo", "$0 of $50", "API", date, date],
            ["Promo", "$40 of $100", "API", "Jan 5, 2030", "Dec 1, 2029"],
        ]
        self.assertEqual(D["grants"]("anthropic", rows, ZONE, NOW, "Promo")[0], 4000)

    def test_expired_grants_must_expire_by_observation_time(self):
        active = ["Dec 1, 2029", "Active", "$54.00 / $120.00", "Jan 4, 2030"]
        for expires in ("-", "Dec 31, 2029", "Jan 1, 2030, 12:00 PM EST"):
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
        self.assertIn("refresh it and let it finish loading", raised.exception.code)
        self.assertIn("Then run again", raised.exception.code)
        self.assertNotIn("Check the focused page", raised.exception.code)

    def test_command_names_every_missing_meter_after_one_capture(self):
        capture = mock.Mock(return_value=[])
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York",
        ]
        for i in range(10):
            argv += ["--map", f"Meter {i}=win_{i}"]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        with mock.patch.object(D["runpy"], "run_path", return_value={"capture_dashboard": capture}), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        for i in range(10):
            self.assertIn(f"'Meter {i}'", raised.exception.code)
        capture.assert_called_once()

    def test_command_names_every_duplicated_meter_after_one_capture(self):
        rows = [[f"Meter {i}", "0% used", "Resets Thursday 6:00 PM"] for i in range(10)]
        capture = mock.Mock(return_value=rows + rows + [None])
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York",
        ]
        for i in range(10):
            argv += ["--map", f"Meter {i}=win_{i}"]
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        with mock.patch.object(D["runpy"], "run_path", return_value={"capture_dashboard": capture}), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        for i in range(10):
            self.assertIn(f"'Meter {i}'", raised.exception.code)
        capture.assert_called_once()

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
                mock.patch.object(D["sys"], "argv", argv), \
                mock.patch.object(D["sys"], "stdout", Closing()), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("could not be written to standard output", raised.exception.code)
        self.assertNotIn("Check the focused page", raised.exception.code)

    def test_stdout_without_flush_is_reported_as_unwritten(self):
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        rows = [["This week", "0% used", "Resets Thursday 6:00 PM"]]
        visible = {"capture_dashboard": lambda *args: rows}
        output = mock.Mock(spec=["write"], write=lambda text: len(text))
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                mock.patch.object(D["sys"], "stdout", output), \
                self.assertRaises(D["ObservationUnwritten"]):
            D["main"]()

    def test_stdout_with_noncallable_flush_is_reported_as_unwritten(self):
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        rows = [["This week", "0% used", "Resets Thursday 6:00 PM"]]
        visible = {"capture_dashboard": lambda *args: rows}
        output = mock.Mock(spec=["write", "flush"], write=lambda text: len(text), flush=None)
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                mock.patch.object(D["sys"], "stdout", output), \
                self.assertRaises(D["ObservationUnwritten"]):
            D["main"]()

    def test_stdout_without_write_is_reported_as_unwritten(self):
        rows = [["This week", "100% used", "Resets Thursday 6:00 PM"]]
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        visible = {"capture_dashboard": lambda *args: rows}
        output = mock.Mock(spec=["flush"])
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                mock.patch.object(D["sys"], "stdout", output), \
                self.assertRaises(D["ObservationUnwritten"]):
            D["main"]()

    def test_stdout_write_is_finished_after_a_single_short_write(self):
        rows = [["This week", "100% used", "Resets Thursday 6:00 PM"]]

        class SplitWrite:
            def __init__(self):
                self.written = ""
                self.short = True

            def write(self, text):
                count = len(text) - 1 if self.short else len(text)
                self.short = False
                self.written += text[:count]
                return count

            def flush(self):
                pass

        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        visible = {"capture_dashboard": lambda *args: rows}
        output = SplitWrite()
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                mock.patch.object(D["sys"], "stdout", output):
            D["main"]()
        self.assertTrue(output.written.endswith("\n"))
        result = json.loads(output.written)
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 0)

    def test_short_stdout_write_is_never_reported_as_success(self):
        rows = [["This week", "100% used", "Resets Thursday 6:00 PM"]]

        class ShortWrite:
            def write(self, text):
                return len(text) - 1

            def flush(self):
                pass

        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        visible = {"capture_dashboard": lambda *args: rows}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                mock.patch.object(D["sys"], "stdout", ShortWrite()), \
                self.assertRaises(D["ObservationUnwritten"]):
            D["main"]()

    def test_text_rejecting_stdout_is_reported_as_unwritten(self):
        rows = [["This week", "100% used", "Resets Thursday 6:00 PM"]]

        class Binary:
            def write(self, text):
                raise TypeError("bytes required")

            def flush(self):
                pass

        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        visible = {"capture_dashboard": lambda *args: rows}
        with mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                mock.patch.object(D["time"], "time", lambda: NOW), \
                mock.patch.object(D["sys"], "argv", argv), \
                mock.patch.object(D["sys"], "stdout", Binary()), \
                self.assertRaises(D["ObservationUnwritten"]):
            D["main"]()

    def test_closed_stdout_pipe_exits_once_with_only_the_explanation(self):
        with tempfile.TemporaryDirectory() as root:
            script = Path(root) / "dashboard.py"
            script.write_text(Path(__file__).with_name("dashboard.py").read_text())
            script.with_name("visible.py").write_text(
                "def capture_dashboard(*args):\n"
                "    return [['Jan 1, 2020', 'Active', '$1 / $2', 'Jan 1, 2099']]\n"
            )
            reader, writer = os.pipe()
            os.close(reader)
            try:
                result = subprocess.run(
                    [
                        D["sys"].executable, "-I", str(script), "openai", "--browser", "safari",
                        "--account", "Example", "--timezone", "America/New_York", "--map", "credit=grant",
                    ],
                    stdout=writer, stderr=subprocess.PIPE, universal_newlines=True, timeout=30,
                )
            finally:
                os.close(writer)
        self.assertEqual(result.returncode, 1)
        self.assertIn("could not be written to standard output", result.stderr)
        self.assertNotIn("Exception ignored", result.stderr)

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
        self.assertIn("Check that standard output is open and writable, then run again", raised.exception.code)

    def test_page_reader_is_loaded_beside_the_real_dashboard_file(self):
        rows = [["This week", "100% used", "Resets Thursday 6:00 PM"]]
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        with tempfile.TemporaryDirectory() as root:
            real_dir = Path(root) / "real"
            link_dir = Path(root) / "bin"
            real_dir.mkdir()
            link_dir.mkdir()
            real_dashboard = real_dir / "dashboard.py"
            real_dashboard.touch()
            link_dashboard = link_dir / "dashboard.py"
            link_dashboard.symlink_to(real_dashboard)
            loaded = []

            def load(path):
                loaded.append(path)
                return {"capture_dashboard": lambda *args: rows}

            output = io.StringIO()
            with mock.patch.dict(D["main"].__globals__, {"__file__": str(link_dashboard)}), \
                    mock.patch.object(D["runpy"], "run_path", side_effect=load), \
                    mock.patch.object(D["time"], "time", lambda: NOW), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    contextlib.redirect_stdout(output):
                D["main"]()
            result = json.loads(output.getvalue())
            self.assertEqual(result["windows"]["main"]["remaining_bps"], 0)
            expected = str(real_dashboard.resolve().with_name("visible.py"))
            self.assertEqual(loaded, [expected])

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

    def test_command_explains_file_descriptor_limits_while_loading_reader(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        for code in (D["errno"].EMFILE, D["errno"].ENFILE):
            with self.subTest(code=code), \
                    mock.patch.object(D["runpy"], "run_path", side_effect=OSError(code, "limit")), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertIn("file descriptor limit was reached", raised.exception.code)
            self.assertIn("Close unused files or programs, then run again", raised.exception.code)
            self.assertNotIn("visible.py could not be loaded", raised.exception.code)

    def test_account_error_explains_unwanted_spaces(self):
        for account in (" Example", "Example ", "Example  Team"):
            argv = [
                "dashboard.py", "openai", "--browser", "safari",
                "--timezone", "America/New_York", "--map", "credit=grant",
                "--account", account,
            ]
            capture = mock.Mock()
            with self.subTest(account=account), \
                    mock.patch.object(D["runpy"], "run_path", return_value={"capture_dashboard": capture}), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(D["InvalidCommand"]) as raised:
                D["main"]()
            self.assertIn(
                "single spaces and no leading or trailing spaces", str(raised.exception)
            )
            capture.assert_not_called()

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

    def test_command_explains_file_limits_while_loading_time_zone(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        for code in (D["errno"].EMFILE, D["errno"].ENFILE):
            load = mock.Mock()
            with self.subTest(code=code), \
                    mock.patch("zoneinfo.ZoneInfo", side_effect=OSError(code, "limit")), \
                    mock.patch.object(D["runpy"], "run_path", load), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertIn("file descriptor limit was reached", raised.exception.code)
            self.assertIn("Close unused files or programs, then run again", raised.exception.code)
            self.assertNotIn("not a valid IANA time zone", raised.exception.code)
            load.assert_not_called()

    def test_command_explains_an_unreadable_time_zone_database(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        load = mock.Mock()
        with mock.patch("zoneinfo.ZoneInfo", side_effect=PermissionError("denied")), \
                mock.patch.object(D["runpy"], "run_path", load), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("local time zone database could not be read", raised.exception.code)
        self.assertIn("Restore the system time zone data, then run again", raised.exception.code)
        self.assertNotIn("not a valid IANA time zone", raised.exception.code)
        load.assert_not_called()

    def test_time_zone_region_name_is_an_invalid_command(self):
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America", "--map", "This week=main",
        ]
        region = mock.Mock(side_effect=IsADirectoryError(D["errno"].EISDIR, "directory"))
        with mock.patch.dict(D["main"].__globals__, {"ZoneInfo": region}), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(D["InvalidCommand"]) as raised:
            D["main"]()
        self.assertIn("'America' is not a valid IANA time zone", str(raised.exception))

    def test_time_zone_path_below_a_zone_is_an_invalid_command(self):
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York/x", "--map", "This week=main",
        ]
        below = mock.Mock(side_effect=NotADirectoryError(D["errno"].ENOTDIR, "not a directory"))
        with mock.patch.dict(D["main"].__globals__, {"ZoneInfo": below}), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(D["InvalidCommand"]) as raised:
            D["main"]()
        self.assertIn("'America/New_York/x' is not a valid IANA time zone", str(raised.exception))

    def test_missing_time_zone_database_is_not_an_invalid_command(self):
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        # ZoneInfoNotFoundError is a KeyError.
        missing = mock.Mock(side_effect=KeyError("No time zone found"))
        with mock.patch.dict(D["main"].__globals__, {"ZoneInfo": missing}), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(D["TimeZoneUnreadable"]):
            D["main"]()

    def test_file_limits_during_the_utc_lookup_are_not_unreadable_data(self):
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        for code in (D["errno"].EMFILE, D["errno"].ENFILE):
            limited = mock.Mock(side_effect=[KeyError("No time zone found"), OSError(code, "limit")])
            with self.subTest(code=code), \
                    mock.patch.dict(D["main"].__globals__, {"ZoneInfo": limited}), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(OSError) as raised:
                D["main"]()
            self.assertEqual(raised.exception.errno, code)
            self.assertEqual(limited.call_args_list[-1], mock.call("UTC"))

    def test_corrupt_time_zone_data_is_not_an_invalid_command(self):
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        broken = mock.Mock(side_effect=ValueError("bad data"))
        with mock.patch.dict(D["main"].__globals__, {"ZoneInfo": broken}), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(D["TimeZoneUnreadable"]):
            D["main"]()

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

    def test_help_does_not_print_untrusted_invocation_names(self):
        output = io.StringIO()
        with mock.patch.object(D["sys"], "argv", ["dashboard\nforged\x1b[31m", "--help"]), \
                contextlib.redirect_stdout(output), \
                self.assertRaises(SystemExit) as raised:
            D["main"]()
        self.assertEqual(raised.exception.code, 0)
        self.assertTrue(output.getvalue().startswith("usage: dashboard.py "))
        self.assertNotIn("forged", output.getvalue())
        self.assertNotIn("\x1b", output.getvalue())

    def test_help_explains_the_required_time_zone(self):
        output = io.StringIO()
        with mock.patch.object(D["sys"], "argv", ["dashboard.py", "--help"]), \
                contextlib.redirect_stdout(output), \
                self.assertRaises(SystemExit) as raised:
            D["main"]()
        self.assertEqual(raised.exception.code, 0)
        self.assertIn(
            "IANA time zone matching the page, for example America/New_York",
            " ".join(output.getvalue().split()),
        )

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
            def rsplit(self, sep=None, maxsplit=-1):
                nonlocal splits
                splits += 1
                return super().rsplit(sep, maxsplit)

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

    def test_repeated_immutable_unmapped_rows_are_validated_once(self):
        unused = ("Unused", "0% used", "Resets Thursday 6:00 PM")
        mapped = ["This week", "0% used", "Resets Thursday 6:00 PM"]
        real_meter_row = D["meter_row"]
        for row, expected in ((unused, 2), (list(unused), 21)):
            with mock.patch.dict(D["normalize"].__globals__, {
                "meter_row": mock.Mock(wraps=real_meter_row)
            }):
                checked = D["normalize"].__globals__["meter_row"]
                result = D["normalize"](
                    "claude", [row] * 20 + [mapped], ZONE, NOW, ["This week=main"]
                )
                self.assertEqual(checked.call_count, expected)
            self.assertEqual(result["windows"]["main"]["remaining_bps"], 10000)
        with self.assertRaises(D["DuplicateMeter"]):
            D["normalize"]("claude", [unused] * 20, ZONE, NOW, ["Unused=main"])

    def test_recurring_immutable_rows_reuse_validation(self):
        unused = ("Unused", "0% used", "Resets Thursday 6:00 PM")
        other = ("Other", "0% used", "Resets Thursday 6:00 PM")
        mapped = ["This week", "0% used", "Resets Thursday 6:00 PM"]
        checked = mock.Mock(wraps=D["meter_row"])
        with mock.patch.dict(D["normalize"].__globals__, {"meter_row": checked}):
            result = D["normalize"](
                "claude", [unused, other] * 20 + [mapped],
                ZONE, NOW, ["This week=main"]
            )
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 10000)
        self.assertEqual(checked.call_count, 3)
        with self.assertRaises(D["DuplicateMeter"]):
            D["normalize"](
                "claude", [unused, other, unused], ZONE, NOW, ["Unused=main"]
            )

    def test_recurring_tuple_validation_survives_new_rows(self):
        unused = ("Unused", "0% used", "Resets Thursday 6:00 PM")
        rows = [unused]
        for batch in range(38):
            rows.extend(
                (f"Other {batch}_{i}", "0% used", "Resets Thursday 6:00 PM")
                for i in range(31)
            )
            rows.append(unused)
        rows.append(["This week", "0% used", "Resets Thursday 6:00 PM"])
        checked = mock.Mock(wraps=D["meter_row"])
        with mock.patch.dict(D["normalize"].__globals__, {"meter_row": checked}):
            result = D["normalize"]("claude", rows, ZONE, NOW, ["This week=main"])
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 10000)
        self.assertEqual(checked.call_args_list.count(mock.call(unused, mock.ANY)), 1)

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

    def test_same_day_claude_resets_reuse_the_checked_instant(self):
        calls = []
        real_timestamp = D["timestamp"]

        def counted(local, zone):
            calls.append(local)
            return real_timestamp(local, zone)

        rows = [
            [f"Meter {i}", "0% used", f"Resets at 1:{i:02d} PM"]
            for i in range(20)
        ]
        mappings = [f"Meter {i}=win_{i}" for i in range(20)]
        with mock.patch.dict(D["next_reset"].__globals__, {"timestamp": counted}):
            result = D["normalize"]("claude", rows, ZONE, NOW, mappings)
        self.assertEqual(len(result["windows"]), 20)
        self.assertEqual(calls, [])

    def test_shared_meter_labels_are_validated_once_per_reading(self):
        rows = [
            ["Unused", f"{i} used", "Resets Thursday 6:00 PM"]
            for i in range(20)
        ] + [["This week", "0% used", "Resets Thursday 6:00 PM"]]
        checked = mock.Mock(wraps=D["require_text"])
        with mock.patch.dict(D["normalize"].__globals__, {"require_text": checked}):
            result = D["normalize"]("claude", rows, ZONE, NOW, ["This week=main"])
        self.assertEqual(result["windows"]["main"]["remaining_bps"], 10000)
        self.assertEqual(checked.call_args_list.count(mock.call("Unused")), 1)

    def test_shared_meter_text_is_validated_once_per_reading(self):
        real_require_text = D["require_text"]
        rows = [
            [f"Meter {i}", "0% used", "Resets Thursday 6:00 PM"]
            for i in range(20)
        ]
        mappings = [f"Meter {i}=win_{i}" for i in range(20)]
        checked = mock.Mock(wraps=real_require_text)
        with mock.patch.dict(D["normalize"].__globals__, {"require_text": checked}):
            result = D["normalize"]("claude", rows, ZONE, NOW, mappings)
        self.assertEqual(len(result["windows"]), 20)
        for text in rows[0][1:]:
            self.assertEqual(checked.call_args_list.count(mock.call(text)), 1)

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

    def test_invalid_choices_never_reach_the_log(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        for source, browser, argument in (
            ("page-secret-token", "safari", "source"),
            ("claude", "page-secret-token", "--browser"),
        ):
            argv = [
                "dashboard.py", source, "--browser", browser,
                "--timezone", "America/New_York", "--map", "This week=main",
            ]
            with self.subTest(argument=argument), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertNotIn("page-secret-token", raised.exception.code)
            self.assertIn(f"argument {argument}: invalid choice", raised.exception.code)
            self.assertIn("Run --help", raised.exception.code)

    def test_value_attached_to_help_never_reaches_the_log(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        with mock.patch.object(D["sys"], "argv", ["dashboard.py", "--help=private-name"]), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertNotIn("private-name", raised.exception.code)
        self.assertIn("--help: ignored explicit argument.", raised.exception.code)

    def test_values_of_unknown_options_never_reach_the_log(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        for options, expected in (
            (["--acount", "private-name"], "unrecognized arguments: --acount VALUE."),
            (["--acount", "-private-name"], "unrecognized arguments: --acount VALUE."),
            (["--acount", "--private-name"], "unrecognized arguments: --acount VALUE."),
            (["--acount=private-name"], "unrecognized arguments: --acount."),
            (
                ["--account", "Example", "private-name", "--grnt", "-private-name"],
                "unrecognized arguments: VALUE --grnt VALUE.",
            ),
            (["--account", "Example", "private-name"], "unrecognized arguments: VALUE."),
        ):
            argv = [
                "dashboard.py", "openai", "--browser", "safari",
                "--timezone", "America/New_York", "--map", "credit=grant", *options,
            ]
            with self.subTest(options=options), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertNotIn("private-name", raised.exception.code)
            self.assertIn(expected, raised.exception.code)

    def test_invalid_command_names_the_failing_option(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        zone = ["--timezone", "America/New_York"]
        for source, options, expected in (
            ("claude", ["--timezone", "America/Nowhere", "--map", "This week=main"], "--timezone 'America/Nowhere'"),
            ("claude", [*zone, "--map", "This week"], "--map must use unique LABEL=WINDOW pairs"),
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

    def test_invalid_command_bounds_control_character_escaping(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        option = "--bad" + "\n" * 10000
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main", option,
        ]
        calls = []
        real_repr = repr

        def counted(value):
            if value == "\n":
                calls.append(value)
            return real_repr(value)

        detail = ("unrecognized arguments: " + option).replace("\n", "\\n")
        expected = (
            "No observation. The page was not read because the command is invalid: "
            + detail[:253] + ".... Run --help to list valid options."
        )
        with mock.patch.object(D["sys"], "argv", argv), \
                mock.patch("builtins.repr", side_effect=counted), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertEqual(raised.exception.code, expected)
        self.assertEqual(len(calls), 1)

    def test_destinations_checks_unique_windows_without_linear_scans(self):
        comparisons = 0

        class Counted(str):
            def __eq__(self, other):
                nonlocal comparisons
                comparisons += 1
                return super().__eq__(other)

            __hash__ = str.__hash__

        class Mapping(str):
            def rsplit(self, sep=None, maxsplit=-1):
                key, dest = super().rsplit(sep, maxsplit)
                return [key, Counted(dest)]

        mappings = [Mapping(f"Meter {i}=win_{i}") for i in range(50)]
        result = D["destinations"]("claude", mappings)
        self.assertEqual(len(result), 50)
        self.assertLessEqual(comparisons, 5)
        with self.assertRaises(ValueError):
            D["destinations"]("claude", ["Meter 1=same", "Meter 2=same"])

    def test_meter_rows_reject_control_or_unbounded_text(self):
        valid = ["This week", "0% used", "Resets Thursday 6:00 PM"]
        cases = (
            (0, "Unused\nmeter"),
            (1, "0% used\n"),
            (2, "x" * 129),
        )
        for index, text in cases:
            row = ["Unused meter", "0% used", "Resets Thursday 6:00 PM"]
            row[index] = text
            with self.subTest(index=index), self.assertRaises(ValueError):
                D["normalize"]("claude", [row, valid], ZONE, NOW, ["This week=main"])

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
        self.assertTrue("".join(output.getvalue().split()).endswith("1-96letters,digits,'_'or'-'"))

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

        def counted_row(row, *args):
            seen.append(row)
            return real_meter_row(row, *args)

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

    def test_buffered_reader_stderr_never_reaches_the_log(self):
        saved = os.dup(2)
        try:
            with tempfile.TemporaryFile() as log:
                os.dup2(log.fileno(), 2)
                with open(2, "w", closefd=False) as retained:
                    with mock.patch.object(D["sys"], "__stderr__", retained):
                        with D["discard_output"]():
                            retained.write("page secret")
                    retained.flush()
                log.seek(0)
                self.assertEqual(log.read(), b"")
        finally:
            os.dup2(saved, 2)
            os.close(saved)

    def test_discard_output_preserves_buffered_output_written_before_entry(self):
        saved = os.dup(2)
        try:
            with tempfile.TemporaryFile() as log:
                os.dup2(log.fileno(), 2)
                with open(2, "w", closefd=False) as retained:
                    with mock.patch.object(D["sys"], "__stderr__", retained):
                        retained.write("before")
                        with D["discard_output"]():
                            retained.write("page secret")
                    retained.flush()
                log.seek(0)
                self.assertEqual(log.read(), b"before")
        finally:
            os.dup2(saved, 2)
            os.close(saved)

    def test_discard_output_flushes_each_shared_stream_once_per_boundary(self):
        stream = mock.Mock(spec=["flush"])
        with mock.patch.object(D["sys"], "stdout", stream), \
                mock.patch.object(D["sys"], "stderr", stream), \
                mock.patch.object(D["sys"], "__stdout__", stream), \
                mock.patch.object(D["sys"], "__stderr__", stream):
            for _ in range(20):
                with D["discard_output"]():
                    pass
        self.assertEqual(stream.flush.call_count, 40)

    def test_unencodable_reader_noise_does_not_lose_the_reading(self):
        def capture(browser, source, account):
            print("noise \udcff")
            print("noise \udcff", file=D["sys"].stderr)
            return [["This week", "100% used", "Resets Thursday 6:00 PM"]]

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

    def test_discard_output_stops_if_an_open_descriptor_cannot_be_duplicated(self):
        with mock.patch.object(D["fcntl"], "fcntl", side_effect=OSError(24, "too many open files")):
            with self.assertRaises(OSError):
                with D["discard_output"]():
                    self.fail("reader must not run without output suppression")

    def test_discard_output_does_not_leak_copy_if_inheritance_check_fails(self):
        with mock.patch.object(D["os"], "get_inheritable", side_effect=OSError(5, "io error")), \
                mock.patch.object(D["fcntl"], "fcntl", wraps=D["fcntl"].fcntl) as dup:
            with self.assertRaises(OSError):
                with D["discard_output"]():
                    self.fail("reader must not run without output suppression")
        dup.assert_not_called()

    def test_discard_output_finishes_cleanup_after_restoration_failure(self):
        real_dup2 = os.dup2
        saved = {fd: os.dup(fd) for fd in (1, 2)}
        calls = []

        def restore(source, target, **kwargs):
            calls.append((source, target))
            if len(calls) == 3:
                raise OSError("restoration failed")
            return real_dup2(source, target, **kwargs)

        try:
            with mock.patch.object(D["os"], "dup2", side_effect=restore), \
                    mock.patch.object(D["os"], "close", wraps=os.close) as close, \
                    self.assertRaises(OSError):
                with D["discard_output"]():
                    pass
            self.assertEqual(len(calls), 4)
            for source, target in calls[2:]:
                self.assertIn(mock.call(source), close.call_args_list)
        finally:
            for fd, copy in saved.items():
                real_dup2(copy, fd)
                os.close(copy)

    def test_discard_output_preserves_descriptor_inheritance(self):
        saved = {fd: os.get_inheritable(fd) for fd in (1, 2)}
        try:
            for flags in ((False, True), (True, False)):
                for fd, flag in zip((1, 2), flags):
                    os.set_inheritable(fd, flag)
                with D["discard_output"]():
                    pass
                self.assertEqual(
                    tuple(os.get_inheritable(fd) for fd in (1, 2)), flags
                )
        finally:
            for fd, flag in saved.items():
                os.set_inheritable(fd, flag)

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

    def test_discard_output_allows_body_to_close_missing_descriptors(self):
        saved = {fd: os.dup(fd) for fd in (1, 2)}
        try:
            for fd in (1, 2):
                with self.subTest(fd=fd):
                    os.close(fd)
                    with D["discard_output"]():
                        os.close(fd)
                    with self.assertRaises(OSError):
                        os.fstat(fd)
                    os.dup2(saved[fd], fd)
        finally:
            for fd, copy in saved.items():
                os.dup2(copy, fd)
                os.close(copy)

    def test_closed_descriptor_noise_cannot_reach_a_reused_file(self):
        saved = os.dup(2)
        try:
            os.close(2)
            with D["discard_output"]():
                with tempfile.TemporaryFile() as reused:
                    with contextlib.suppress(OSError):
                        os.write(2, b"page secret")
                    reused.seek(0)
                    self.assertEqual(reused.read(), b"")
        finally:
            os.dup2(saved, 2)
            os.close(saved)

    def test_discard_output_preserves_open_and_closed_standard_descriptors(self):
        saved = {fd: os.dup(fd) for fd in (1, 2)}
        try:
            for open_fd, closed_fd in ((1, 2), (2, 1)):
                with self.subTest(open_fd=open_fd, closed_fd=closed_fd), \
                        tempfile.TemporaryFile() as target:
                    os.dup2(target.fileno(), open_fd)
                    os.close(closed_fd)
                    with D["discard_output"]():
                        os.write(open_fd, b"noise")
                        with self.assertRaises(OSError):
                            os.write(closed_fd, b"leak")
                    with self.assertRaises(OSError):
                        os.fstat(closed_fd)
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
            None,
            ["Elsewhere", "$40 of $100", "API", "Jan 5, 2030", "Dec 1, 2029"],
            ["Promo", "$40 of $100", "Batch API", "Jan 5, 2030", "Dec 1, 2029"],
        ):
            visible = {"capture_dashboard": lambda *args, row=row: [] if row is None else [row]}
            with self.subTest(row=row), \
                    mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                    mock.patch.object(D["time"], "time", lambda: NOW), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertIn("no API grant named 'Promo' is visible", raised.exception.code)
            self.assertIn("correct --grant", raised.exception.code)
            self.assertIn(
                "Refresh the page and let it finish loading, then run again.",
                raised.exception.code,
            )
            self.assertNotIn("Check the focused page", raised.exception.code)

    def test_grok_meter_errors_offer_another_label_only_for_claude(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        argv = [
            "dashboard.py", "grok", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "weekly=plan",
        ]
        row = ["weekly", "1% used", "Resets Jan 7, 2030 (UTC)"]
        for rows, remedy in (
            ([], "for claude, correct the LABEL in --map"),
            ([row, row], "for claude, choose a unique LABEL in --map"),
        ):
            visible = {"capture_dashboard": lambda *args, rows=rows: rows}
            with self.subTest(remedy=remedy), \
                    mock.patch.object(D["runpy"], "run_path", return_value=visible), \
                    mock.patch.object(D["time"], "time", lambda: NOW), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertIn(remedy, raised.exception.code)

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

    def test_skipped_reset_is_reported_as_reset_due_at_the_jump_minute(self):
        jump = int(datetime.datetime(2030, 3, 10, 3, 0, tzinfo=ZONE).timestamp())
        for second in (0, 1, 59):
            with self.subTest(second=second), self.assertRaises(D["ResetDue"]):
                D["next_reset"]("Resets at 2:30 AM", ZONE, jump + second)
        self.assertEqual(
            D["next_reset"]("Resets at 2:30 AM", ZONE, jump + 60),
            int(datetime.datetime(2030, 3, 11, 2, 30, tzinfo=ZONE).timestamp()),
        )

    def test_claude_normalize_parses_shared_meter_amounts_once(self):
        calls = []
        real_dollars = D["dollars"]

        def counted(value):
            calls.append(value)
            return real_dollars(value)

        rows = [
            [f"Meter {i}", f"${i} / $120 USD used", "Resets Thursday 6:00 PM"]
            for i in range(1, 21)
        ]
        mappings = [f"Meter {i}=win_{i}" for i in range(1, 21)]
        with mock.patch.dict(D["normalize"].__globals__, {"dollars": counted}):
            result = D["normalize"]("claude", rows, ZONE, NOW, mappings)
        self.assertEqual(len(result["windows"]), 20)
        self.assertEqual(result["windows"]["win_1"]["remaining_bps"], 9916)
        self.assertEqual(len(calls), 21)
        self.assertEqual(calls.count("$120"), 1)

    def test_command_explains_exhausted_file_descriptor_limits(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        for code in (D["errno"].EMFILE, D["errno"].ENFILE):
            load = mock.Mock()
            output = io.StringIO()
            with self.subTest(code=code), \
                    mock.patch.object(D["fcntl"], "fcntl", side_effect=OSError(code, "limit")), \
                    mock.patch.object(D["runpy"], "run_path", load), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    contextlib.redirect_stdout(output), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertIn("file descriptor limit was reached", raised.exception.code)
            self.assertIn("Close unused files or programs, then run again", raised.exception.code)
            self.assertNotIn("Check the focused page", raised.exception.code)
            self.assertEqual(output.getvalue(), "")
            load.assert_not_called()

    def test_command_explains_a_missing_null_device(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        real_open = os.open

        def missing(name, *args, **kwargs):
            if name == os.devnull:
                raise FileNotFoundError(D["errno"].ENOENT, "missing")
            return real_open(name, *args, **kwargs)

        load = mock.Mock()
        with mock.patch.object(D["os"], "open", side_effect=missing), \
                mock.patch.object(D["runpy"], "run_path", load), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(SystemExit) as raised:
            run(path, run_name="__main__")
        self.assertIn("page reader could not be suppressed", raised.exception.code)
        self.assertIn(f"Check that {os.devnull} exists", raised.exception.code)
        self.assertNotIn("Check the focused page", raised.exception.code)
        load.assert_not_called()

    def test_command_explains_file_descriptor_limits_during_capture(self):
        run = runpy.run_path
        path = str(Path(__file__).with_name("dashboard.py"))
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        for code in (D["errno"].EMFILE, D["errno"].ENFILE):
            capture = mock.Mock(side_effect=OSError(code, "limit"))
            output = io.StringIO()
            with self.subTest(code=code), \
                    mock.patch.object(D["runpy"], "run_path", return_value={"capture_dashboard": capture}), \
                    mock.patch.object(D["sys"], "argv", argv), \
                    contextlib.redirect_stdout(output), \
                    self.assertRaises(SystemExit) as raised:
                run(path, run_name="__main__")
            self.assertIn("file descriptor limit was reached", raised.exception.code)
            self.assertIn("Close unused files or programs, then run again", raised.exception.code)
            self.assertEqual(output.getvalue(), "")
            capture.assert_called_once_with("safari", "claude", None)

    def test_output_suppression_failure_does_not_blame_visible_py(self):
        argv = [
            "dashboard.py", "claude", "--browser", "safari",
            "--timezone", "America/New_York", "--map", "This week=main",
        ]
        load = mock.Mock()
        with mock.patch.object(D["fcntl"], "fcntl", side_effect=OSError(24, "too many open files")), \
                mock.patch.object(D["runpy"], "run_path", load), \
                mock.patch.object(D["sys"], "argv", argv), \
                self.assertRaises(OSError):
            D["main"]()
        load.assert_not_called()

    def test_openai_normalize_rejects_grant_names(self):
        rows = [["Dec 1, 2029", "Active", "$54.00 / $120.00", "Jan 4, 2030"]]
        result = D["normalize"](
            "openai", rows, ZONE, NOW, ["credit=grant"], account="Example"
        )
        self.assertEqual(result["windows"]["grant"]["remaining_bps"], 4500)
        with self.assertRaises(ValueError):
            D["normalize"](
                "openai", rows, ZONE, NOW, ["credit=grant"], "Promo", "Example"
            )

    def test_meter_normalize_rejects_account_and_grant_names(self):
        for source, row, mapping in (
            ("claude", ["This week", "0% used", "Resets Thursday 6:00 PM"], "This week=main"),
            ("grok", ["weekly", "1% used", "Resets Jan 7, 2030 (UTC)"], "weekly=plan"),
        ):
            for kwargs in ({"grant": "Promo"}, {"account": "Example"}):
                with self.subTest(source=source, **kwargs), self.assertRaises(ValueError):
                    D["normalize"](source, [row], ZONE, NOW, [mapping], **kwargs)

    def test_claude_normalize_bounds_unmapped_cell_cache(self):
        rows = [["This week", "0% used", "Resets Thursday 6:00 PM"]] + [
            [f"Unused meter {i}", f"{i} used", f"Resets {i}"]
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
        self.assertLess(peak - before, 20000)

    def test_grant_evidence_does_not_format_a_zone_with_a_key(self):
        calls = []

        class CountedZone(ZoneInfo):
            def __str__(self):
                calls.append(self.key)
                return super().__str__()

        rows = [["Dec 1, 2029", "Active", "$54.00 / $120.00", "Jan 4, 2030"]]
        expected = D["normalize"](
            "openai", rows, ZONE, NOW, ["credit=grant"], account="Example"
        )
        zone = CountedZone("America/New_York")
        for _ in range(20):
            result = D["normalize"](
                "openai", rows, zone, NOW, ["credit=grant"], account="Example"
            )
            self.assertEqual(result, expected)
        self.assertEqual(calls, [])

    def test_grant_normalize_accepts_time_zone_without_key_attribute(self):
        rows = [["Dec 1, 2029", "Active", "$54.00 / $120.00", "Jan 4, 2030"]]
        result = D["normalize"](
            "openai", rows, datetime.timezone.utc, NOW, ["credit=grant"], account="Example"
        )
        expected = D["normalize"](
            "openai", rows, ZoneInfo("UTC"), NOW, ["credit=grant"], account="Example"
        )
        self.assertEqual(result, expected)

    def test_grant_cells_cannot_borrow_validation_from_another_row(self):
        class Name(str):
            def __hash__(self):
                return 1

            def __eq__(self, other):
                return isinstance(other, Name)

        rows = [
            [Name("Promo"), "$40 of $100", "API", "Jan 5, 2030", "Dec 1, 2029"],
            [Name("Other\nGrant"), "$40 of $100", "API", "Jan 6, 2030", "Dec 1, 2029"],
        ]
        with self.assertRaises(ValueError):
            D["grants"]("anthropic", rows, ZONE, NOW, "Promo")

    def test_grant_balances_never_borrow_another_rows_amounts(self):
        class Disguised(str):
            def __hash__(self):
                return 1

            def __eq__(self, other):
                return isinstance(other, Disguised)

        rows = [
            ["Nov 1, 2029", "Inactive", Disguised("$0.00 / $120.00"), "-"],
            ["Dec 1, 2029", "Active", Disguised("$54.00 / $120.00"), "Jan 4, 2030"],
        ]
        self.assertEqual(D["grants"]("openai", rows, ZONE, NOW, None)[0], 4500)

    def test_grant_dates_never_borrow_another_rows_timestamp(self):
        class Disguised(str):
            def __hash__(self):
                return 1

            def __eq__(self, other):
                return isinstance(other, Disguised)

        rows = [
            [
                Disguised("Dec 1, 2029"),
                "Active",
                "$20 / $100",
                Disguised("Jan 4, 2030"),
            ],
            [
                Disguised("Dec 2, 2029"),
                "Active",
                "$40 / $100",
                Disguised("Jan 5, 2030"),
            ],
        ]
        self.assertEqual(
            D["grants"]("openai", rows, ZONE, NOW, None),
            (2000, int(datetime.datetime(2030, 1, 4, tzinfo=ZONE).timestamp())),
        )
