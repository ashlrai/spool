"""Synthetic checks for the offline V2 preview, with no billing or account."""
import contextlib
import io
import json
import unittest
from unittest.mock import patch

import cloud_pricing_preview as preview


def request(**changes):
    return dict({"month_days": 31, "enabled_days": 0, "worker_minutes": 0,
                 "seats": 1, "extra_budget_cents": 0}, **changes)


def plan(result, name):
    return next(p for p in result["estimates"] if p["plan"] == name)


class PreviewTests(unittest.TestCase):
    def test_inactive_offer_and_local(self):
        result = preview.quote(request(byo_minutes=50000))
        self.assertEqual(result["offer"]["version"], 2)
        self.assertEqual(result["offer"]["status"], "preview")
        self.assertEqual(result["offer"]["qualification"], "capacity_and_billing_pending")
        self.assertFalse(result["offer"]["active"])
        self.assertFalse(result["authorization"])
        self.assertTrue(result["estimate"])
        self.assertFalse(result["offer"]["taxes_and_fees_included"])
        self.assertFalse(result["offer"]["model_quota_included"])
        self.assertEqual(plan(result, "local")["total_cents"], 0)
        self.assertEqual(result["byo_charge_cents"], 0)
        self.assertFalse(plan(preview.quote(request(enabled_days=1)), "local")["fits"])

    def test_calendar_day_and_no_subscription_surcharge(self):
        for month in (28, 29, 30, 31):
            for days in (0, month):
                with self.subTest(month=month, days=days):
                    result = preview.quote(request(month_days=month, enabled_days=days))
                    self.assertEqual(plan(result, "payg")["total_cents"], 50 * days)
                    self.assertEqual(plan(result, "pro")["total_cents"], 2900)
                    self.assertEqual(plan(result, "team")["total_cents"], 7800)

    def test_worker_boundaries(self):
        for minutes, pro, team in ((999, 2900, 7800), (1000, 2900, 7800),
                                    (1001, 2902, 7800), (3999, 8898, 7800),
                                    (4000, 8900, 7800), (4001, 8902, 7802)):
            with self.subTest(minutes=minutes):
                result = preview.quote(request(enabled_days=1, worker_minutes=minutes))
                self.assertEqual(plan(result, "pro")["total_cents"], pro)
                self.assertEqual(plan(result, "team")["total_cents"], team)

    def test_minimum_and_pooled_seats(self):
        for seats, minutes, expected in ((1, 4000, 7800), (2, 4000, 7800),
                                         (3, 6000, 11700), (3, 6001, 11702)):
            with self.subTest(seats=seats, minutes=minutes):
                result = preview.quote(request(enabled_days=31, seats=seats, worker_minutes=minutes))
                self.assertEqual(plan(result, "team")["billed_seats"], max(2, seats))
                self.assertEqual(plan(result, "team")["included_worker_minutes"], max(2, seats) * 2000)
                self.assertEqual(plan(result, "team")["total_cents"], expected)
                self.assertEqual(plan(result, "payg")["fits"], seats == 1)
                self.assertEqual(plan(result, "pro")["fits"], seats == 1)

    def test_byo_invariant(self):
        original = preview.quote(request(enabled_days=1, worker_minutes=1000))
        with_byo = preview.quote(request(enabled_days=1, worker_minutes=1000, byo_minutes=100000))
        self.assertEqual(original["estimates"], with_byo["estimates"])
        self.assertEqual(with_byo["byo_charge_cents"], 0)

    def test_budget_and_rounding(self):
        original = request(enabled_days=1, worker_minutes=1)
        for cap, affordable in ((0, False), (52, False), (53, True)):
            result = preview.quote(dict(original, extra_budget_cents=cap))
            paid = plan(result, "payg")
            self.assertEqual(paid["total_cents"], 53)
            self.assertEqual(paid["within_extra_budget"], affordable)
        for name, minutes in (("pro", 1000), ("team", 4000)):
            with self.subTest(plan=name):
                included = preview.quote(request(enabled_days=1, worker_minutes=minutes))
                over = preview.quote(request(enabled_days=1, worker_minutes=minutes + 1))
                self.assertTrue(plan(included, name)["within_extra_budget"])
                self.assertFalse(plan(over, name)["within_extra_budget"])
                self.assertFalse(over["authorization"])

    def test_bad_inputs(self):
        for changes in ({"month_days": 27}, {"enabled_days": 32}, {"seats": 0},
                        {"worker_minutes": 1}, {"worker_minutes": -1}, {"worker_minutes": 0.1},
                        {"extra_budget_cents": -1}, {"byo_minutes": True}, {"seats": 10**9 + 1},
                        {"unknown": 0}):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                preview.quote(request(**changes))

    def test_cli_estimate_and_invalid(self):
        for payload, expected_exit in ((json.dumps(request(enabled_days=2, worker_minutes=100)), 0),
                                       ('{"seats":1,"seats":2}', 2), ('null', 2)):
            stdout, stderr = io.StringIO(), io.StringIO()
            with patch("sys.stdin", io.StringIO(payload)), contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
                self.assertEqual(preview.main(), expected_exit)
            if not expected_exit:
                self.assertEqual(plan(json.loads(stdout.getvalue()), "payg")["total_cents"], 350)
                self.assertEqual(stderr.getvalue(), "")
            else:
                self.assertEqual(stdout.getvalue(), "")
                self.assertIn("Cannot estimate", stderr.getvalue())


if __name__ == "__main__":
    unittest.main()
