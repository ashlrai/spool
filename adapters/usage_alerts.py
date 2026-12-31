#!/usr/bin/env python3
"""Decide which usage and spend-cap alerts to raise once in a period.

Reads one JSON object from stdin and writes one JSON object to stdout.
Nothing is sent.

Input:
  period: the billing period id,
  meters: each with name, used and included,
  cap and spent: the spend cap and what has been spent against it,
  alert_percents: thresholds such as 50, 80 and 100,
  raised: alerts already raised, each with kind, name, percent and period.

An alert is raised when the share reaches a threshold and that alert was
not already raised in this period. Several thresholds crossed at once are
all raised, lowest first. A new period starts again. A meter with nothing
included has no included-usage alert.

Malformed input writes one line to stderr, nothing to stdout, and exits 2.
"""

import json
import sys


class Bad(ValueError):
    pass


def text(value, name):
    if not isinstance(value, str) or not value:
        raise Bad(f"{name} must be a non-empty string")
    return value


def number(value, name):
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise Bad(f"{name} must be a number")
    if value < 0:
        raise Bad(f"{name} must not be negative")
    return float(value)


def crossed(used, whole, percents):
    if whole <= 0:
        return []
    share = used * 100 / whole
    return [p for p in sorted(percents) if share >= p]


def decide(raw):
    if not isinstance(raw, dict):
        raise Bad("input must be a JSON object")
    period = text(raw.get("period"), "period")
    meters = raw.get("meters")
    if not isinstance(meters, list):
        raise Bad("meters must be a list")
    percents = raw.get("alert_percents")
    if not isinstance(percents, list) or not percents:
        raise Bad("alert_percents must be a non-empty list")
    alert_percents = [number(p, "alert_percents") for p in percents]
    raised = raw.get("raised", [])
    if not isinstance(raised, list):
        raise Bad("raised must be a list")
    already = set()
    for i, item in enumerate(raised):
        if not isinstance(item, dict):
            raise Bad(f"raised[{i}] must be an object")
        already.add((
            text(item.get("kind"), f"raised[{i}].kind"),
            text(item.get("name", "cap"), f"raised[{i}].name"),
            number(item.get("percent"), f"raised[{i}].percent"),
            text(item.get("period"), f"raised[{i}].period"),
        ))
    alerts = []
    for i, meter in enumerate(meters):
        if not isinstance(meter, dict):
            raise Bad(f"meters[{i}] must be an object")
        name = text(meter.get("name"), f"meters[{i}].name")
        used = number(meter.get("used"), f"meters[{i}].used")
        included = number(meter.get("included"), f"meters[{i}].included")
        for pct in crossed(used, included, alert_percents):
            key = ("included", name, pct, period)
            if key not in already:
                alerts.append({"kind": "included", "name": name, "percent": pct, "period": period})
    cap = number(raw.get("cap"), "cap")
    spent = number(raw.get("spent"), "spent")
    for pct in crossed(spent, cap, alert_percents):
        key = ("cap", "cap", pct, period)
        if key not in already:
            alerts.append({"kind": "cap", "name": "cap", "percent": pct, "period": period})
    alerts.sort(key=lambda a: (a["kind"], a["name"], a["percent"]))
    return {"alerts": alerts}


def main():
    try:
        raw = json.load(sys.stdin)
        out = decide(raw)
    except (Bad, json.JSONDecodeError, UnicodeDecodeError) as err:
        print(err if isinstance(err, Bad) else "input is not valid JSON", file=sys.stderr)
        return 2
    json.dump(out, sys.stdout, separators=(",", ":"))
    sys.stdout.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
