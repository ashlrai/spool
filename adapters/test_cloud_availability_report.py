"""Measure availability through the report's stdin and stdout."""

from decimal import Decimal
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("cloud_availability_report.py")


def factory(*intervals, user="u1", factory_id="f1"):
    return dict(user_id=user, factory_id=factory_id,
                entitled=[dict(start=start, end=end) for start, end in intervals])


def writer(host, start, end, user="u1", factory_id="f1"):
    return dict(user_id=user, factory_id=factory_id, host=host, start=start, end=end)


class CloudAvailabilityReportTests(unittest.TestCase):
    def invoke(self, data):
        if not isinstance(data, bytes):
            data = json.dumps(data).encode()
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(
                [sys.executable, "-I", "-S", "-B", SCRIPT], cwd=folder,
                input=data, capture_output=True, timeout=10,
            )
            self.assertEqual(list(Path(folder).iterdir()), [])
            return result

    def report(self, start, end, factories, writers):
        result = self.invoke(dict(start=start, end=end, factories=factories, writers=writers))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)["factories"]

    def test_count_coverage_once_and_report_only_distinct_writers(self):
        rows = self.report(10, 110, [factory((0, 150))], [
            writer("standby", 40, 90), writer("laptop", 0, 60),
            writer("laptop", 30, 70), writer("standby", 50, 75),
        ])
        self.assertEqual(rows, [dict(
            user_id="u1", factory_id="f1", entitled_seconds=100,
            available_seconds=80, unavailable_seconds=20, availability_percent=80,
            outages=[dict(start=90, end=110, duration_seconds=20, over_30_seconds=False)],
            writer_overlaps=[dict(start=40, end=70, hosts=["laptop", "standby"])],
        )])

    def test_overlap_follows_host_changes_and_skips_unpaid_time(self):
        row, = self.report(10, 90, [factory((0, 35), (45, 100))], [
            writer("a", 0, 100), writer("b", 0, 60), writer("c", 60, 100),
            writer("d", 55, 65),
        ])
        self.assertEqual(row["available_seconds"], 70)
        self.assertEqual(row["availability_percent"], 100)
        self.assertEqual(row["outages"], [])
        self.assertEqual(row["writer_overlaps"], [
            dict(start=10, end=35, hosts=["a", "b"]),
            dict(start=45, end=55, hosts=["a", "b"]),
            dict(start=55, end=60, hosts=["a", "b", "d"]),
            dict(start=60, end=65, hosts=["a", "c", "d"]),
            dict(start=65, end=90, hosts=["a", "c"]),
        ])

    def test_outages_stop_at_cancellation_and_resume_at_renewal(self):
        row, = self.report(10, 190, [factory((140, 200), (25, 70), (45, 100))], [
            writer("laptop", 55, 69), writer("standby", 175, 210),
        ])
        self.assertEqual(row["entitled_seconds"], 125)
        self.assertEqual(row["available_seconds"], 29)
        self.assertEqual(row["unavailable_seconds"], 96)
        self.assertAlmostEqual(row["availability_percent"], 23.2)
        self.assertEqual(row["outages"], [
            dict(start=25, end=55, duration_seconds=30, over_30_seconds=False),
            dict(start=69, end=100, duration_seconds=31, over_30_seconds=True),
            dict(start=140, end=175, duration_seconds=35, over_30_seconds=True),
        ])

    def test_same_factory_id_does_not_share_writers_across_users(self):
        rows = self.report(0, 60, [
            factory((0, 60), user="u2"), factory((0, 60), factory_id="f2"),
            factory((0, 60)),
        ], [writer("a", 0, 60), writer("b", 30, 60, user="u2")])
        self.assertEqual([(r["user_id"], r["factory_id"], r["available_seconds"])
                          for r in rows], [("u1", "f1", 60), ("u1", "f2", 0), ("u2", "f1", 30)])
        self.assertTrue(all(not r["writer_overlaps"] for r in rows))
        self.assertEqual(rows[1]["availability_percent"], 0)

    def test_renewal_does_not_split_an_outage_just_over_30_seconds(self):
        result = self.invoke(
            b'{"start":2000000000,"end":2000000100,"writers":[],"factories":['
            b'{"user_id":"u1","factory_id":"f1","entitled":['
            b'{"start":2000000000,"end":2000000020},'
            b'{"start":2000000020,"end":2000000030.000000001}]}]}'
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        row, = json.loads(result.stdout, parse_float=Decimal)["factories"]
        self.assertEqual(row["outages"], [
            dict(start=2000000000, end=Decimal("2000000030.000000001"),
                 duration_seconds=Decimal("30.000000001"), over_30_seconds=True),
        ])

    def test_fractional_gap_is_not_rounded_down_to_the_limit(self):
        result = self.invoke(
            b'{"start":0,"end":60,"writers":[],"factories":['
            b'{"user_id":"u1","factory_id":"f1","entitled":['
            b'{"start":1,"end":31.00000000000000000000000000001}]}]}'
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        row, = json.loads(result.stdout, parse_float=Decimal)["factories"]
        self.assertTrue(row["outages"][0]["over_30_seconds"])
        self.assertEqual(row["unavailable_seconds"], Decimal("30.00000000000000000000000000001"))

    def test_other_users_timestamps_do_not_change_a_percentage(self):
        def first_row(factories):
            result = self.invoke(dict(start=0, end=60, factories=factories,
                                      writers=[writer("a", 0.25, 1.25)]))
            self.assertEqual(result.returncode, 0, result.stderr)
            return json.loads(result.stdout, parse_float=Decimal)["factories"][0]

        first = factory((0.25, 3.25))
        second = factory((1e-37, 1), user="u2")
        self.assertEqual(first_row([first]), first_row([first, second]))

    def test_no_entitled_time_has_null_availability(self):
        rows = self.report(10, 20, [factory(), factory((0, 10), (20, 30), user="u2")],
                           [writer("a", 0, 30), writer("b", 0, 30)])
        self.assertEqual(len(rows), 2)
        for row in rows:
            self.assertIsNone(row["availability_percent"])
            self.assertEqual(row["entitled_seconds"], 0)
            self.assertEqual(row["available_seconds"], 0)
            self.assertEqual(row["unavailable_seconds"], 0)
            self.assertEqual(row["outages"], [])
            self.assertEqual(row["writer_overlaps"], [])

    def test_malformed_input_exits_two_without_a_partial_report(self):
        data = dict(start=0, end=60, factories=[factory((0, 60))], writers=[])
        for bad in (
            b"{", b'"\xff"', [], {}, dict(data, start=True), dict(data, end=0),
            b'{"start":0,"start":1,"end":60,"factories":[],"writers":[]}',
            b'{"start":0,"end":60,"factories":[],"writers":[],"extra":NaN}',
            dict(data, writers={}), dict(data, factories=[None]),
            dict(data, factories=[factory(), factory()]),
            dict(data, factories=[factory(user="")]),
            dict(data, factories=[factory((20, 10))]),
            dict(data, writers=[writer("a", -1, 30)]),
            dict(data, writers=[writer("a", 0, 30, user="u2")]),
            dict(data, writers=[writer("a", 0, 10), writer(" ", 20, 30)]),
        ):
            with self.subTest(bad=bad):
                result = self.invoke(bad)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertIn(b"invalid input", result.stderr)
                self.assertNotIn(b"Traceback", result.stderr)


if __name__ == "__main__":
    unittest.main()
