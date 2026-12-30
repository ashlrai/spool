#!/usr/bin/env python3
"""Pull queued jobs and start each one only while the standby holds the lease.

The lease client is given in, so a test can stand in for the Durable Object.
A job already started in this epoch is left alone.
"""


class Refused(Exception):
    """The standby does not hold the lease, or the epoch is stale."""


def jobs_of(checkpoint):
    rows = checkpoint.get("queue")
    if rows is None:
        rows = checkpoint.get("jobs") or []
    found = []
    for row in rows:
        if not isinstance(row, dict):
            continue
        job = row.get("id")
        status = row.get("status", "queued")
        if isinstance(job, str) and job and status in ("queued", "waiting", "ready"):
            found.append(job)
    return found


def pull(lease, factory, checkpoint, at):
    held = lease.status(factory, at)
    if held.get("holder") != "standby":
        claimed = lease.claim(factory, at)
        if not claimed.get("ok"):
            raise Refused(claimed.get("error") or "the standby does not hold the lease")
        held = claimed
    started = []
    for job in jobs_of(checkpoint):
        answer = lease.dispatch(factory, "standby", held["epoch"], job, at)
        if answer.get("ok"):
            started.append(job)
        elif answer.get("error") == "the same job is not started twice for one epoch":
            continue
        else:
            raise Refused(answer.get("error") or "dispatch refused")
    lease.checkpoint(factory, at)
    return {"epoch": held["epoch"], "started": started}


def run_started(started, run):
    """Run each job the lease just started. A job already started is not run again."""
    ran = []
    for job in started:
        run(job)
        ran.append(job)
    return ran
