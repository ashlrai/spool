import copy
import json
import unittest
from adoption_cohort import aggregate, InvalidReceipt


def receipt(installed=100, verified=25, observed="2027-01-09"):
    return {"version": 1, "kind": "voluntary_installation_cohort",
            "consent": "declared_opt_in_before_milestones",
            "cohorts": [{"cohort_start": "2027-01-01", "cohort_end": "2027-01-02",
                         "observed_on": observed, "followup_days": 7,
                         "events": [{"name": "consented_installations", "count": installed},
                                    {"name": "first_verified_within_7d", "count": verified}]}]}


def run(row):
    return aggregate(json.dumps(row).encode())["cohorts"][0]


class Cohort(unittest.TestCase):
    def test_same_cohort_only(self):
        row = run(receipt())
        self.assertEqual((row["status"], row["within_cohort_verified_percent"]), ("reported", "25.00"))

    def test_rounding(self):
        self.assertEqual(run(receipt(37, 10))["within_cohort_verified_percent"], "27.03")

    def test_zero_not_missing(self):
        self.assertEqual(run(receipt(100, 0))["within_cohort_verified_percent"], "0.00")
        self.assertIsNone(run(receipt(100, None))["within_cohort_verified_percent"])
        self.assertEqual(run(receipt(0, 0))["status"], "empty_cohort")
        self.assertEqual(run(receipt(None, None))["status"], "unavailable")
        row = receipt()
        row["cohorts"][0]["events"].pop()
        self.assertEqual(run(row)["status"], "unavailable")

    def test_small_cohort_and_complement(self):
        for installed, verified in [(9, 3), (100, 1), (100, 99)]:
            result = run(receipt(installed, verified))
            self.assertEqual(result["status"], "suppressed")
            self.assertIsNone(result["first_verified_within_7d"])
            self.assertIsNone(result["within_cohort_verified_percent"])
        self.assertIsNone(run(receipt(9, 3))["consented_installations"])

    def test_immature(self):
        with self.assertRaisesRegex(InvalidReceipt, "immature"):
            run(receipt(observed="2027-01-08"))

    def test_unreconciled(self):
        for a, b in [(None, 0), (2, 3), (0, 1), (2, True), (True, 0), (-1, 0), (100, 2.5), ("10", 1)]:
            with self.subTest(a=a, b=b), self.assertRaises(InvalidReceipt):
                run(receipt(a, b))

    def test_duplicate_events(self):
        row = receipt()
        events = row["cohorts"][0]["events"]
        events[1] = copy.deepcopy(events[0])
        with self.assertRaisesRegex(InvalidReceipt, "duplicate milestone"):
            run(row)

    def test_overlapping_cohorts(self):
        row = receipt()
        row["cohorts"] += copy.deepcopy(row["cohorts"])
        with self.assertRaisesRegex(InvalidReceipt, "overlapping"):
            run(row)

    def test_disjoint_cohorts_no_cross_ratio(self):
        row = receipt()
        other = copy.deepcopy(row["cohorts"][0])
        other.update(cohort_start="2027-01-02", cohort_end="2027-01-03", observed_on="2027-01-10")
        row["cohorts"].insert(0, other)
        output = aggregate(json.dumps(row).encode())
        self.assertEqual(len(output["cohorts"]), 2)
        self.assertNotIn("all_cohorts_ratio", output)

    def test_unknown_fields_and_private_payloads_not_echoed(self):
        for key in ("email", "installation_id", "agent_id", "job", "ip", "host", "token", "path"):
            row = receipt()
            row["cohorts"][0]["events"][0][key] = "PRIVATE_SENTINEL"
            with self.assertRaises(InvalidReceipt) as error:
                run(row)
            self.assertNotIn("PRIVATE_SENTINEL", str(error.exception))
        row = receipt()
        row["cohorts"][0]["events"][0]["name"] = "PRIVATE_SENTINEL"
        with self.assertRaisesRegex(InvalidReceipt, "unexpected milestone"):
            run(row)

    def test_bad_consent_shape_dates_and_domain(self):
        for key, value in [("kind", "github_requests"), ("consent", "not_opted_in"), ("version", True)]:
            row = receipt()
            row[key] = value
            with self.assertRaises(InvalidReceipt):
                run(row)
        for key, value in [("cohort_start", "2027-01-01T00:00:00Z"), ("cohort_end", "2027-02-31"),
                           ("cohort_end", "2027-01-01"), ("followup_days", True), ("followup_days", 30)]:
            row = receipt()
            row["cohorts"][0][key] = value
            with self.assertRaises(InvalidReceipt):
                run(row)

    def test_duplicate_json_and_invalid_constant(self):
        for value in [b'{"version": 1,"version": 2}', b'{"version":NaN}', b'not json', bytes([255]), b" " * 32769]:
            with self.assertRaises(InvalidReceipt):
                aggregate(value)


if __name__ == "__main__":
    unittest.main()
