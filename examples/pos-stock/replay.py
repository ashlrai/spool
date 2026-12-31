"""Check one product against a synthetic stock count and return ledger."""

import csv
import json
from pathlib import Path
import sys


def replay(key):
    stock = 10
    seen, counts, returns = set(), [], []
    with Path(__file__).with_name("deliveries.csv").open(encoding="utf-8", newline="") as data:
        for row in csv.DictReader(data):
            if row[key] not in seen:
                seen.add(row[key])
                units = int(row["units"])
                stock += {"sale": -units, "return": units}[row["kind"]]
                if row["kind"] == "return":
                    returns.append(row["event_id"])
            counts.append(stock)
    return counts, returns


if __name__ == "__main__":
    mapping = Path(sys.argv[1] if len(sys.argv) > 1 else "mapping.json")
    try:
        rule = json.loads(mapping.read_text(encoding="utf-8"))
        if not isinstance(rule, dict) or set(rule) != {"deduplicate_by"}:
            sys.exit("Expected a single deduplicate_by field")
        key = rule["deduplicate_by"]
        if key not in ("kind", "delivery_id", "event_id"):
            sys.exit("Unknown deduplication field")
        counts, returns = replay(key)
    except (OSError, ValueError, KeyError, TypeError, csv.Error) as error:
        print(error, file=sys.stderr)
        sys.exit(2)
    passed = counts == [7, 8, 8, 9] and returns == ["r1", "r2"]
    print("PASS" if passed else "FAIL", "stock", counts, "returns", returns)
    sys.exit(0 if passed else 1)
