"""Check a dispatch log so one job starts once in one lease epoch.

Reads one JSON object from stdin:

    {"epoch": 2, "dispatches": [
        {"job": "fix-shop", "host": "standby", "epoch": 2, "attempt": 1, "ended": false}
    ]}

Writes accepted records and refused records with a reason. A record whose
epoch is below the current one is stale. A second start of the same job in
the same epoch is a duplicate, unless the earlier attempt has ended.
Malformed input writes an error on stderr, nothing on stdout, and exits 2.
"""
import json
import sys


def fail(message):
    sys.stderr.write(message + "\n")
    sys.exit(2)


def record(row, index):
    if not isinstance(row, dict):
        fail(f"dispatch {index} is not an object")
    job, host, epoch, attempt, ended = (
        row.get("job"),
        row.get("host"),
        row.get("epoch"),
        row.get("attempt"),
        row.get("ended"),
    )
    if not isinstance(job, str) or not job:
        fail(f"dispatch {index} needs a job id")
    if not isinstance(host, str) or not host:
        fail(f"dispatch {index} needs a host")
    if not isinstance(epoch, int) or isinstance(epoch, bool) or epoch < 0:
        fail(f"dispatch {index} needs an epoch")
    if not isinstance(attempt, int) or isinstance(attempt, bool) or attempt < 1:
        fail(f"dispatch {index} needs an attempt")
    if not isinstance(ended, bool):
        fail(f"dispatch {index} needs ended true or false")
    return {"job": job, "host": host, "epoch": epoch, "attempt": attempt, "ended": ended}


def check(payload):
    if not isinstance(payload, dict):
        fail("input is not an object")
    epoch, rows = payload.get("epoch"), payload.get("dispatches")
    if not isinstance(epoch, int) or isinstance(epoch, bool) or epoch < 0:
        fail("input needs an epoch")
    if not isinstance(rows, list):
        fail("input needs a list of dispatches")
    accepted, refused, open_jobs = [], [], {}
    for index, raw in enumerate(rows):
        row = record(raw, index)
        if row["epoch"] < epoch:
            refused.append({"record": row, "reason": "stale"})
            continue
        key = (row["job"], row["epoch"])
        last = open_jobs.get(key)
        if last is not None and not last["ended"]:
            refused.append({"record": row, "reason": "duplicate"})
            continue
        if last is not None and row["attempt"] <= last["attempt"]:
            refused.append({"record": row, "reason": "duplicate"})
            continue
        accepted.append(row)
        open_jobs[key] = row
    return {"accepted": accepted, "refused": refused}


def main():
    try:
        payload = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input is not JSON")
    json.dump(check(payload), sys.stdout, separators=(",", ":"))
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
