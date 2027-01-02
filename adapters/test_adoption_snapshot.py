"""Offline fixtures for the first-party adoption receipt comparison."""
import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest

import adoption_snapshot as adoption
import public_numbers as numbers

EARLY = "2027-01-01T00:00:00Z"
LATE = "2027-01-02T00:00:00Z"
TAG = "v1.2.3"


def item(aid, count, name="apple-darwin.dmg"):
    return {"id": aid, "name": f"Spool-{TAG}-aarch64-{name}",
            "state": "uploaded", "download_count": count}


def receipt(at, assets, tag=TAG, rid=10):
    result = numbers.release_downloads([{"id": rid, "tag_name": tag,
        "draft": False, "prerelease": False, "published_at": EARLY, "assets": assets}], at)
    return {"repository": numbers.SPOOL_REPO, **result}


def aggregate(data, **extra):
    return {"repository": numbers.SPOOL_REPO, "observed_at": LATE, "data": data, **extra}


class AdoptionTests(unittest.TestCase):
    def test_compare_matched_assets_and_separate_anomalies(self):
        old = receipt(EARLY, [item(1, 4), item(2, 8), item(3, 5), item(4, 1)])
        new = receipt(LATE, [item(1, 7), item(2, 2), item(4, 2, "apple-darwin.app.zip"), item(5, 20)])
        out = adoption.compare(old, new)
        d = out["downloads"]
        self.assertEqual(d["matched_non_decreasing_counter_increase"], 3)
        self.assertEqual(d["comparable_assets"], [{"asset_id": 1, "before": 4, "after": 7, "observed_increase": 3}])
        self.assertEqual(d["reset_asset_ids"], [2])
        self.assertEqual(d["changed_identity_asset_ids"], [4])
        self.assertEqual(d["new_asset_ids"], [5])
        self.assertEqual(d["disappeared_asset_ids"], [3])
        self.assertEqual(d["earlier"]["total"], 18)
        self.assertEqual(d["later"]["total"], 31)
        self.assertIsNone(out["conversion_rate"])
        self.assertIsNone(out["onboarding"])
        self.assertIsNone(out["first_user_verified_outcome"])
        self.assertIsNone(out["paid_conversion"])

    def test_missing_comparison_is_not_zero(self):
        before = receipt(EARLY, [item(1, 2)])
        self.assertIsNone(adoption.compare(before, receipt(LATE, [item(2, 3)]))["downloads"]["matched_non_decreasing_counter_increase"])
        self.assertEqual(adoption.compare(before, receipt(LATE, [item(1, 2)]))["downloads"]["matched_non_decreasing_counter_increase"], 0)

    def test_rejects_wrong_receipts_and_invalid_counters(self):
        before = receipt(EARLY, [item(1, 2)])
        valid = receipt(LATE, [item(1, 3)])
        for bad in [dict(valid, repository="other/repo"), dict(valid, kind="other"),
                    dict(valid, observed_at=EARLY), dict(valid, total=4), dict(valid, total=True),
                    dict(valid, platforms={"macOS": {"app": 3, "cli": 0}}),
                    dict(valid, assets=valid["assets"] * 2),
                    dict(valid, assets=[dict(valid["assets"][0], download_count=True)]),
                    dict(valid, assets=[dict(valid["assets"][0], name="checksum")])]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                adoption.compare(before, bad)
        with self.assertRaises(ValueError):
            adoption.compare(valid, before)

    def test_supplied_aggregates_remain_separate_and_drop_private_extra_fields(self):
        before, after = receipt(EARLY, [item(1, 2)]), receipt(LATE, [item(1, 3)])
        repo = aggregate({"full_name": numbers.SPOOL_REPO, "stargazers_count": 100,
                          "forks_count": 8, "private_field": "not-output"})
        views = aggregate({"count": 30, "uniques": 21, "views": [{"private_field": "not-output"}]},
                          window_start=EARLY, window_end=LATE)
        clones = aggregate({"count": 9, "uniques": 4})
        out = adoption.compare(before, after, repository=repo, views=views, clones=clones)
        self.assertEqual(out["discovery"], {"observed_at": LATE, "stars": 100, "forks": 8})
        self.assertEqual(out["github_traffic"]["views"]["uniques"], 21)
        self.assertEqual(out["github_traffic"]["views"]["window_start"], EARLY)
        self.assertIsNone(out["github_traffic"]["clones"]["window_start"])
        self.assertNotIn("not-output", json.dumps(out))
        self.assertIsNone(out["conversion_rate"])
        self.assertIn("automation", out["github_traffic"]["meaning"])
        for bad in [dict(views, repository="other/repo"), aggregate({"count": 2, "uniques": 3}),
                    aggregate({"count": True, "uniques": 1}), dict(views, window_end=EARLY),
                    dict(views, observed_at=EARLY)]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                adoption.compare(before, after, views=bad)
        with self.assertRaises(ValueError):
            adoption.compare(before, after, repository=aggregate(dict(repo["data"], full_name="other/repo")))

    def test_cli_local_files(self):
        with tempfile.TemporaryDirectory() as room:
            previous, current = Path(room)/"earlier.json", Path(room)/"later.json"
            previous.write_text(json.dumps(receipt(EARLY, [item(1, 2)])))
            current.write_text(json.dumps(receipt(LATE, [item(1, 4)])))
            with contextlib.redirect_stdout(io.StringIO()) as output:
                self.assertEqual(adoption.main([str(previous), str(current)]), 0)
            self.assertEqual(json.loads(output.getvalue())["downloads"]["matched_non_decreasing_counter_increase"], 2)
            current.write_text('{"kind":"a","kind":"b"}')
            with contextlib.redirect_stderr(io.StringIO()) as errors:
                self.assertEqual(adoption.main([str(previous), str(current)]), 2)
            self.assertIn("duplicate JSON field", errors.getvalue())


if __name__ == "__main__":
    unittest.main()
