"""Propose the known mapping fix using Spool's local worker protocol."""

import json
import sys

request = json.load(sys.stdin)
rule = json.loads(request["files"]["mapping.json"])
rule["deduplicate_by"] = "event_id"
print(json.dumps({
    "brief": "Count a business event once across all of its deliveries.",
    "edits": {"mapping.json": json.dumps(rule) + "\n"},
}))
