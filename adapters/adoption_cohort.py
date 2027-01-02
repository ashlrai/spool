"""Review-only aggregate receipt contract. No I/O, identities, or collection."""
from datetime import date
from decimal import Decimal, ROUND_HALF_UP
import json
import re

MAX_BYTES = 32 * 1024
MIN_COHORT = 10
FOLLOWUP_DAYS = 7
EVENTS = {"consented_installations", "first_verified_within_7d"}


class InvalidReceipt(ValueError):
    pass


def check(ok, reason):
    if not ok:
        raise InvalidReceipt(reason)


def exact(value, fields):
    check(type(value) is dict and set(value) == set(fields), "unexpected fields")


def unique(pairs):
    result = dict(pairs)
    check(len(result) == len(pairs), "duplicate JSON field")
    return result


def reject_constant(_):
    raise InvalidReceipt("invalid number")


def day(value):
    check(type(value) is str and re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", value), "invalid UTC day")
    try:
        return date.fromisoformat(value)
    except ValueError:
        raise InvalidReceipt("invalid UTC day") from None


def count(value):
    check(value is None or type(value) is int and 0 <= value <= 1_000_000_000,
          "invalid aggregate count")
    return value


def first_cohort(row):
    exact(row, {"cohort_start", "cohort_end", "observed_on", "followup_days", "events"})
    start, end, observed = map(day, (row["cohort_start"], row["cohort_end"], row["observed_on"]))
    check(start < end and (end-start).days <= 31, "invalid cohort window")
    check(type(row["followup_days"]) is int and row["followup_days"] == FOLLOWUP_DAYS,
          "unsupported followup window")
    check((observed-end).days >= FOLLOWUP_DAYS, "immature cohort")
    check(type(row["events"]) is list and len(row["events"]) <= len(EVENTS), "invalid milestone list")
    counts = {}
    for event in row["events"]:
        exact(event, {"name", "count"})
        name = event["name"]
        check(type(name) is str and name in EVENTS, "unexpected milestone")
        check(name not in counts, "duplicate milestone")
        counts[name] = count(event["count"])
    installed = counts.get("consented_installations")
    verified = counts.get("first_verified_within_7d")
    check(verified is None or installed is not None and verified <= installed, "milestones do not reconcile")
    result = {
        "cohort_start": start.isoformat(), "cohort_end_exclusive": end.isoformat(),
        "observed_on": observed.isoformat(), "followup_days": FOLLOWUP_DAYS,
        "consented_installations": installed, "first_verified_within_7d": verified,
        "within_cohort_verified_percent": None,
    }
    if installed is None:
        result.update(status="unavailable")
    elif 0 < installed < MIN_COHORT:
        result.update(status="suppressed", consented_installations=None, first_verified_within_7d=None)
    elif verified is None:
        result.update(status="unavailable")
    elif installed == 0:
        result.update(status="empty_cohort")  # known zero is not an absent observation
    elif 0 < verified < MIN_COHORT or 0 < installed-verified < MIN_COHORT:
        result.update(status="suppressed", first_verified_within_7d=None)
    else:
        # Percentage is emitted only within the declared same mature cohort.
        result["within_cohort_verified_percent"] = str(
            (Decimal(verified) * 100 / Decimal(installed)).quantize(Decimal("0.01"), rounding=ROUND_HALF_UP)
        )
        result.update(status="reported")
    return start, end, result


def aggregate(payload):
    """Accept bytes only. Return sanitized aggregate-only results, never raw input."""
    check(type(payload) is bytes and len(payload) <= MAX_BYTES, "invalid receipt size")
    try:
        receipt = json.loads(payload.decode("utf-8"), object_pairs_hook=unique,
                             parse_constant=reject_constant)
    except (UnicodeError, json.JSONDecodeError, RecursionError, ValueError) as error:
        if isinstance(error, InvalidReceipt):
            raise
        raise InvalidReceipt("invalid JSON receipt") from None
    exact(receipt, {"version", "kind", "consent", "cohorts"})
    check(type(receipt["version"]) is int and receipt["version"] == 1, "unsupported receipt version")
    check(receipt["kind"] == "voluntary_installation_cohort", "unexpected receipt kind")
    check(receipt["consent"] == "declared_opt_in_before_milestones", "missing consent declaration")
    check(type(receipt["cohorts"]) is list and 1 <= len(receipt["cohorts"]) <= 64, "invalid cohort list")
    rows = sorted((first_cohort(row) for row in receipt["cohorts"]), key=lambda row: row[0])
    check(all(old[1] <= new[0] for old, new in zip(rows, rows[1:])), "duplicate or overlapping cohorts")
    return {"version": 1, "kind": "private_review_only",
            "meaning": "Reported aggregate installation cohorts, not people. Consent, uniqueness and milestone attribution are declared by the exporter, not authenticated here.",
            "cohorts": [row[2] for row in rows]}
