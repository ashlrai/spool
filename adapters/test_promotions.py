"""Synthetic organization dashboards only. Never address a live browser or API."""

from datetime import datetime
import io
import itertools
import json
from pathlib import Path
import runpy
import struct
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch
from zoneinfo import ZoneInfo

ROOT = Path(__file__).resolve().parent
DASH = runpy.run_path(str(ROOT / "dashboard.py"))
HOST = runpy.run_path(str(ROOT / "browser/host.py"))
ZONE = ZoneInfo("America/New_York")
NOW = int(datetime(2030, 1, 10, 12, tzinfo=ZONE).timestamp())
FIRST = int(datetime(2030, 1, 15, 9, 30, tzinfo=ZONE).timestamp())
NEXT = int(datetime(2030, 2, 1, tzinfo=ZONE).timestamp())


def row(
    source,
    balance="$12.35",
    total="$30",
    expires="Jan 15, 2030, 9:30 AM EST",
    received="Jan 1, 2030",
    name="PRIVATE_GRANT",
    scope="API, Batch API",
    state="Active",
):
    if source == "anthropic":
        return [name, f"{balance} of {total}", scope, expires, received]
    return [received, state, f"{balance} / {total}", expires]


def read(source, rows, now=NOW):
    grant = "PRIVATE_GRANT" if source == "anthropic" else None
    return DASH["normalize"](source, rows, ZONE, now, ["credit=budget"], grant)


def expected(now, bps, end):
    return {
        "version": 1,
        "observed_at": now,
        "windows": {"budget": {"remaining_bps": bps, "reset_at": end}},
    }


class Promotions(unittest.TestCase):
    def test_earliest_positive_grant_is_independent_of_order_and_original_amount(self):
        for source in ("openai", "anthropic"):
            for rows in itertools.permutations(
                [
                    row(source),
                    row(source, "$13.00", "$13.00", "Feb 1, 2030"),
                    row(source, "$0", "$80", "Jan 12, 2030"),
                ]
            ):
                self.assertEqual(read(source, list(rows)), expected(NOW, 4116, FIRST))

    def test_new_table_can_advance_only_to_an_observed_positive_grant(self):
        for source in ("openai", "anthropic"):
            later = row(source, "$0.01", "$0.99", "Feb 1, 2030")
            self.assertEqual(read(source, [row(source, "$0"), later]), expected(NOW, 101, NEXT))
            self.assertEqual(read(source, [row(source), later], FIRST), expected(FIRST, 101, NEXT))
            for when in (FIRST, NEXT, NEXT + 30 * 86400):
                with self.assertRaises(ValueError):
                    read(source, [row(source)], when)
            with self.assertRaises(ValueError):
                read(source, [row(source), later], NEXT)

    def test_grant_name_and_eligible_api_scope_are_exact(self):
        valid = row("anthropic")
        wrong = [
            row("anthropic", name="PRIVATE_GRANT plus", expires="Jan 11, 2030"),
            row("anthropic", name="private_grant", expires="Jan 12, 2030"),
            row("anthropic", scope="Batch API", expires="Jan 13, 2030"),
        ]
        self.assertEqual(read("anthropic", [*wrong, valid]), expected(NOW, 4116, FIRST))
        with self.assertRaises(ValueError):
            read("anthropic", wrong)
        for scope in ("API, API", "API,", "API, , Other"):
            with self.assertRaises(ValueError):
                read("anthropic", [valid, row("anthropic", scope=scope, expires="Jan 11, 2030")])

    def test_tiny_positive_balance_is_zero_spendable_but_never_depletion_evidence(self):
        for source in ("openai", "anthropic"):
            tiny = row(source, "$0.01", "$1,000")
            self.assertEqual(read(source, [tiny]), expected(NOW, 0, FIRST))
            grant = "PRIVATE_GRANT" if source == "anthropic" else None
            with self.assertRaises(ValueError):
                DASH["normalize"](source, [tiny], ZONE, NOW, ["credit=budget"], grant, "Example team")
            with self.assertRaises(ValueError):
                read(source, [tiny, row(source, expires="Feb 1, 2030")])

    def test_status_and_receipt_dates_are_authoritative(self):
        for state in ("Inactive", "Expired"):
            other = row("openai", state=state, expires="-")
            self.assertEqual(read("openai", [other, row("openai")]), expected(NOW, 4116, FIRST))
            with self.assertRaises(ValueError):
                read("openai", [other])
        with self.assertRaises(ValueError):
            read("openai", [row("openai"), row("openai", state="Pending", expires="Feb 1, 2030")])

    def test_ambiguous_or_bad_candidates_invalidate_the_table(self):
        for source in ("openai", "anthropic"):
            valid = row(source)
            for extra in [
                valid,
                row(source, "$23", received="Jan 4, 2030"),
                row(source, expires="Jan 18, 2030", received="Jan 11, 2030"),
                row(source, expires="Feb 30, 2030"),
                row(source, expires="Jan 20, 2030, 9:30 AM PST"),
                row(source, expires="Mar 10, 2030, 2:15 AM EST"),
                row(source, expires="Nov 3, 2030, 1:15 AM EDT"),
                row(source, expires="Jan 2, 2030", received="Jan 3, 2030"),
                row(source, "$12.351", expires="Feb 1, 2030"),
                row(source, "$12.35", "$12", expires="Feb 1, 2030"),
                row(source, "$0.01", "$1,000", expires="Jan 12, 2030"),
                row(source, expires="-"),
                valid[:-1],
                ["x" * 257, *valid[1:]],
            ]:
                with self.subTest(source=source, extra=extra), self.assertRaises(ValueError):
                    read(source, [valid, extra])
            with self.assertRaises(ValueError):
                read(
                    source,
                    [
                        row(source, expires="Jan 16, 2030"),
                        row(source, expires="Jan 16, 2030, 12:00 AM EST"),
                    ],
                )

    def native(self, source, rows, **changes):
        # Install only the normalizer and a synthetic binding. Intercept the
        # observer before it can open any process or touch a real pool.
        profile = {
            "account": "PRIVATE_ORG",
            "windows": {"credit": "budget"},
            "grant": "PRIVATE_GRANT" if source == "anthropic" else None,
            **changes,
        }
        binding = {
            "profile": {"timezone": str(ZONE), "sources": {source: profile}},
            "binary": "spool",
            "pool": "fixture.json",
            "pool_sha256": "a" * 64,
        }
        message = json.dumps(
            {"version": 1, "source": source, "observed_at": NOW, "rows": rows}
        ).encode()
        stream = io.BytesIO(struct.pack("=I", len(message)) + message)
        origin = "chrome-extension://" + "a" * 32 + "/"
        serve = HOST["serve"]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "binding.json").write_text(json.dumps(binding), encoding="utf-8")
            (root / "dashboard.py").write_bytes((ROOT / "dashboard.py").read_bytes())
            with (
                patch.dict(serve.__globals__, {"ROOT": root}),
                patch.object(sys, "argv", ["host", origin, origin]),
                patch.object(sys, "stdin", SimpleNamespace(buffer=stream)),
                patch.object(time, "time", return_value=NOW),
                patch.object(
                    subprocess, "run", return_value=SimpleNamespace(returncode=0)
                ) as invoke,
            ):
                ok = serve()
        invoke.assert_called_once()
        argv = invoke.call_args.args[0]
        body = invoke.call_args.kwargs["input"]
        self.assertNotIn(b"PRIVATE", body)
        self.assertNotIn(b"$", body)
        self.assertNotIn("PRIVATE", " ".join(argv))
        return ok, argv[-1], json.loads(body)

    def test_native_message_forwards_only_allowance_and_fingerprints_or_withdraws(self):
        for source in ("anthropic", "openai"):
            valid = [row(source, expires="Feb 1, 2030"), row(source)]
            ok, mode, sample = self.native(source, valid)
            self.assertTrue(ok)
            self.assertEqual(mode, "--withdraw-on-conflict")
            proof = sample["windows"]["budget"].pop("grant")
            self.assertEqual(set(proof), {"scope_sha256", "row_sha256", "depleted"})
            self.assertEqual(proof["depleted"], [])
            self.assertEqual(sample, expected(NOW, 4116, FIRST))
            withdrawn = (
                False,
                "--unavailable",
                {"version": 1, "observed_at": NOW, "windows": ["budget"]},
            )
            for invalid in ([], None, [valid[0], valid[0]], [row(source, "$0")], valid * 17):
                self.assertEqual(self.native(source, invalid), withdrawn)
            self.assertEqual(self.native(source, valid, account=""), withdrawn)
            self.assertEqual(
                self.native(source, valid, grant=None if source == "anthropic" else "extra"),
                withdrawn,
            )

    def test_prior_zero_is_exact_scope_and_row_bound(self):
        for source in ("openai", "anthropic"):
            later = row(source, "$20", "$40", "Feb 1, 2030")

            def proof(rows, **kwargs):
                ok, _, sample = self.native(source, rows, **kwargs)
                self.assertTrue(ok)
                return sample["windows"]["budget"]["grant"]

            original = proof([row(source), later])
            empty = proof([later, row(source, "$0")])
            for k in ("scope_sha256", "row_sha256"):
                self.assertRegex(original[k], "^[0-9a-f]{64}$")
            self.assertEqual(original["scope_sha256"], empty["scope_sha256"])
            self.assertNotEqual(original["row_sha256"], empty["row_sha256"])
            self.assertEqual(empty["depleted"], [original["row_sha256"]])
            self.assertEqual(empty, proof([row(source, "$0.00", "$30.00"), later]))
            self.assertEqual(proof([later])["depleted"], [])
            for change in (dict(total="$70"), dict(received="Jan 3, 2030"),
                           dict(expires="Jan 22, 2030")):
                changed = proof([later, row(source, "$0", **change)])
                self.assertNotEqual(changed["depleted"], empty["depleted"])
            changed = proof([later, row(source, "$0")], account="OTHER_ORG")
            self.assertNotEqual(changed["scope_sha256"], empty["scope_sha256"])
            if source == "openai":
                self.assertEqual(proof([later, row(source, "$0", state="Inactive")])["depleted"], [])
            else:
                self.assertEqual(proof([later, row(source, "$0", scope="Batch API")])["depleted"], [])
            for rows in ([later, row(source, "$0"), row(source)],
                         [later, row(source, "$0"), row(source, "$0", total="$12")],
                         [later, row(source, "$0", received="Jan 17, 2030")],
                         [later, row(source, "$0", expires="unknown")]):
                self.assertFalse(self.native(source, rows)[0])


if __name__ == "__main__":
    unittest.main()
