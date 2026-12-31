#!/usr/bin/env python3
"""Flag shadow outcomes that should not become outcome charges.

Read one JSON object from standard input, for example

    {"pricing": {"plans": [{"id": "pro",
                            "billing": {"plan": true, "usage": true,
                                        "outcome": false}}]},
     "plan": "pro",
     "outcomes": [{"job_id": "j1", "repository": "org/repo",
                   "pull_request": 7, "changed_files": ["src/lib.py"],
                   "additions": 4, "deletions": 1,
                   "whitespace_only": false, "generated_only": false,
                   "commits": ["aaa111"], "merged": true}],
     "ledger": [{"job_id": "j1", "commits": ["aaa111"]}]}

pricing follows site/pricing.json: a plans list whose chosen id supplies
billing.outcome. Job ids are integers or nonblank strings. Repository is a
nonblank name. pull_request is a positive integer. changed_files is a list of
nonblank paths. additions and deletions are nonnegative integers. The three
flags are booleans. commits is a list of nonblank hashes. Extra fields such as
an agent success claim are ignored. Ledger entries name the commits Spool
recorded for that original job.

An outcome matches when one of its commits is on the ledger for the same job.
No match is unattributed. No changed files, or whitespace_only or
generated_only, is empty. An unmerged record is unmerged. Among remaining
records that share a job, the first by repository then pull request is the
candidate and the rest are duplicates. Identical repeats of one pull request
count once. Conflicting repeats fail.

Write one JSON object with candidates and flagged rows in job, repository and
pull request order, the selected plan's billing.outcome, charged false and an
empty charges list. Nothing is billed and no charge is created.

Malformed input writes an error to standard error, exits with code 2 and
writes nothing to standard output.
"""

import json
import sys


def unique_fields(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("duplicate JSON field")
    return fields


def invalid_constant(value):
    raise ValueError(f"{value} is not a JSON number")


def identifier(value, field):
    if type(value) is not int and not (isinstance(value, str) and value.strip()):
        raise ValueError(f"{field} must be an integer or a nonblank string")
    return value


def text(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    return value.strip()


def flag(value, field):
    if type(value) is not bool:
        raise ValueError(f"{field} must be a boolean")
    return value


def count(value, field):
    if type(value) is not int or value < 0:
        raise ValueError(f"{field} must be a nonnegative integer")
    return value


def names(value, field):
    if not isinstance(value, list):
        raise ValueError(f"{field} must be a list")
    cleaned = []
    for index, item in enumerate(value):
        cleaned.append(text(item, f"{field}[{index}]"))
    return cleaned


def records(data, field):
    rows = data[field]
    if not isinstance(rows, list) or not all(isinstance(row, dict) for row in rows):
        raise ValueError(f"{field} must be a list of objects")
    return rows


def plan_outcome(pricing, plan_id):
    if not isinstance(pricing, dict):
        raise ValueError("pricing must be an object")
    plans = pricing.get("plans")
    if not isinstance(plans, list):
        raise ValueError("pricing.plans must be a list")
    wanted = text(plan_id, "plan")
    found = None
    for index, plan in enumerate(plans):
        if not isinstance(plan, dict):
            raise ValueError(f"pricing.plans[{index}] must be an object")
        name = text(plan.get("id"), f"pricing.plans[{index}].id")
        if name != wanted:
            continue
        if found is not None:
            raise ValueError("duplicate plan id")
        billing = plan.get("billing")
        if not isinstance(billing, dict):
            raise ValueError("plan billing must be an object")
        found = flag(billing.get("outcome"), "billing.outcome")
    if found is None:
        raise ValueError("unknown plan")
    return found


def ledger_commits(rows):
    commits = {}
    for index, row in enumerate(rows):
        job = identifier(row.get("job_id"), f"ledger[{index}].job_id")
        hashes = names(row.get("commits"), f"ledger[{index}].commits")
        commits.setdefault(job, set()).update(hashes)
    return commits


def outcome_facts(row, index):
    job = identifier(row.get("job_id"), f"outcomes[{index}].job_id")
    repository = text(row.get("repository"), f"outcomes[{index}].repository")
    number = row.get("pull_request")
    if type(number) is not int or number < 1:
        raise ValueError(f"outcomes[{index}].pull_request must be a positive integer")
    files = names(row.get("changed_files"), f"outcomes[{index}].changed_files")
    additions = count(row.get("additions"), f"outcomes[{index}].additions")
    deletions = count(row.get("deletions"), f"outcomes[{index}].deletions")
    whitespace = flag(row.get("whitespace_only"), f"outcomes[{index}].whitespace_only")
    generated = flag(row.get("generated_only"), f"outcomes[{index}].generated_only")
    commits = names(row.get("commits"), f"outcomes[{index}].commits")
    merged = flag(row.get("merged"), f"outcomes[{index}].merged")
    return {
        "job_id": job,
        "repository": repository,
        "pull_request": number,
        "changed_files": files,
        "additions": additions,
        "deletions": deletions,
        "whitespace_only": whitespace,
        "generated_only": generated,
        "commits": commits,
        "merged": merged,
    }


def unique_outcomes(rows):
    seen = {}
    for index, row in enumerate(rows):
        facts = outcome_facts(row, index)
        key = facts["repository"].casefold(), facts["pull_request"]
        previous = seen.get(key)
        if previous is None:
            seen[key] = facts
            continue
        if previous != facts:
            raise ValueError("conflicting records for the same pull request")
    return list(seen.values())


def job_key(value):
    return (0, value) if type(value) is int else (1, value)


def row_key(row):
    return job_key(row["job_id"]), row["repository"].casefold(), row["pull_request"]


def public_row(facts):
    return {
        "job_id": facts["job_id"],
        "repository": facts["repository"],
        "pull_request": facts["pull_request"],
        "changed_files": list(facts["changed_files"]),
        "additions": facts["additions"],
        "deletions": facts["deletions"],
        "commits": list(facts["commits"]),
    }


def review(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    outcome_billing = plan_outcome(data["pricing"], data["plan"])
    recorded = ledger_commits(records(data, "ledger"))
    outcomes = unique_outcomes(records(data, "outcomes"))

    eligible = []
    flagged = []
    for facts in outcomes:
        reasons = []
        if not facts["merged"]:
            reasons.append("unmerged")
        spool = recorded.get(facts["job_id"], set())
        if not spool.intersection(facts["commits"]):
            reasons.append("unattributed")
        if (not facts["changed_files"] or facts["whitespace_only"]
                or facts["generated_only"]):
            reasons.append("empty")
        if reasons:
            flagged.append({**public_row(facts), "reasons": reasons})
        else:
            eligible.append(facts)

    chosen = {}
    for facts in sorted(eligible, key=row_key):
        job = facts["job_id"]
        if job in chosen:
            flagged.append({**public_row(facts), "reasons": ["duplicate"]})
        else:
            chosen[job] = facts

    candidates = [public_row(facts) for facts in chosen.values()]
    candidates.sort(key=row_key)
    flagged.sort(key=row_key)
    return {
        "billing": {"outcome": outcome_billing},
        "candidates": candidates,
        "charged": False,
        "charges": [],
        "flagged": flagged,
    }


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode(),
                          object_pairs_hook=unique_fields,
                          parse_constant=invalid_constant)
        output = json.dumps(review(data), sort_keys=True, allow_nan=False)
    except (KeyError, TypeError, ValueError, RecursionError, UnicodeDecodeError) as error:
        print(f"Invalid outcome input: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
