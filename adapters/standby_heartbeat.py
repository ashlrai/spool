#!/usr/bin/env python3
"""Report the primary coordinator's health to a standby.

Read one JSON object from standard input, with heartbeats in arrival order.

    {"now": 100, "primary": "a", "standby": "b", "epoch": 7,
     "heartbeats": [{"host": "a", "epoch": 7, "seq": 4, "at": 80}]}

Host names are nonempty strings without surrounding spaces. The primary
and standby must differ. Times are nonnegative seconds on the same clock.
Epochs and sequence numbers are nonnegative integers. Sequence numbers
must increase and times may stay the same or increase.

Only the primary's current epoch counts. The JSON report lists future
heartbeats by zero-based input index in `invalid`. Without an accepted
heartbeat, `last_heartbeat_at` is null and the status is unknown. Silence
becomes suspect at 10 seconds and offline at 20. The recommendation is
null unless offline, when it names the standby and next epoch. It grants
no authority to dispatch work.
"""

from decimal import Context, Decimal, ROUND_DOWN
import json
import math
import sys


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("a JSON key appears more than once")
    return obj


def finite_number(text):
    value = Decimal(text)
    if not math.isfinite(value):
        raise ValueError("expected a finite JSON number")
    return value


def host(value, field):
    if (not isinstance(value, str) or not value or not value.isprintable()
            or value != value.strip()):
        raise ValueError(f"{field} must be a nonempty host name without surrounding spaces")
    return value


def counter(value, field):
    if type(value) is not int or value < 0:
        raise ValueError(f"{field} must be a nonnegative integer")
    return value


def seconds(value, field):
    if type(value) not in (int, Decimal) or value < 0:
        raise ValueError(f"{field} must be a finite, nonnegative time in seconds")
    return value


def report(data):
    if not isinstance(data, dict) or not isinstance(data.get("heartbeats"), list):
        raise ValueError("expected an object with a heartbeats array")
    now = seconds(data.get("now"), "now")
    primary = host(data.get("primary"), "primary")
    standby = host(data.get("standby"), "standby")
    if primary == standby:
        raise ValueError("primary and standby must differ")
    epoch = counter(data.get("epoch"), "epoch")

    last_seq = -1
    last_at = None
    invalid = []
    for index, beat in enumerate(data["heartbeats"]):
        field = f"heartbeats[{index}]"
        if not isinstance(beat, dict):
            raise ValueError(f"{field} must be an object")
        source = host(beat.get("host"), f"{field}.host")
        beat_epoch = counter(beat.get("epoch"), f"{field}.epoch")
        seq = counter(beat.get("seq"), f"{field}.seq")
        at = seconds(beat.get("at"), f"{field}.at")
        if source != primary or beat_epoch != epoch:
            continue
        if at > now:
            invalid.append(dict(index=index, reason="future"))
            continue
        # An ignored sequence number must not block the next valid heartbeat.
        if seq <= last_seq or (last_at is not None and at < last_at):
            continue
        last_seq, last_at = seq, at

    status = "unknown"
    recommendation = None
    if last_at is not None:
        # Never round a gap just short of 20 seconds up to a takeover.
        age = Context(rounding=ROUND_DOWN).subtract(now, last_at)
        if age >= 20:
            status = "offline"
            recommendation = dict(action="takeover", host=standby, epoch=epoch + 1)
        elif age >= 10:
            status = "suspect"
        else:
            status = "healthy"
    return dict(status=status, last_heartbeat_at=last_at, invalid=invalid,
                recommendation=recommendation, advisory=True)


def encode(result):
    encoder = json.JSONEncoder(sort_keys=True, allow_nan=False, separators=(",", ":"))
    fields = []
    for key, value in sorted(result.items()):
        # A finite Decimal is a JSON number. Converting it to float loses
        # nanoseconds from the timestamp used to decide whether to take over.
        encoded = str(value) if isinstance(value, Decimal) else encoder.encode(value)
        fields.append(f"{encoder.encode(key)}:{encoded}")
    return "{" + ",".join(fields) + "}"


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique,
                          parse_float=finite_number, parse_constant=finite_number)
        output = encode(report(data))
    except (ValueError, ArithmeticError, RecursionError) as error:
        print(f"invalid input: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
