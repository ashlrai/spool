#!/usr/bin/env python3
"""Plan one outcome fee per user, repository and original job. Send nothing.

Read one JSON object from standard input, for example

    {"now": 700000,
     "pricing": {"outcome": {"price_usd": 5, "monthly_cap": 50,
                             "revert_window_seconds": 604800}},
     "plan": {"billing": {"outcome": false}},
     "jobs": [{"id": "j1", "user_id": "u1"}],
     "ledger": [{"repository": "org/repo", "number": 7, "job_id": "j1",
                 "merged_at": 1000, "checks_passed": true, "changed_files": 2,
                 "reverted_at": null, "disputed": false}]}

Job and user IDs are integers or nonblank strings. Attempts keep the original
job_id. A case-insensitive GitHub repository name and positive PR number
identify one set of ledger facts. Repository names are returned in lower case.
checks_passed covers all required checks. changed_files is a nonnegative count.
Times are nonnegative Unix seconds, with null for no merge or revert. The
window defaults to seven days and includes its last second. Prices and caps
are nonnegative USD amounts.

Write one JSON object with shadow_usd, billable_usd and outcomes. Each outcome
has user_id, repository, job_id, number, merged_at, idempotency_key, status and
the same two amounts. The earliest qualifying merge represents the job. Ties
sort by repository then number. A dispute on any split or an open window makes
the job pending. Each user's UTC merge month admits whole fees up to the cap.
Pending and capped rows have zero amounts. The rest are billable or, with
billing off, shadow only. Keys depend only on user, repository and job.

Malformed input writes an error to stderr, exits 2 and leaves stdout empty.
"""

from collections import Counter
from datetime import datetime, timezone
from decimal import Decimal, Inexact, localcontext
import hashlib
import json
from pathlib import Path
import sys

if __package__:
    from . import outcome_credit as credit
else:
    # Isolated Python omits the script directory from the import path.
    if __name__ == "__main__":
        sys.dont_write_bytecode = True
        sys.path.insert(0, str(Path(__file__).resolve().parent))
    import outcome_credit as credit


def records(data, field):
    rows = data[field]
    if not isinstance(rows, list) or not all(isinstance(row, dict) for row in rows):
        raise ValueError(f"{field} must be a list of objects")
    return rows


def identifier(value):
    if type(value) is not int and not (isinstance(value, str) and value.strip()):
        raise ValueError("expected an integer or nonblank ID")
    return value


def job_owners(jobs):
    owners = {}
    for row in jobs:
        job, user = identifier(row["id"]), identifier(row["user_id"])
        if owners.setdefault(job, user) != user:
            raise ValueError("conflicting users for the same job")
    return owners


def candidates(ledger, owners, now, window):
    seen, first, disputes = {}, {}, set()
    for row in ledger:
        repo, number = row["repository"], row["number"]
        if not isinstance(repo, str) or not repo.strip():
            raise ValueError("expected a nonblank repository")
        repo = repo.strip().casefold()
        if type(number) is not int or number < 1:
            raise ValueError("expected a positive PR number")
        job = identifier(row["job_id"])
        if job not in owners:
            raise ValueError("unknown job_id")
        merged, reverted = row["merged_at"], row["reverted_at"]
        if merged is not None:
            credit.seconds(merged, "merged_at")
        if reverted is not None:
            credit.seconds(reverted, "reverted_at")
            if merged is None or reverted < merged:
                raise ValueError("reverted_at requires a merge at or before it")
        passed, disputed = row["checks_passed"], row["disputed"]
        if type(passed) is not bool or type(disputed) is not bool:
            raise ValueError("checks_passed and disputed must be booleans")
        changed = row["changed_files"]
        if type(changed) is not int or changed < 0:
            raise ValueError("changed_files must be a nonnegative integer")
        facts = job, merged, reverted, passed, disputed, changed
        if seen.setdefault((repo, number), facts) != facts:
            raise ValueError("conflicting ledger entries for the same pull request")

        key = owners[job], repo, job
        if disputed:
            disputes.add(key)
        if merged is None or merged > now or not passed or not changed:
            continue
        if reverted is not None and reverted <= min(now, merged + window):
            continue
        merge = merged, repo, number
        first[key] = min(first.get(key, merge), merge)
    return first, disputes


def idempotency_key(key):
    payload = json.dumps(key, separators=(",", ":")).encode()
    return "outcome:" + hashlib.sha256(payload).hexdigest()


def plan(data):
    now = credit.seconds(data["now"], "now")
    settings = data["pricing"]["outcome"]
    price = credit.amount(settings["price_usd"], "price_usd")
    cap = credit.amount(settings["monthly_cap"], "monthly_cap")
    window = credit.seconds(settings.get("revert_window_seconds", 604_800), "revert_window_seconds")
    enabled = data["plan"]["billing"]["outcome"]
    if type(enabled) is not bool:
        raise ValueError("billing.outcome must be a boolean")
    owners = job_owners(records(data, "jobs"))
    first, disputes = candidates(records(data, "ledger"), owners, now, window)

    used = Counter()
    outcomes = []
    for key in sorted(first, key=first.get):
        user, repo, job = key
        merged, _, number = first[key]
        date = datetime.fromtimestamp(merged, timezone.utc)
        month = user, date.year, date.month
        shadow = 0
        if key in disputes or now <= merged + window:
            status = "pending"
        elif (used[month] + 1) * price > cap:
            status = "capped"
        else:
            used[month] += 1
            status = "billable" if enabled else "shadow"
            shadow = price
        outcomes.append(dict(user_id=user, repository=repo, job_id=job, number=number,
                             merged_at=merged, idempotency_key=idempotency_key(key),
                             status=status, shadow_usd=shadow,
                             billable_usd=shadow if enabled else 0))
    total = sum(used.values()) * price
    return dict(shadow_usd=total, billable_usd=total if enabled else 0, outcomes=outcomes)


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode(), object_pairs_hook=credit.unique_fields,
                          parse_float=Decimal, parse_constant=credit.invalid_constant)
        with localcontext() as context:
            context.prec = 10_000
            context.traps[Inexact] = True
            output = credit.encode(plan(data))
    except (KeyError, TypeError, ValueError, ArithmeticError, OSError, RecursionError) as error:
        print(f"Invalid outcome input: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
