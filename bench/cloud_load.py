"""Run the cloud load target offline with a simulated clock and no accounts.

Every five seconds the tenants send a burst of heartbeats. After the second
burst 100 primaries go silent. Their second jobs must wait for a standby.
Times include waiting for a free slot in each local service, in simulated ms.
"""

import argparse
from decimal import Decimal
from heapq import heapreplace
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "adapters"))
import cloud_scale_plan
import failover_ledger
import standby_heartbeat


TENANTS = 1_000
OUTAGES = 100
CUT = 5  # Seconds, on the same clock as standby_heartbeat.


class Service:
    """Each slot can take its next request when the previous one finishes."""

    def __init__(self, slots, duration_ms):
        self.free = [0] * slots
        self.duration_ms = duration_ms

    def finish(self, arrival_ms):
        done = max(arrival_ms, self.free[0]) + self.duration_ms
        heapreplace(self.free, done)
        return done


def starts(now, queue, events):
    busy = [dict(id=event["id"], state="busy", idle_since=None) for event in events]
    provider = dict(id="local", max_sessions=2 * TENANTS, remaining=2 * TENANTS - len(busy),
                    allowed=True, sessions=busy)
    jobs = [dict(id=job, providers=["local"]) for job in queue]
    return cloud_scale_plan.plan(dict(now=now, providers=[provider], queued=jobs))["starts"]


def measure(heartbeat_slots, session_slots, duplicate):
    heartbeats = Service(heartbeat_slots, 5)
    sessions = Service(session_slots, 100)
    expected = [f"tenant-{tenant}-job-{n}" for tenant in range(TENANTS) for n in (1, 2)]
    last, promoted, failovers = {}, {}, {}
    latencies, events = [], []
    for now in range(0, CUT + 30 + 1, 5):
        queue = {}
        for tenant in range(TENANTS):
            host, epoch = promoted.get(tenant, ("primary", 1))
            silent = tenant < OUTAGES and now > CUT and tenant not in promoted
            received = now * 1000
            if not silent:
                last[tenant] = dict(host=host, epoch=epoch, seq=now // 5, at=now)
                received = heartbeats.finish(now * 1000)
                latencies.append(received - now * 1000)
            other = "primary" if host == "standby" else "standby"
            health = standby_heartbeat.report(dict(now=Decimal(received) / 1000,
                                                   primary=host, standby=other,
                                                   epoch=epoch, heartbeats=[last[tenant]]))
            if silent:
                advice = health["recommendation"]
                if not advice:
                    continue
                if advice != dict(action="takeover", host=other, epoch=epoch + 1):
                    raise ValueError("invalid takeover recommendation")
                host, epoch = promoted[tenant] = (advice["host"], advice["epoch"])
            elif health["status"] != "healthy":
                raise ValueError("fresh heartbeat was not accepted")
            elif now not in (0, CUT + 5):
                continue

            # The control requeues a started job in place of the waiting one.
            first = now == 0 or (duplicate and silent and tenant == 0)
            queue[f"tenant-{tenant}-job-{1 if first else 2}"] = (tenant, host, epoch)

        if not queue:
            continue
        for start in starts(now, queue, events):
            job = start["job"]
            tenant, host, epoch = queue[job]
            at = sessions.finish(now * 1000)
            # Give every actual dispatch a fresh event ID, even for the same job.
            events.append(dict(id=str(len(events)), job=job, host=host, epoch=epoch, kind="started"))
            if host == "standby":
                failovers[tenant] = at - CUT * 1000

    ledger = failover_ledger.report(dict(epoch=2, jobs=expected, events=events))
    rank = (99 * len(latencies) + 99) // 100
    return dict(tenants=len(last), heartbeats=len(latencies), failovers=len(failovers),
                session_starts=len(events), heartbeat_p99_ms=sorted(latencies)[rank - 1],
                max_failover_ms=max(failovers.values(), default=None),
                duplicate_job_ids=ledger["repeated_starts"], missing_job_ids=ledger["missing"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--heartbeat-slots", type=int, default=32,
                        help="parallel heartbeat requests, 5 ms each")
    parser.add_argument("--session-slots", type=int, default=32,
                        help="parallel session starts, 100 ms each")
    parser.add_argument("--duplicate", action="store_true",
                        help="have one standby dispatch the primary's job again")
    args = parser.parse_args()
    if min(args.heartbeat_slots, args.session_slots) < 1:
        parser.error("each service needs at least one slot")
    report = measure(**vars(args))
    print(json.dumps(report, sort_keys=True))
    passed = (report["tenants"] == TENANTS and report["failovers"] == OUTAGES
              and report["session_starts"] == 2 * TENANTS
              and not report["duplicate_job_ids"] and not report["missing_job_ids"]
              and report["heartbeat_p99_ms"] < 200 and report["max_failover_ms"] < 30_000)
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
