"""Synthetic Colab v1beta responses. No account, runtime or pool."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import colab_inventory as colab


PLAN = {"name": "subscription", "tier": "SUBSCRIPTION_TIER_PRO"}
GPU = {"variant": "VARIANT_GPU", "accelerator": "G4", "shape": "SHAPE_STANDARD"}
SPECS = {"runtimeSpecs": [{"key": GPU, "eligible": True}]}
REPORT = {"subscription": PLAN, "specs": SPECS,
          "requested_accelerator": "G4", "observed_accelerator": "L4"}


def read(body):
    return colab.inventory(json.dumps(body).encode())


class ColabTests(unittest.TestCase):
    def test_each_google_response_stands_alone(self):
        sub = read(PLAN)
        self.assertEqual(sub["subscription_tier"], PLAN["tier"])
        self.assertIsNone(sub["runtime_specs"])
        self.assertIsNone(read(dict(PLAN, tier="SUBSCRIPTION_TIER_UNSPECIFIED"))["subscription_tier"])
        self.assertEqual(read({"runtimeSpecs": []})["runtime_specs"], [])
        result = read(SPECS)
        self.assertEqual(result["runtime_specs"], [dict(GPU, eligible=True)])
        for field in ("subscription_tier", "requested_accelerator", "observed_accelerator",
                      "observation_source", "runtime_allocated", "runtime_available", "compute_unit_balance"):
            self.assertIsNone(result[field])

    def test_request_and_report_are_independent_of_eligibility(self):
        result = read(REPORT)
        self.assertEqual((result["kind"], result["resource_type"]), ("compute", "metered_notebook"))
        self.assertEqual(result["source"], "unverified_import")
        self.assertEqual(result["subscription_tier"], PLAN["tier"])
        self.assertEqual(result["runtime_specs"], [dict(GPU, eligible=True)])
        self.assertEqual(result["requested_accelerator"], "G4")
        self.assertEqual(result["observed_accelerator"], "L4")
        self.assertEqual(result["observation_source"], "operator_report")
        self.assertIsNone(result["runtime_allocated"])
        self.assertIsNone(result["runtime_available"])
        requested = read({"requested_accelerator": "H100", "specs": SPECS})
        self.assertIsNone(requested["observed_accelerator"])
        self.assertEqual(requested["runtime_specs"], result["runtime_specs"])

    def test_requested_cli_labels_are_case_insensitive(self):
        for label, canonical in (
            ("T4", "T4"), ("t4", "T4"), ("L4", "L4"), ("l4", "L4"),
            ("G4", "G4"), ("g4", "G4"), ("A100", "A100"), ("a100", "A100"),
            ("H100", "H100"), ("h100", "H100"),
            ("V5E1", "V5E1"), ("v5e1", "V5E1"), ("v5E1", "V5E1"), ("V5e1", "V5E1"),
            ("V6E1", "V6E1"), ("v6e1", "V6E1"), ("v6E1", "V6E1"), ("V6e1", "V6E1"),
        ):
            with self.subTest(label=label):
                assigned = dict(GPU, accelerator="T4")
                result = read(dict(REPORT, requested_accelerator=label, assigned_runtime_spec=assigned))
                self.assertEqual(result["requested_accelerator"], canonical)
                self.assertEqual(result["observed_accelerator"], "L4")
                self.assertEqual(result["assigned_runtime_spec"], assigned)
                self.assertEqual(result["runtime_specs"], [dict(GPU, eligible=True)])
                for field in ("runtime_allocated", "runtime_available", "compute_unit_balance"):
                    self.assertIsNone(result[field])
                self.assertEqual(result["source"], "unverified_import")

    def test_non_cli_labels_are_not_guessed(self):
        for label in ("g4x", "a10O", "V100", " G4", "G4 ", "none", "V5E-1", "v5e2",
                      "", [], {}, 1, True, "G４", "Ｇ4"):
            with self.subTest(label=label), self.assertRaises(ValueError):
                read(dict(REPORT, requested_accelerator=label))
        # Preserve previously accepted REST labels and absent reports.
        for label in ("NONE", "v5e-1", "v6e-1", None):
            self.assertEqual(read(dict(REPORT, requested_accelerator=label))["requested_accelerator"], label)

    def test_cli_case_does_not_relax_observations_or_spec_keys(self):
        for label in ("g4", "a100", "v5e1"):
            with self.subTest(label=label), self.assertRaises(ValueError):
                read(dict(REPORT, observed_accelerator=label))
        with self.assertRaises(ValueError):
            read(dict(REPORT, assigned_runtime_spec=dict(GPU, accelerator="g4")))
        with self.assertRaises(ValueError):
            read({"runtimeSpecs": [{"key": dict(GPU, accelerator="g4"), "eligible": True}]})

    def test_saved_assignment_is_not_requested_eligible_or_measured_hardware(self):
        assigned = dict(GPU, accelerator="T4", shape="SHAPE_HIGHMEM")
        result = read(dict(REPORT, assigned_runtime_spec=assigned))
        self.assertEqual(result["requested_accelerator"], "G4")
        self.assertEqual(result["observed_accelerator"], "L4")
        self.assertEqual(result["runtime_specs"], [dict(GPU, eligible=True)])
        self.assertEqual(result["assigned_runtime_spec"], assigned)
        self.assertEqual(result["assignment_source"], "operator_report")
        self.assertEqual(result["freshness"], "unknown")
        for field in ("runtime_allocated", "runtime_available", "compute_unit_balance"):
            self.assertIsNone(result[field])
        self.assertNotIn("assigned_runtime_spec", read(REPORT))
        self.assertNotIn("assignment_source", read(REPORT))

    def test_assignment_projection_rejects_raw_runtime_or_unrecognized_fields(self):
        for assigned in (None, {}, dict(GPU, connectionInfo={"token": "PRIVATE"}),
                         dict(GPU, eligible=True), dict(GPU, shape="PRIVATE"),
                         dict(GPU, variant="VARIANT_CPU"),
                         {"runtimeSpec": GPU, "name": "PRIVATE"}):
            with self.subTest(assigned=assigned), self.assertRaises(ValueError):
                read(dict(REPORT, assigned_runtime_spec=assigned))
        for raw in ({"name": "PRIVATE", "runtimeSpec": GPU,
                     "connectionInfo": {"token": "PRIVATE"}},
                    {"runtimes": [{"runtimeSpec": GPU, "connectionInfo": {"token": "PRIVATE"}}]}):
            with self.subTest(raw=raw), self.assertRaises(ValueError):
                read(raw)

    def test_full_spec_key_and_three_eligibility_states(self):
        cpu = dict(GPU, variant="VARIANT_CPU", accelerator="NONE")
        tpu = dict(GPU, variant="VARIANT_TPU", accelerator="V6E1")
        rows = [{"key": tpu}, {"key": cpu, "eligible": False},
                {"key": dict(cpu, shape="SHAPE_HIGHMEM"), "eligible": True}]
        specs = read({"runtimeSpecs": rows})["runtime_specs"]
        self.assertEqual(specs, read({"runtimeSpecs": rows[::-1]})["runtime_specs"])
        self.assertEqual([s["eligible"] for s in specs], [True, False, None])

    def test_supported_labels_do_not_establish_balance_or_capacity(self):
        for tier in ("SUBSCRIPTION_TIER_FREE", "SUBSCRIPTION_TIER_PRO", "SUBSCRIPTION_TIER_PRO_PLUS"):
            sub = read(dict(PLAN, tier=tier))
            self.assertEqual(sub["subscription_tier"], tier)
            self.assertIsNone(sub["compute_unit_balance"])
        for model in ("T4", "L4", "G4", "A100", "H100", "V5E1", "V6E1", "v5e-1", "v6e-1"):
            variant = "VARIANT_TPU" if model.startswith(("V", "v")) else "VARIANT_GPU"
            key = dict(GPU, variant=variant, accelerator=model)
            result = read({"runtimeSpecs": [{"key": key, "eligible": True}]})
            self.assertEqual(result["runtime_specs"], [dict(key, eligible=True)])
            self.assertIsNone(result["observed_accelerator"])
            self.assertIsNone(result["runtime_allocated"])

    def test_reject_incomplete_ambiguous_or_sensitive_inputs(self):
        for body in ({}, [], {"error": "PRIVATE"}, dict(PLAN, tier="PRIVATE"), dict(PLAN, name="PRIVATE"),
                     dict(REPORT, runtime_allocated=True), dict(REPORT, observed_accelerator="PRIVATE"),
                     dict(REPORT, requested_accelerator="PRIVATE"), dict(REPORT, subscription={}),
                     dict(SPECS, connectionInfo={"token": "PRIVATE"}), {"runtimeSpecs": None},
                     {"runtimeSpecs": SPECS["runtimeSpecs"] * 2},
                     {"runtimeSpecs": [{"key": GPU, "eligible": 1}]},
                     {"runtimeSpecs": [{"key": GPU, "eligible": "false"}]},
                     {"runtimeSpecs": [{"key": dict(GPU, shape="PRIVATE")}]},
                     {"runtimeSpecs": [{"key": dict(GPU, accelerator="PRIVATE")}]},
                     {"runtimeSpecs": [{"key": dict(GPU, variant="VARIANT_CPU")}]},
                     {"runtimeSpecs": [{"key": GPU, "connectionInfo": {}}]}):
            with self.subTest(body=body), self.assertRaises(ValueError):
                read(body)

    def test_wire_limits_and_duplicate_names(self):
        raw = json.dumps(SPECS).encode()
        self.assertEqual(colab.inventory(raw.ljust(65536)), read(SPECS))
        for bad in (raw.ljust(65537), raw + raw, b'\xff', b'[' * 4000,
                    raw.replace(b'"eligible": true', b'"eligible": false, "eligible": true')):
            with self.assertRaises(ValueError):
                colab.inventory(bad)

    def test_embedded_adapter(self):
        here = Path(__file__).resolve().parent
        source = "".join((here / f).read_text(encoding="utf-8")
                         for f in ("runtime.py", "colab_inventory.py"))
        self.check_pipe([sys.executable, "-I", "-S", "-B", "-X", "utf8", "-c", source])

    @unittest.skipUnless(os.environ.get("SPOOL_BIN"), "requires compiled Spool")
    def test_spool_without_a_pool(self):
        cmd = [str(Path(os.environ["SPOOL_BIN"]).resolve()), "integrations", "--colab-stdin", "--json"]
        self.check_pipe(cmd, [("--refresh",), ("--fleet",), ("--host", "local")])

    def check_pipe(self, cmd, conflicts=()):
        with tempfile.TemporaryDirectory() as folder, tempfile.TemporaryDirectory() as bin_folder:
            # Exercise release startup in a debug binary. Even a disabled update
            # writes an off marker if the import goes through normal upkeep.
            # A versioned Python (for example Homebrew 3.13) may not provide
            # the unversioned python3 in its executable's folder. Supply only
            # the exact interpreter under the standard name in this fixture.
            python_dir = Path(sys.executable).parent
            if os.name != "nt":
                python_dir = Path(bin_folder)
                (python_dir / "python3").symlink_to(Path(sys.executable).resolve())
            env = {"HOME": folder, "TMPDIR": folder, "PATH": str(python_dir),
                   "SPOOL_TEST_UPDATES": "1", "DISABLE_UPDATES": "1"}
            if os.name == "nt":
                env.update(SystemRoot=os.environ["SystemRoot"], USERPROFILE=folder, TEMP=folder)

            def run(raw, *args):
                return subprocess.run([*cmd, *args], cwd=folder, env=env, input=raw,
                                      capture_output=True, timeout=15)

            raw = json.dumps(REPORT).encode()
            reply = run(raw)
            self.assertEqual(reply.returncode, 0, reply.stderr)
            self.assertEqual(json.loads(reply.stdout), read(REPORT))
            requested = run(json.dumps(dict(REPORT, requested_accelerator="g4")).encode())
            self.assertEqual(requested.returncode, 0, requested.stderr)
            self.assertEqual(json.loads(requested.stdout)["requested_accelerator"], "G4")
            assigned = dict(REPORT, assigned_runtime_spec=dict(GPU, accelerator="T4"))
            projected = run(json.dumps(assigned).encode())
            self.assertEqual(projected.returncode, 0, projected.stderr)
            self.assertEqual(json.loads(projected.stdout), read(assigned))
            self.assertNotEqual(run(raw.ljust(65537)).returncode, 0)
            bad = run(b'{"connectionInfo":{"token":"PRIVATE"}}')
            self.assertNotEqual(bad.returncode, 0)
            self.assertNotIn(b"PRIVATE", bad.stdout + bad.stderr)
            bad = run(json.dumps(dict(REPORT, assigned_runtime_spec=dict(
                GPU, connectionInfo={"token": "PRIVATE"}))).encode())
            self.assertNotEqual(bad.returncode, 0)
            self.assertNotIn(b"PRIVATE", bad.stdout + bad.stderr)
            for flags in conflicts:
                self.assertNotEqual(run(raw, *flags).returncode, 0)
            self.assertEqual(list(Path(folder).iterdir()), [])
