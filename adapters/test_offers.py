import datetime
import json
import os
from pathlib import Path
import runpy
import struct
import subprocess
import sys
import tempfile
import unittest
import zoneinfo
from zoneinfo import ZoneInfo

SCRIPT = Path(__file__).with_name("offers.py")
D = runpy.run_path(str(SCRIPT))
START = int(datetime.datetime(2026, 12, 21, 19, 0, tzinfo=datetime.timezone.utc).timestamp())


def labels():
    return {
        "timezone": "America/New_York",
        "rows": [
            ["This week", "70% used", "Resets Friday 6:00 PM"],
            ["Claude Duet credit", "$3.48 / $15 USD used", "Resets Fri 6:00 PM"],
            ["24-hour limit", "$3.21 / $20 USD used", "Resets at 9:08 AM"],
        ],
        "weekly_reset": "Dec 25, 2:59 AM EST",
        "boost_until": "Jan 3, 4 PM PT",
        "claim_by": "Dec 25, 2:59 AM EST",
    }


def current():
    """The same with dates that are still ahead, for a program that asks the clock."""
    now = datetime.datetime.now(ZoneInfo("America/New_York"))
    soon, later = (now + datetime.timedelta(days=days) for days in (2, 9))
    ends = f"{soon:%b} {soon.day}, 2:59 AM {soon.tzname()}"
    return dict(labels(), weekly_reset=ends, claim_by=ends, boost_until=f"{later:%b} {later.day}, 4 PM PT")


class OfferReaderTests(unittest.TestCase):
    def test_actual_label_format_year_boundary_and_independent_duet_meters(self):
        data = D["parse"](labels(), START)
        self.assertEqual(data["remaining_bps"], 3000)
        self.assertEqual(data["boost_until"], 1799020800)
        self.assertEqual(data["weekly_expires_at"], 1798185540)
        self.assertTrue(data["holiday_weekly"])
        self.assertEqual(data["duet"]["duet-week"]["remaining_bps"], 7680)
        self.assertEqual(data["duet"]["duet-day"]["remaining_bps"], 8395)
        self.assertNotEqual(data["duet"]["duet-day"]["reset_at"], data["reset_at"])

    def test_end_is_the_same_in_a_zone_without_an_american_abbreviation(self):
        for zone, label in (("Europe/Berlin", "8:59 AM GMT+1"), ("Asia/Kolkata", "1:29 PM GMT+5:30")):
            panel = dict(labels(), timezone=zone, weekly_reset="Dec 25, " + label,
                         claim_by="Dec 25, " + label)
            with self.subTest(zone=zone):
                data = D["parse"](panel, START)
                self.assertEqual(data["weekly_expires_at"], 1798185540)
                self.assertTrue(data["holiday_weekly"])
                with self.assertRaises(ValueError):
                    D["parse"](dict(panel, timezone="Asia/Tokyo"), START)

    def test_banner_alone_cannot_indicate_a_redeemable_reset(self):
        panel = labels()
        panel.update(weekly_reset="")
        result = D["parse"](panel, START)
        self.assertFalse(result["holiday_weekly"])
        self.assertIsNone(result["weekly_expires_at"])
        self.assertIsNotNone(result["boost_until"])
        panel.update(claim_by="", boost_until="")
        self.assertIsNone(D["parse"](panel, START)["boost_until"])

    def test_ordinary_weekly_reset_does_not_cover_other_meters(self):
        panel = labels()
        panel.update(claim_by="", boost_until="")
        panel["rows"].pop()
        result = D["parse"](panel, START)
        self.assertEqual(result["weekly_expires_at"], 1798185540)
        self.assertFalse(result["holiday_weekly"])
        self.assertEqual(result["duet"], {})

    def test_missing_duet_rows_skip_meter_normalization(self):
        calls = 0
        original = D["METER"]["normalize"]

        def counted(*args, **kwargs):
            nonlocal calls
            calls += 1
            return original(*args, **kwargs)

        D["METER"]["normalize"] = counted
        self.addCleanup(D["METER"].__setitem__, "normalize", original)
        panel = labels()
        panel["rows"] = panel["rows"][:1]
        self.assertEqual(D["parse"](panel, START)["duet"], {})
        self.assertEqual(calls, 0)

    def test_malformed_duet_rows_fail_closed(self):
        panel = labels()
        panel["rows"][1][1] = "credit was cut short"
        with self.assertRaises(ValueError):
            D["parse"](panel, START)

    def test_repeated_parses_match_an_offer_date_once(self):
        calls = 0
        label = "Dec 25, 3:00 AM EST"
        re_module = D["parse"].__globals__["re"]
        original = re_module.fullmatch

        def counted(pattern, text, *args, **kwargs):
            nonlocal calls
            if text == label:
                calls += 1
            return original(pattern, text, *args, **kwargs)

        re_module.fullmatch = counted
        self.addCleanup(re_module.__setattr__, "fullmatch", original)
        panel = dict(labels(), weekly_reset=label, boost_until="", claim_by="")
        for step in range(20):
            self.assertEqual(D["parse"](panel, START + step * 60)["weekly_expires_at"], 1798185600)
        self.assertEqual(calls, 1)
        with self.assertRaisesRegex(ValueError, "date not within 100 days"):
            D["parse"](panel, 1798185600)

    def test_repeated_parses_reuse_resolved_offer_deadlines(self):
        zone_calls = ts_calls = 0
        orig_zones, orig_ts = D["METER"]["zone_names"], D["METER"]["timestamp"]

        def count_zones(*args, **kwargs):
            nonlocal zone_calls
            zone_calls += 1
            return orig_zones(*args, **kwargs)

        def count_ts(*args, **kwargs):
            nonlocal ts_calls
            ts_calls += 1
            return orig_ts(*args, **kwargs)

        D["METER"]["zone_names"] = count_zones
        D["METER"]["timestamp"] = count_ts
        self.addCleanup(D["METER"].__setitem__, "zone_names", orig_zones)
        self.addCleanup(D["METER"].__setitem__, "timestamp", orig_ts)
        panel = dict(labels(), weekly_reset="Dec 26, 2:59 AM EST",
                     claim_by="Dec 26, 2:59 AM EST", boost_until="Jan 4, 4 PM PT")
        first = D["parse"](panel, START)
        for step in range(1, 20):
            self.assertEqual(D["parse"](panel, START + step * 60)["weekly_expires_at"],
                             first["weekly_expires_at"])
        self.assertEqual(zone_calls, 1)
        self.assertEqual(ts_calls, 3)

    def test_repeated_parses_resolve_each_offer_deadline_once(self):
        calls = 0
        parse_globals = D["parse"].__globals__
        original = parse_globals["datetime"]

        class CountedDatetime(original):
            @classmethod
            def fromtimestamp(cls, timestamp, tz=None):
                nonlocal calls
                calls += 1
                return original.fromtimestamp(timestamp, tz)

        parse_globals["datetime"] = CountedDatetime
        self.addCleanup(parse_globals.__setitem__, "datetime", original)
        end_times = parse_globals.get("_END_TIMES")
        if end_times is not None:
            end_times.clear()
        panel = dict(labels(), weekly_reset="Dec 28, 2:59 AM EST",
                     claim_by="Dec 28, 2:59 AM EST", boost_until="Jan 6, 4 PM PT")
        first = D["parse"](panel, START)
        for step in range(1, 20):
            result = D["parse"](panel, START + step * 60)
            self.assertEqual(result["weekly_expires_at"],
                             first["weekly_expires_at"])
            self.assertEqual(result["boost_until"], first["boost_until"])
        self.assertEqual(calls, 2)

    def test_repeated_parses_check_each_row_cell_length_once(self):
        calls = 0
        parse_globals = D["parse"].__globals__
        original = len
        panel = labels()
        cells = {v for row in panel["rows"] for v in row}

        def counted(obj):
            nonlocal calls
            if type(obj) is str and obj in cells:
                calls += 1
            return original(obj)

        parse_globals["len"] = counted
        self.addCleanup(parse_globals.pop, "len", None)
        row_cells = parse_globals.get("_row_cells")
        if row_cells is not None:
            row_cells.cache_clear()
        first = D["parse"](panel, START)
        for step in range(1, 20):
            self.assertEqual(D["parse"](panel, START + step * 60)["remaining_bps"],
                             first["remaining_bps"])
        self.assertEqual(calls, 9)

    def test_repeated_parses_reuse_parsed_claude_meter(self):
        calls = 0
        original = D["METER"]["claude_meter"]

        def counted(*args, **kwargs):
            nonlocal calls
            calls += 1
            return original(*args, **kwargs)

        D["METER"]["claude_meter"] = counted
        self.addCleanup(D["METER"].__setitem__, "claude_meter", original)
        panel = labels()
        panel["rows"][0][1] = "65% used"
        first = D["parse"](panel, START)
        for step in range(1, 20):
            self.assertEqual(D["parse"](panel, START + step * 60)["remaining_bps"],
                             first["remaining_bps"])
        self.assertEqual(calls, 1)

    def test_repeated_parses_normalize_each_row_once(self):
        calls = 0
        parse_globals = D["parse"].__globals__
        original = parse_globals["plain_spaces"]
        panel = labels()
        cells = {v for row in panel["rows"] for v in row}

        def counted(text):
            nonlocal calls
            if text in cells:
                calls += 1
            return original(text)

        parse_globals["plain_spaces"] = counted
        self.addCleanup(parse_globals.__setitem__, "plain_spaces", original)
        row_cells = parse_globals.get("_row_cells")
        if row_cells is not None:
            row_cells.cache_clear()
        first = D["parse"](panel, START)
        for step in range(1, 20):
            self.assertEqual(D["parse"](panel, START + step * 60)["remaining_bps"],
                             first["remaining_bps"])
        self.assertEqual(calls, 9)

    def test_repeated_parses_reuse_normalized_spaces(self):
        calls = 0
        re_module = D["parse"].__globals__["re"]
        original = re_module.sub

        def counted(pattern, replacement, text, *args, **kwargs):
            nonlocal calls
            if pattern == "[\u00a0\u202f]" and replacement == " ":
                calls += 1
            return original(pattern, replacement, text, *args, **kwargs)

        re_module.sub = counted
        self.addCleanup(re_module.__setattr__, "sub", original)
        D["plain_spaces"].cache_clear()
        panel = labels()
        first = D["parse"](panel, START)
        self.assertEqual(calls, 0)
        panel["weekly_reset"] = panel["weekly_reset"].replace(" ", "\u202f")
        for step in range(1, 20):
            self.assertEqual(D["parse"](panel, START + step * 60)["weekly_expires_at"],
                             first["weekly_expires_at"])
        self.assertEqual(calls, 1)

    def test_repeated_parses_check_each_time_zone_part_once(self):
        calls = {"America": 0, "New_York": 0}
        re_module = D["parse"].__globals__["re"]
        original = re_module.fullmatch

        def counted(pattern, text, *args, **kwargs):
            if text in calls:
                calls[text] += 1
            return original(pattern, text, *args, **kwargs)

        re_module.fullmatch = counted
        self.addCleanup(re_module.__setattr__, "fullmatch", original)
        D["_zone"].cache_clear()
        panel = dict(labels(), rows=[["This week", "0% used", ""]], boost_until="", claim_by="")
        for step in range(20):
            now = START + step * 60
            self.assertEqual(D["parse"](panel, now)["reset_at"], now + 900)
        self.assertEqual(calls, {"America": 1, "New_York": 1})

    def test_repeated_parses_reuse_time_zones(self):
        calls = 0
        parse_globals = D["parse"].__globals__
        original = parse_globals["ZoneInfo"]

        def counted(*args, **kwargs):
            nonlocal calls
            calls += 1
            return original(*args, **kwargs)

        parse_globals["ZoneInfo"] = counted
        self.addCleanup(parse_globals.__setitem__, "ZoneInfo", original)
        panel = dict(labels(), timezone="America/Chicago",
                     weekly_reset="Dec 25, 1:59 AM CST", claim_by="Dec 25, 1:59 AM CST")
        first = D["parse"](panel, START)
        for step in range(1, 20):
            self.assertEqual(D["parse"](panel, START + step * 60)["weekly_expires_at"],
                             first["weekly_expires_at"])
        self.assertLessEqual(calls, 2)

    def test_matching_claim_by_reuses_parsed_weekly_reset(self):
        calls = 0
        parse_globals = D["parse"].__globals__
        original = parse_globals["end_time"]

        def counted(*args, **kwargs):
            nonlocal calls
            calls += 1
            return original(*args, **kwargs)

        parse_globals["end_time"] = counted
        self.addCleanup(parse_globals.__setitem__, "end_time", original)
        panel = labels()
        for step in range(5):
            result = D["parse"](panel, START + step * 60)
            self.assertTrue(result["holiday_weekly"])
        self.assertEqual(calls, 10)

    def test_blank_duet_label_does_not_hide_the_weekly_meter(self):
        for row in (1, 2):
            for cell in (1, 2):
                with self.subTest(row=row, cell=cell):
                    panel = labels()
                    panel["rows"][row][cell] = ""
                    result = D["parse"](panel, START)
                    self.assertEqual(result["remaining_bps"], 3000)
                    self.assertEqual(result["weekly_expires_at"], 1798185540)
                    self.assertEqual(result["duet"], {})
        for cell in (1, 2):
            panel = labels()
            panel["rows"][0][cell] = ""
            with self.subTest(weekly=cell), self.assertRaises(ValueError):
                D["parse"](panel, START)

    def test_whitespace_only_duet_label_does_not_hide_the_weekly_meter(self):
        for blank in (" ", "\u00a0", "\u202f"):
            for row in (1, 2):
                for cell in (1, 2):
                    with self.subTest(blank=ascii(blank), row=row, cell=cell):
                        panel = labels()
                        panel["rows"][row][cell] = blank
                        result = D["parse"](panel, START)
                        self.assertEqual(result["remaining_bps"], 3000)
                        self.assertEqual(result["weekly_expires_at"], 1798185540)
                        self.assertEqual(result["duet"], {})

    def test_partial_duet_day_does_not_hide_the_weekly_meter(self):
        panel = labels()
        panel["rows"][2] = ["24-hour limit", "$3.21 /", ""]
        weekly = dict(panel, rows=panel["rows"][:1])
        self.assertEqual(D["parse"](panel, START), D["parse"](weekly, START))

    def test_repeated_parses_check_a_partial_amount_once(self):
        panel = labels()
        panel["rows"][2] = ["24-hour limit", "% used", ""]
        D["_claude_meter"].cache_clear()
        for step in range(20):
            result = D["parse"](panel, START + step * 60)
            self.assertEqual(result["remaining_bps"], 3000)
            self.assertEqual(result["duet"], {})
        # The same partial amount must still fail on the weekly row.
        panel["rows"][0][1] = "% used"
        with self.assertRaises(ValueError):
            D["parse"](panel, START)
        self.assertEqual(D["_claude_meter"].cache_info().misses, 2)

    def test_an_unused_day_of_duet_does_not_hide_its_weekly_credit(self):
        week = D["parse"](labels(), START)["duet"]["duet-week"]
        for used in ("$0 / $20 USD used", "0% used"):
            with self.subTest(used=used):
                panel = labels()
                panel["rows"][2] = ["24-hour limit", used, ""]
                self.assertEqual(D["parse"](panel, START)["duet"], {
                    "duet-week": week, "duet-day": {"remaining_bps": 10000, "reset_at": START + 900}})
        # The day alone says nothing about the credit.
        panel["rows"][1][2] = ""
        self.assertEqual(D["parse"](panel, START)["duet"], {})

    def test_a_week_that_nobody_used_yet_still_shows_the_free_reset(self):
        def read(used):
            panel = labels()
            panel["rows"][0] = ["This week", used, ""]
            return D["parse"](panel, START)

        data = read("0% used")
        # The page names no end before the first use. This one stands in until the next reading.
        self.assertEqual((data["remaining_bps"], data["reset_at"]), (10000, START + 900))
        self.assertEqual(data["weekly_expires_at"], 1798185540)
        for used in ("1% used", "100% used", ""):
            with self.subTest(used=used), self.assertRaises(ValueError):
                read(used)

    def test_no_break_spaces_read_like_ordinary_spaces(self):
        expected = D["parse"](labels(), START)
        for space in ("\u00a0", "\u202f"):
            with self.subTest(space=ascii(space)):
                panel = labels()
                panel["rows"] = [[v.replace(" ", space) for v in row] for row in panel["rows"]]
                for key in ("weekly_reset", "boost_until", "claim_by"):
                    panel[key] = panel[key].replace(" ", space)
                self.assertEqual(D["parse"](panel, START), expected)

    def test_blank_fable_label_does_not_hide_other_meters(self):
        expected = D["parse"](labels(), START)
        for name in ("Fable", "Claude Fable"):
            for cell in (1, 2):
                with self.subTest(name=name, cell=cell):
                    panel = labels()
                    row = [name, "10% used", "Resets Friday 6:00 PM"]
                    row[cell] = ""
                    panel["rows"].append(row)
                    self.assertEqual(D["parse"](panel, START), expected)

    def test_changed_contested_or_expired_dates_fail_closed(self):
        for update in (
            {"claim_by": "Dec 24, 2:59 AM EST"},
            {"weekly_reset": "Dec 25, 02:59 AM EST"},
            {"weekly_reset": "Dec 25, 2:59 AM EDT"},
            {"weekly_reset": "Dec 25, 2:59 AM PT"},
            {"weekly_reset": "Dec 15, 2:59 AM EST"},
            {"boost_until": "Dec 22, 4 PM PT"},
            {"boost_until": "Jan 3, 4 PM PST"},
            {"boost_until": "Jan 3, 4 PM PT\n"},
            {"claim_by": ""},
            {"account": "PRIVATE"},
        ):
            with self.subTest(update=update), self.assertRaises(ValueError):
                D["parse"](dict(labels(), **update), START)
        with self.assertRaises(ValueError):
            D["parse"](labels(), 1798185540)
        with self.assertRaises(ValueError):
            D["end_time"]("Nov 1, 1:15 AM EDT", ZoneInfo("America/New_York"), START - 70*86400)

    def test_offer_date_does_not_depend_on_the_computers_locale(self):
        parse_globals = D["parse"].__globals__
        original = parse_globals["datetime"]

        class LocaleDatetime(original):
            @classmethod
            def strptime(cls, text, format):
                if "%b" in format or "%p" in format:
                    raise ValueError("locale has no English month or meridiem names")
                return original.strptime(text, format)

        parse_globals["datetime"] = LocaleDatetime
        self.addCleanup(parse_globals.__setitem__, "datetime", original)
        panel = dict(labels(), weekly_reset="Dec 27, 2:59 AM EST",
                     claim_by="Dec 27, 2:59 AM EST", boost_until="Jan 5, 4 PM PT")
        self.assertTrue(D["parse"](panel, START)["holiday_weekly"])

    def test_clock_change_in_another_year_does_not_reject_deadline(self):
        utc = datetime.timezone.utc
        now = int(datetime.datetime(2025, 10, 12, 19, 0, tzinfo=utc).timestamp())
        end = int(datetime.datetime(2025, 11, 1, 5, 15, tzinfo=utc).timestamp())
        self.assertEqual(
            D["end_time"]("Nov 1, 1:15 AM EDT", ZoneInfo("America/New_York"), now), end)

    def test_unscoped_or_duplicated_weekly_rows_rejected(self):
        for extra in (
            ["This week", "1% used", "Resets Thu 6:00 PM"],
            ["Private", "1% used", "Resets Thu 6:00 PM"],
        ):
            sample = labels()
            sample["rows"].append(extra)
            with self.assertRaises(ValueError):
                D["parse"](sample, START)
        sample = labels()
        sample["rows"][0][1] = "$1 / $10 USD used"
        with self.assertRaises(ValueError):
            D["parse"](sample, START)

    def test_missing_weekly_row_raises_value_error(self):
        sample = labels()
        sample["rows"] = sample["rows"][1:]
        with self.assertRaises(ValueError):
            D["parse"](sample, START)

    def test_missing_or_incomplete_weekly_row_says_what_to_send(self):
        for rows in ([], labels()["rows"][1:],
                     [["This week", "", "Resets Friday 6:00 PM"]],
                     [["This week", "70% used", " "]]):
            with self.subTest(rows=rows):
                bad = subprocess.run([sys.executable, "-I", "-S", "-O", SCRIPT],
                                     input=json.dumps(dict(labels(), rows=rows)).encode(),
                                     capture_output=True, timeout=10)
                self.assertEqual(bad.returncode, 1)
                self.assertEqual(bad.stdout, b"")
                self.assertEqual(bad.stderr.splitlines(), [
                    b'The "This week" row is missing or incomplete. '
                    b'Send the full row from the Claude Usage dialog, '
                    b'including the percentage used and reset time when shown.'])

    def test_no_content_on_error_in_isolated_interpreter(self):
        for payload in (json.dumps(dict(labels(), extra="PRIVATE")).encode(), b"PRIVATE"*1300):
            bad = subprocess.run([sys.executable, "-I", "-S", "-O", SCRIPT],
                                 input=payload, capture_output=True, timeout=10)
            self.assertNotEqual(bad.returncode, 0)
            self.assertEqual(bad.stdout, b"")
            self.assertNotIn(b"PRIVATE", bad.stderr)

    def test_missing_dashboard_says_to_restore_it(self):
        with tempfile.TemporaryDirectory() as folder:
            copy = Path(folder, "offers.py")
            copy.write_bytes(SCRIPT.read_bytes())
            bad = subprocess.run([sys.executable, "-I", "-S", "-O", copy],
                                 input=b"", capture_output=True, timeout=10)
        self.assertEqual(bad.returncode, 1)
        self.assertEqual(bad.stdout, b"")
        self.assertIn(b"dashboard.py is missing", bad.stderr)
        self.assertNotIn(b"Traceback", bad.stderr)

    def test_incomplete_dashboard_says_to_restore_it(self):
        for damaged in (b"", b"x = 1\n", b"def require(condition):\n    if not condition:\n"):
            with self.subTest(dashboard=damaged), tempfile.TemporaryDirectory() as folder:
                copy = Path(folder, "offers.py")
                copy.write_bytes(SCRIPT.read_bytes())
                Path(folder, "dashboard.py").write_bytes(damaged)
                bad = subprocess.run([sys.executable, "-I", "-S", "-O", copy],
                                     input=b"", capture_output=True, timeout=10)
                self.assertEqual(bad.returncode, 1)
                self.assertEqual(bad.stdout, b"")
                self.assertIn(b"dashboard.py is incomplete", bad.stderr)
                self.assertNotIn(b"Traceback", bad.stderr)

    def test_oversized_input_says_to_send_only_usage_dialog_labels(self):
        payload = json.dumps(dict(labels(), padding="x" * 8192)).encode()
        bad = subprocess.run([sys.executable, "-I", "-S", "-O", SCRIPT],
                             input=payload, capture_output=True, timeout=10)
        self.assertEqual(bad.returncode, 1)
        self.assertEqual(bad.stdout, b"")
        self.assertIn(b"longer than 8192 bytes", bad.stderr)
        self.assertIn(b"Usage dialog", bad.stderr)

    def test_closed_output_pipe_says_the_output_reader_closed(self):
        read_fd, write_fd = os.pipe()
        os.close(read_fd)
        try:
            bad = subprocess.run([sys.executable, "-I", "-S", "-O", SCRIPT],
                                 input=json.dumps(current()).encode(), stdout=write_fd,
                                 stderr=subprocess.PIPE, timeout=10)
        finally:
            os.close(write_fd)
        self.assertEqual(bad.returncode, 1)
        self.assertIn(b"output reader closed", bad.stderr)
        self.assertNotIn(b"BrokenPipeError", bad.stderr)

    def test_unwritable_output_says_the_output_could_not_be_written(self):
        output = os.open(os.devnull, os.O_RDONLY)
        try:
            bad = subprocess.run([sys.executable, "-I", "-S", "-O", SCRIPT],
                                 input=json.dumps(current()).encode(), stdout=output,
                                 stderr=subprocess.PIPE, timeout=10)
        finally:
            os.close(output)
        self.assertEqual(bad.returncode, 1)
        self.assertIn(b"output could not be written", bad.stderr)
        self.assertNotIn(b"Could not confirm", bad.stderr)
        self.assertNotIn(b"OSError", bad.stderr)

    def test_closed_output_says_the_output_could_not_be_written(self):
        for setup in ("sys.stdout = None", "sys.stdout.close()"):
            with self.subTest(stdout=setup):
                closed = [sys.executable, "-I", "-S", "-c",
                          f"import runpy, sys; {setup}; runpy.run_path(sys.argv.pop(), run_name='__main__')",
                          str(SCRIPT)]
                bad = subprocess.run(closed, input=json.dumps(current()).encode(), capture_output=True, timeout=10)
                self.assertEqual(bad.returncode, 1)
                self.assertIn(b"output could not be written", bad.stderr)
                self.assertNotIn(b"Could not confirm", bad.stderr)

    def test_unwritable_output_without_fileno_says_output_could_not_be_written(self):
        setup = (
            "import io, runpy, sys\n"
            "class BadOut(io.StringIO):\n"
            "    def write(self, text):\n"
            "        raise OSError('disk full')\n"
            "sys.stdout = BadOut()\n"
            "runpy.run_path(sys.argv.pop(), run_name='__main__')\n"
        )
        bad = subprocess.run([sys.executable, "-I", "-S", "-c", setup, str(SCRIPT)],
                             input=json.dumps(current()).encode(), capture_output=True, timeout=10)
        self.assertEqual(bad.returncode, 1)
        self.assertIn(b"output could not be written", bad.stderr)
        self.assertNotIn(b"Could not confirm", bad.stderr)

    def test_time_zone_cannot_open_a_drive_path(self):
        parse_globals = D["parse"].__globals__
        original = parse_globals["ZoneInfo"]

        def opened(name):
            raise AssertionError("time zone opened")

        parse_globals["ZoneInfo"] = opened
        self.addCleanup(parse_globals.__setitem__, "ZoneInfo", original)
        for alias in ("C:/Outside", "C:Outside", "NUL", "America/cOn", "AUX/Outside", "PRN",
                      "CLOCK$", "CONIN$", "CONOUT$", "America/CoM1", "Etc/LPT\u00b2", "COM0",
                      "America/LpT10", "Etc/COM\u2070"): 
            with self.subTest(timezone=alias), self.assertRaises(ValueError):
                D["parse"](dict(labels(), timezone=alias), START)

    def test_time_zone_cannot_name_a_file_outside_the_zone_folder(self):
        with tempfile.TemporaryDirectory() as folder:
            inside, outside = Path(folder, "zoneinfo"), Path(folder, "_")
            inside.mkdir()
            outside.mkdir()
            # A minimal time zone file that is always five hours behind UTC.
            (outside / "Outside").write_bytes(b"TZif" + bytes(16) + struct.pack(
                ">6l lbb 4s", 0, 0, 0, 0, 1, 4, -5 * 3600, 0, 0, b"EST"))
            self.addCleanup(zoneinfo.reset_tzpath)
            zoneinfo.reset_tzpath(to=[str(inside), *zoneinfo.TZPATH])
            try:
                (inside / "Linked").symlink_to(outside / "Outside")
            except (OSError, NotImplementedError):
                pass
            else:
                with self.assertRaises(ValueError):
                    D["parse"](dict(labels(), timezone="Linked"), START)
            with self.assertRaises(ValueError):
                D["parse"](dict(labels(), timezone="../_/Outside"), START)

    def test_time_zone_rejects_backslashes(self):
        with self.assertRaises(ValueError):
            D["parse"](dict(labels(), timezone="America\\New_York"), START)

    def test_time_zone_rejects_empty_leading_and_trailing_parts(self):
        parse_globals = D["parse"].__globals__
        original = parse_globals["ZoneInfo"]

        def opened(name):
            raise AssertionError("time zone opened")

        parse_globals["ZoneInfo"] = opened
        self.addCleanup(parse_globals.__setitem__, "ZoneInfo", original)
        for alias in ("/America/New_York", "America/New_York/",
                      "America /New_York", "America/New_York "):
            with self.subTest(timezone=alias), self.assertRaises(ValueError):
                D["parse"](dict(labels(), timezone=alias), START)

    def test_time_zone_cannot_alias_a_zone_under_another_name(self):
        for alias in ("./America/New_York", "America//New_York", "America/./New_York",
                      "America/New_York.", "America/New_York/."):
            with self.subTest(timezone=alias), self.assertRaises(ValueError):
                D["parse"](dict(labels(), timezone=alias), START)

    def test_time_zone_rejects_control_characters(self):
        for bad in ("America/New_York\n", "America/New_York\x1b"):
            with self.subTest(timezone=bad), self.assertRaises(ValueError):
                D["parse"](dict(labels(), timezone=bad), START)

    def test_unknown_time_zone_says_what_to_send(self):
        payload = json.dumps(dict(labels(), timezone="PRIVATE Time")).encode()
        bad = subprocess.run([sys.executable, "-I", "-S", "-O", SCRIPT],
                             input=payload, capture_output=True, timeout=10)
        self.assertEqual(bad.returncode, 1)
        self.assertEqual(bad.stdout, b"")
        self.assertIn(b"time zone was not found", bad.stderr)
        self.assertIn(b"America/New_York", bad.stderr)
        self.assertNotIn(b"PRIVATE", bad.stderr)

    def test_non_object_input_says_to_pipe_the_usage_dialog_object(self):
        payload = json.dumps([labels()]).encode()
        bad = subprocess.run([sys.executable, "-I", "-S", "-O", SCRIPT],
                             input=payload, capture_output=True, timeout=10)
        self.assertEqual(bad.returncode, 1)
        self.assertEqual(bad.stdout, b"")
        self.assertIn(b"not a JSON object", bad.stderr)
        self.assertIn(b"Usage dialog object itself", bad.stderr)

    def test_interrupted_input_is_distinct_from_unconfirmed_labels(self):
        whole = json.dumps(dict(labels(), extra="PRIVATE")).encode()
        for payload, message in (
            (b"", b"empty or cut short"),
            (whole[:-1], b"empty or cut short"),
            (b'{"timezone": "\xc3', b"empty or cut short"),
            (whole[:whole.index(b"This week") + 4], b"empty or cut short"),
            (whole[:whole.index(b",") + 1], b"empty or cut short"),
            (b'{"timezone": "\\u00', b"empty or cut short"),
            (b'{"timezone": "\\u0041', b"empty or cut short"),
            (b'{"timezone": tru', b"empty or cut short"),
            (b'{"timezone": fals', b"empty or cut short"),
            (b'{"timezone": nul', b"empty or cut short"),
            (whole.replace(b"New_York", b"New_York\xff"), b"not valid UTF-8"),
            (b"PRIVATE", b"not valid JSON"),
            (b'{"timezone": "\\u00"}', b"not valid JSON"),
            (b'{"timezone": tru}', b"not valid JSON"),
            (whole + b"\n" + whole, b"extra data. Pipe one Usage dialog object per run."),
            (whole[:-1] + b",}", b"not valid JSON"),
            (whole, b"Could not confirm"),
        ):
            with self.subTest(payload=payload):
                bad = subprocess.run([sys.executable, "-I", "-S", "-O", SCRIPT],
                                     input=payload, capture_output=True, timeout=10)
                self.assertEqual(bad.returncode, 1)
                self.assertEqual(bad.stdout, b"")
                self.assertIn(message, bad.stderr)
                self.assertNotIn(b"PRIVATE", bad.stderr)

    def test_utf16_and_utf32_input_say_to_use_utf8(self):
        for encoding in ("utf-16", "utf-16-le", "utf-32"):
            payload = json.dumps(current()).encode(encoding)
            bad = subprocess.run([sys.executable, "-I", "-S", "-O", SCRIPT],
                                 input=payload, capture_output=True, timeout=10)
            self.assertEqual(bad.returncode, 1)
            self.assertEqual(bad.stdout, b"")
            self.assertIn(b"not valid UTF-8", bad.stderr)
            self.assertNotIn(b"Could not confirm", bad.stderr)

    def test_unconfirmed_labels_say_what_to_do_next(self):
        payload = json.dumps(dict(labels(), extra="PRIVATE")).encode()
        bad = subprocess.run([sys.executable, "-I", "-S", "-O", SCRIPT],
                             input=payload, capture_output=True, timeout=10)
        self.assertEqual(bad.returncode, 1)
        self.assertEqual(bad.stdout, b"")
        self.assertIn(b"Could not confirm Claude offer labels.", bad.stderr)
        self.assertIn(b"Usage dialog", bad.stderr)
        self.assertNotIn(b"PRIVATE", bad.stderr)

    def test_passed_offer_date_says_to_read_the_dialog_again(self):
        past = datetime.datetime.now(ZoneInfo("America/New_York")) - datetime.timedelta(days=3)
        hour = past.hour % 12 or 12
        panel = labels()
        panel.update(weekly_reset=f"{past:%b} {past.day}, {hour}:{past:%M} {past:%p} {past:%Z}",
                     claim_by="", boost_until="")
        bad = subprocess.run([sys.executable, "-I", "-S", "-O", SCRIPT],
                             input=json.dumps(panel).encode(), capture_output=True, timeout=10)
        self.assertEqual(bad.returncode, 1)
        self.assertEqual(bad.stdout, b"")
        self.assertIn(b"not within the next 100 days", bad.stderr)
        self.assertIn(b"Read the Usage dialog again", bad.stderr)
        self.assertNotIn(b"Could not confirm", bad.stderr)

    def test_invalid_offer_date_reports_format_error(self):
        for bad_label in ("Feb 30, 1:00 PM EST", "Dec 25, 2:59 AM EDT"):
            panel = labels()
            panel.update(weekly_reset=bad_label, claim_by="", boost_until="")
            with self.subTest(label=bad_label):
                bad = subprocess.run([sys.executable, "-I", "-S", "-O", SCRIPT],
                                     input=json.dumps(panel).encode(), capture_output=True, timeout=10)
                self.assertEqual(bad.returncode, 1)
                self.assertEqual(bad.stdout, b"")
                self.assertIn(b"Could not confirm Claude offer labels.", bad.stderr)
                self.assertNotIn(b"not within the next 100 days", bad.stderr)

    def test_clock_change_in_a_later_year_does_not_reject_a_distant_date(self):
        utc = datetime.timezone.utc
        now = int(datetime.datetime(2025, 1, 1, 19, 0, tzinfo=utc).timestamp())
        with self.assertRaises(ValueError) as exc:
            D["end_time"]("Nov 1, 1:15 AM EDT", ZoneInfo("America/New_York"), now)
        self.assertEqual(exc.exception.args, ("date not within 100 days",))

    def test_ambiguous_clock_change_date_is_not_reported_as_out_of_range(self):
        with self.assertRaises(ValueError) as exc:
            D["end_time"]("Nov 1, 1:15 AM EDT", ZoneInfo("America/New_York"), START - 70*86400)
        self.assertNotEqual(exc.exception.args, ("date not within 100 days",))

    def test_passed_leap_day_offer_date_is_reported_as_out_of_range(self):
        utc = datetime.timezone.utc
        now = int(datetime.datetime(2028, 3, 5, 19, 0, tzinfo=utc).timestamp())
        with self.assertRaises(ValueError) as exc:
            D["end_time"]("Feb 29, 2:59 AM EST", ZoneInfo("America/New_York"), now)
        self.assertEqual(exc.exception.args, ("date not within 100 days",))

    def test_distant_leap_day_offer_date_is_reported_as_out_of_range(self):
        utc = datetime.timezone.utc
        now = int(datetime.datetime(2027, 6, 1, 19, 0, tzinfo=utc).timestamp())
        with self.assertRaises(ValueError) as exc:
            D["end_time"]("Feb 29, 2:59 AM EST", ZoneInfo("America/New_York"), now)
        self.assertEqual(exc.exception.args, ("date not within 100 days",))

    def test_leap_day_in_two_common_years_is_reported_as_out_of_range(self):
        with self.assertRaises(ValueError) as exc:
            D["end_time"]("Feb 29, 2:59 AM EST", ZoneInfo("America/New_York"), START)
        self.assertEqual(exc.exception.args, ("date not within 100 days",))

    def test_unexpected_arguments_say_to_pipe_json_to_stdin(self):
        bad = subprocess.run([sys.executable, "-I", "-S", "-O", SCRIPT, "PRIVATE.json"],
                             input=json.dumps(labels()).encode(), capture_output=True, timeout=10)
        self.assertEqual(bad.returncode, 1)
        self.assertEqual(bad.stdout, b"")
        self.assertIn(b"standard input", bad.stderr)
        self.assertIn(b"takes no arguments", bad.stderr)
        self.assertNotIn(b"PRIVATE", bad.stderr)

    def test_interactive_stdin_says_to_pipe_json_to_stdin(self):
        setup = (
            "import io, runpy, sys\n"
            "class Stdin:\n"
            "    buffer = io.BytesIO()\n"
            "    def isatty(self):\n"
            "        return True\n"
            "sys.stdin = Stdin()\n"
            "runpy.run_path(sys.argv.pop(), run_name='__main__')\n"
        )
        bad = subprocess.run([sys.executable, "-I", "-S", "-c", setup, str(SCRIPT)],
                             capture_output=True, timeout=10)
        self.assertEqual(bad.returncode, 1)
        self.assertEqual(bad.stdout, b"")
        self.assertIn(b"standard input", bad.stderr)
        self.assertIn(b"Pipe the Usage dialog labels to stdin", bad.stderr)

    def test_repeated_runs_compile_the_dashboard_once(self):
        program = (
            "import runpy, sys\n"
            "sys.pycache_prefix, script = sys.argv[1:]\n"
            "del sys.argv[1:]\n"
            "sys.addaudithook(lambda event, args: event == 'compile' and "
            "str(args[1]).endswith('dashboard.py') and sys.stderr.write('compiled\\n'))\n"
            "runpy.run_path(script, run_name='__main__')\n")
        compiles = 0
        with tempfile.TemporaryDirectory() as cache:
            for _ in range(10):
                run = subprocess.run([sys.executable, "-I", "-S", "-c", program, cache, str(SCRIPT)],
                                     input=json.dumps(current()).encode(), capture_output=True, timeout=60)
                self.assertEqual(run.returncode, 0, run.stderr)
                self.assertEqual(json.loads(run.stdout)["remaining_bps"], 3000)
                compiles += run.stderr.count(b"compiled")
        self.assertEqual(compiles, 1)

    def test_unreadable_input_says_standard_input_could_not_be_read(self):
        plain = [sys.executable, "-I", "-S", "-O", SCRIPT]
        closed = [sys.executable, "-I", "-S", "-c",
                  "import runpy, sys; sys.stdin = None; runpy.run_path(sys.argv.pop(), run_name='__main__')",
                  str(SCRIPT)]
        closed_stream = [sys.executable, "-I", "-S", "-c",
                         "import runpy, sys; sys.stdin.close(); "
                         "runpy.run_path(sys.argv.pop(), run_name='__main__')",
                         str(SCRIPT)]
        write_only = os.open(os.devnull, os.O_WRONLY)
        read_fd, write_fd = os.pipe()
        try:
            cases = [("write only", plain, write_only), ("closed", closed, subprocess.DEVNULL),
                     ("closed stream", closed_stream, subprocess.DEVNULL)]
            if hasattr(os, "set_blocking"):
                os.set_blocking(read_fd, False)  # Nothing has arrived and the writer is still open.
                cases.append(("non-blocking", plain, read_fd))
                pending, writer = os.pipe()
                self.addCleanup(os.close, pending)
                self.addCleanup(os.close, writer)
                os.set_blocking(pending, False)
                os.write(writer, json.dumps(current()).encode())  # More bytes may follow.
                cases.append(("non-blocking after one object", plain, pending))
            for name, command, stdin in cases:
                with self.subTest(stdin=name):
                    bad = subprocess.run(command, stdin=stdin, capture_output=True, timeout=10)
                    self.assertEqual(bad.returncode, 1)
                    self.assertEqual(bad.stdout, b"")
                    self.assertIn(b"could not be read from standard input", bad.stderr)
                    self.assertNotIn(b"Could not confirm", bad.stderr)
        finally:
            for fd in (write_only, read_fd, write_fd):
                os.close(fd)

    def test_duplicate_json_keys_are_rejected(self):
        body = json.dumps(current())
        payload = ('{"timezone":"PRIVATE",' + body[1:]).encode()
        bad = subprocess.run([sys.executable, "-I", "-S", "-O", SCRIPT],
                             input=payload, capture_output=True, timeout=10)
        self.assertEqual(bad.returncode, 1)
        self.assertEqual(bad.stdout, b"")
        self.assertIn(b"Could not confirm Claude offer labels.", bad.stderr)
        self.assertNotIn(b"PRIVATE", bad.stderr)

    def test_repeated_parses_reuse_resolved_weekly_meter_resets(self):
        calls = 0
        original = D["METER"]["next_reset"]

        def counted(*args, **kwargs):
            nonlocal calls
            calls += 1
            return original(*args, **kwargs)

        D["METER"]["next_reset"] = counted
        self.addCleanup(D["METER"].__setitem__, "next_reset", original)
        reset_times = D.get("_NEXT_RESETS")
        if reset_times is not None:
            reset_times.clear()
        panel = labels()
        first = D["parse"](panel, START)
        for step in range(1, 20):
            self.assertEqual(D["parse"](panel, START + step * 60)["reset_at"],
                             first["reset_at"])
        self.assertEqual(calls, 1)

    def test_clock_moving_backward_recomputes_cached_deadlines_and_resets(self):
        calls = {"end": 0, "reset": 0}
        parse_globals = D["parse"].__globals__
        original_end = parse_globals["_end_time"]
        original_reset = D["METER"]["next_reset"]

        def counted_end(*args, **kwargs):
            calls["end"] += 1
            return original_end(*args, **kwargs)

        def counted_reset(*args, **kwargs):
            calls["reset"] += 1
            return original_reset(*args, **kwargs)

        parse_globals["_end_time"] = counted_end
        D["METER"]["next_reset"] = counted_reset
        self.addCleanup(parse_globals.__setitem__, "_end_time", original_end)
        self.addCleanup(D["METER"].__setitem__, "next_reset", original_reset)
        parse_globals["_END_TIMES"].clear()
        parse_globals["_NEXT_RESETS"].clear()
        zone = ZoneInfo("America/New_York")
        label = "Dec 25, 2:59 AM EST"
        end = D["end_time"](label, zone, START)
        panel = dict(labels(), weekly_reset="", boost_until="", claim_by="")
        first = D["parse"](panel, START)["reset_at"]
        self.assertEqual(D["end_time"](label, zone, START + 60), end)
        self.assertEqual(D["parse"](panel, START + 60)["reset_at"], first)
        self.assertEqual(D["end_time"](label, zone, START + 30), end)
        self.assertEqual(D["parse"](panel, START + 30)["reset_at"], first)
        self.assertEqual(calls, {"end": 2, "reset": 2})

    def test_repeated_parses_reuse_normalized_duet_windows(self):
        calls = 0
        original = D["METER"]["normalize"]

        def counted(*args, **kwargs):
            nonlocal calls
            calls += 1
            return original(*args, **kwargs)

        D["METER"]["normalize"] = counted
        self.addCleanup(D["METER"].__setitem__, "normalize", original)
        duet_windows = D.get("_DUET_WINDOWS")
        if duet_windows is not None:
            duet_windows.clear()
        panel = labels()
        first = D["parse"](panel, START)
        for step in range(1, 20):
            self.assertEqual(D["parse"](panel, START + step * 60)["duet"],
                             first["duet"])
        self.assertEqual(calls, 1)
        self.assertEqual(D["parse"](panel, START + 60)["duet"], first["duet"])
        self.assertEqual(calls, 2)


if __name__ == "__main__":
    unittest.main()
