"""Exercise the standby command with a simulated clock and no running coordinators."""

from decimal import Decimal
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("standby_heartbeat.py")


def beat(seq, at, host="a", epoch=7):
    return dict(host=host, epoch=epoch, seq=seq, at=at)


def request(*beats, now=100):
    return dict(now=now, primary="a", standby="b", epoch=7, heartbeats=beats)


class StandbyHeartbeatTests(unittest.TestCase):
    def invoke(self, raw):
        with tempfile.TemporaryDirectory() as folder:
            return subprocess.run(
                [sys.executable, "-I", "-S", "-B", SCRIPT], cwd=folder,
                input=raw, capture_output=True, timeout=10,
            )

    def report(self, *beats, now=100):
        result = self.invoke(json.dumps(request(*beats, now=now)).encode())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_silence_becomes_suspect_at_ten_seconds_and_offline_at_twenty(self):
        for now, status in [(0, "healthy"), (9.99, "healthy"), (10, "suspect"),
                            (19.99, "suspect"), (20, "offline"), (90, "offline")]:
            with self.subTest(now=now):
                result = self.report(beat(0, 0), now=now)
                self.assertEqual(result, dict(
                    status=status, last_heartbeat_at=0, invalid=[], advisory=True,
                    recommendation=(dict(action="takeover", host="b", epoch=8)
                                    if status == "offline" else None),
                ))

    def test_fractional_seconds_do_not_round_across_a_threshold(self):
        for now, at, status in [
            (16.4, 6.4, "suspect"),
            (32.3, 12.3, "offline"),
            (20, 1e-16, "suspect"),
            (20, 1e-30, "suspect"),
        ]:
            with self.subTest(now=now, at=at):
                result = self.report(beat(1, at), now=now)
                self.assertEqual(result["status"], status)
                self.assertEqual(result["last_heartbeat_at"], at)
                if status == "suspect":
                    self.assertIsNone(result["recommendation"])

    def test_report_keeps_the_timestamp_used_for_the_decision(self):
        raw = (b'{"now":2000000020,"primary":"a","standby":"b","epoch":7,'
               b'"heartbeats":[{"host":"a","epoch":7,"seq":1,"at":2000000000.000000001}]}')
        result = self.invoke(raw)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout, parse_float=Decimal)
        self.assertEqual(report["last_heartbeat_at"], Decimal("2000000000.000000001"))
        self.assertEqual(report["status"], "suspect")
        self.assertIsNone(report["recommendation"])

    def test_replays_and_other_coordinators_cannot_hide_an_outage(self):
        result = self.report(beat(4, 80), beat(4, 99), beat(3, 100),
                             beat(5, 100, host="b"), beat(6, 100, epoch=8))
        self.assertEqual(result["last_heartbeat_at"], 80)
        self.assertEqual(result["status"], "offline")

    def test_time_cannot_go_backwards_even_with_a_higher_sequence(self):
        result = self.report(beat(3, 99), beat(4, 70))
        self.assertEqual(result["last_heartbeat_at"], 99)
        self.assertEqual(result["status"], "healthy")
        self.assertIsNone(result["recommendation"])

    def test_a_fresh_heartbeat_after_a_gap_clears_suspicion(self):
        result = self.report(beat(1, 70), beat(90, 60), beat(91, 80, epoch=6),
                             beat(92, 80, host="b"), beat(99, 101), beat(2, 99.5))
        self.assertEqual(result["invalid"], [dict(index=4, reason="future")])
        self.assertEqual(result["last_heartbeat_at"], 99.5)
        self.assertEqual(result["status"], "healthy")
        self.assertIsNone(result["recommendation"])

    def test_no_evidence_never_recommends_takeover(self):
        for beats, invalid in [
            ([], []),
            ([beat(1, 10, host="b"), beat(2, 10, epoch=6)], []),
            ([beat(3, 101)], [dict(index=0, reason="future")]),
        ]:
            with self.subTest(beats=beats):
                result = self.report(*beats)
                self.assertEqual(result["status"], "unknown")
                self.assertIsNone(result["last_heartbeat_at"])
                self.assertIsNone(result["recommendation"])
                self.assertEqual(result["invalid"], invalid)

    def test_same_input_gives_the_same_advice_even_with_future_heartbeats(self):
        data = dict(request(beat(1, 20, epoch=0), beat(2, 101, epoch=0),
                            beat(3, 102, epoch=0)), standby="c", epoch=0)
        raw = json.dumps(data).encode()
        first = self.invoke(raw)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(self.invoke(raw).stdout, first.stdout)
        result = json.loads(first.stdout)
        self.assertEqual(result["recommendation"], dict(action="takeover", host="c", epoch=1))
        self.assertEqual(result["invalid"], [dict(index=1, reason="future"),
                                             dict(index=2, reason="future")])

    def test_bad_input_never_prints_a_partial_recommendation(self):
        data = request(beat(1, 20))
        duplicate = b'{"now":0,' + json.dumps(data).encode()[1:]
        for bad in [
            b"{", b"[]", b"{}", duplicate, b"\xff",
            dict(data, now=True), dict(data, now=float("nan")), dict(data, extra=float("inf")),
            dict(data, epoch=-1), dict(data, primary=" "), dict(data, standby="a"),
            dict(data, standby="a "), request(beat(1, 20, host="")),
            dict(data, heartbeats={}), request(beat(1, 20), None),
            request(beat(1, 20), {"host": "a"}), request(beat(False, 1)),
            request(beat(1, "0")), request(beat(1, -1)), request(beat(1, 0, epoch=7.0)),
        ]:
            with self.subTest(bad=bad):
                raw = bad if isinstance(bad, bytes) else json.dumps(bad).encode()
                result = self.invoke(raw)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, b"")
                self.assertIn(b"invalid", result.stderr.lower())
                self.assertNotIn(b"Traceback", result.stderr)


if __name__ == "__main__":
    unittest.main()
