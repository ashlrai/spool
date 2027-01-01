"""Inspect saved Colab v1beta getSubscription and runtimespecs.list responses."""

import sys

if not globals().get("READY"):
    from pathlib import Path
    import runpy

    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((k, _runtime[k]) for k in ("canonical", "decode_object", "read_upto"))


LIMIT = 64 * 1024
TIERS = ("SUBSCRIPTION_TIER_FREE", "SUBSCRIPTION_TIER_PRO", "SUBSCRIPTION_TIER_PRO_PLUS")
# REST has an open string here. Keep only CLI and Colab release note labels.
ACCELERATORS = {
    "VARIANT_CPU": ("NONE",),
    "VARIANT_GPU": ("T4", "L4", "G4", "A100", "H100"),
    "VARIANT_TPU": ("V5E1", "V6E1", "v5e-1", "v6e-1"),
}


def invalid(_=None):
    raise ValueError("invalid Colab metadata")


def tier(body):
    if (not isinstance(body, dict) or body.keys() != {"name", "tier"}
            or body["name"] != "subscription"):
        invalid()
    if body["tier"] == "SUBSCRIPTION_TIER_UNSPECIFIED":
        return None
    if body["tier"] not in TIERS:
        invalid()
    return body["tier"]


def spec_key(key):
    if not isinstance(key, dict) or key.keys() != {"variant", "accelerator", "shape"}:
        invalid()
    variant, accelerator, shape = key["variant"], key["accelerator"], key["shape"]
    if (not isinstance(variant, str) or accelerator not in ACCELERATORS.get(variant, ())
            or shape not in ("SHAPE_STANDARD", "SHAPE_HIGHMEM")):
        invalid()
    return variant, accelerator, shape


def specs(body):
    if (not isinstance(body, dict) or body.keys() != {"runtimeSpecs"}
            or not isinstance(body["runtimeSpecs"], list)):
        invalid()
    rows = {}
    for row in body["runtimeSpecs"]:
        if not isinstance(row, dict) or not row.keys() <= {"key", "eligible"}:
            invalid()
        key = row.get("key")
        identity = spec_key(key)
        if identity in rows or ("eligible" in row and type(row["eligible"]) is not bool):
            invalid()
        rows[identity] = dict(key, eligible=row.get("eligible"))
    return [rows[k] for k in sorted(rows)]


def inventory(raw):
    data = decode_object(raw, LIMIT, invalid, catch=True, parse_int=invalid, parse_float=invalid)
    if "runtimeSpecs" in data:
        data = {"specs": data}
    elif "name" in data:
        data = {"subscription": data}
    elif "specs" not in data or not data.keys() <= {
        "subscription", "specs", "requested_accelerator", "observed_accelerator", "assigned_runtime_spec"
    }:
        invalid()
    requested = data.get("requested_accelerator")
    # Requested labels may come from the case-insensitive Colab CLI flags.
    # Do not change reported observations or REST runtime-spec identities.
    if isinstance(requested, str) and requested.isascii():
        normalized = requested.upper()
        if normalized in ACCELERATORS["VARIANT_GPU"] + ("V5E1", "V6E1"):
            requested = normalized
    observed = data.get("observed_accelerator")
    for label in (requested, observed):
        if label is not None and not any(label in names for names in ACCELERATORS.values()):
            invalid()
    assignment = {}
    if "assigned_runtime_spec" in data:
        key = data["assigned_runtime_spec"]
        spec_key(key)
        assignment = {"assigned_runtime_spec": key, "assignment_source": "operator_report"}
    return {
        "version": 1, "kind": "compute", "resource_type": "metered_notebook",
        "provider": "google", "product": "colab",
        "source": "unverified_import", "freshness": "unknown",
        "subscription_tier": tier(data["subscription"]) if "subscription" in data else None,
        "runtime_specs": specs(data["specs"]) if "specs" in data else None,
        "requested_accelerator": requested,
        "observed_accelerator": observed,
        "observation_source": "operator_report" if observed else None,
        "compute_unit_balance": None, "runtime_available": None, "runtime_allocated": None,
        **assignment,
    }


if __name__ == "__main__":
    try:
        sys.stdout.buffer.write(canonical(inventory(read_upto(sys.stdin.buffer, LIMIT))) + b"\n")
    except (OSError, ValueError):
        sys.exit("Invalid Colab metadata")
