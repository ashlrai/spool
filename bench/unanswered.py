"""List newcomer arrivals that still lack a useful reply. A view over reply_clock.py; posts nothing."""

import argparse
import datetime as dt
import json
import os
import sys
from pathlib import Path

import reply_clock as clock


def unanswered(result, review, older_than):
    """Arrivals and possible arrivals at least `older_than` old, from a reply_clock report."""
    cutoff = clock.timestamp(result["window"]["cutoff"])
    least = older_than.total_seconds()

    def age(reference):
        return (cutoff - clock.timestamp(reference["at"])).total_seconds()

    waiting, to_review = [], []
    for item in result["evidence"]:
        arrival = item["arrival"]
        decisions = review.get("answers", {}).get(arrival["id"], {})
        # An earlier unread reply leaves the first useful one open, but any useful reply is an answer.
        if any(decisions.get(reply["id"]) == "useful" for reply in item["candidates"]):
            continue
        if age(arrival) < least:
            continue
        row = {**arrival, "waited_seconds": age(arrival), "bot_acknowledgements": item["bot_acknowledgements"],
               "replies_to_review": [reply for reply in item["candidates"] if reply["id"] not in decisions]}
        (to_review if row["replies_to_review"] else waiting).append(row)
    unclassified = [{**reference, "waited_seconds": age(reference)}
                    for reference in result["unclassified_arrival_candidates"] if age(reference) >= least]
    return {"window": result["window"], "older_than_seconds": least, "discussions": result["discussions"],
            "no_reply": waiting, "replies_to_review": to_review, "unclassified": unclassified}


def markdown(result):
    lines = ["# Spool newcomers without a useful reply", "",
             f"Arrivals from {clock.report_time(result['window']['start'])} to "
             f"{clock.report_time(result['window']['cutoff'])}, waiting at least "
             f"{clock.duration(result['older_than_seconds'])}."]
    for key, title in (("no_reply", "No reply beyond a bot acknowledgement or one judged not useful"),
                       ("replies_to_review", "Replied, and nobody has judged the reply yet"),
                       ("unclassified", "May not be a newcomer or a question; classify first")):
        lines.extend(("", f"## {title}", ""))
        for row in result[key]:
            line = f"- {clock.reference_link(row)}: {clock.duration(row['waited_seconds'])}"
            if row.get("bot_acknowledgements"):
                line += f"; bot acknowledgements: {row['bot_acknowledgements']}"
            if row.get("replies_to_review"):
                line += "; read " + ", ".join(clock.reference_link(x) for x in row["replies_to_review"])
            lines.append(line + ".")
        if not result[key]:
            lines.append("None.")
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--older-than", type=int, default=60, metavar="MINUTES",
                        help="list only what has waited this long; defaults to 60")
    parser.add_argument("--until", help="cutoff with timezone; defaults to now")
    parser.add_argument("--since", help="inclusive start with timezone; defaults to thirty days before cutoff")
    parser.add_argument("--review", type=Path, help="the same JSON decisions that reply_clock.py reads")
    parser.add_argument("--format", choices=("json", "markdown"), default="json")
    args = parser.parse_args(argv)
    try:
        cutoff = clock.timestamp(args.until) if args.until else dt.datetime.now(dt.timezone.utc)
        start = clock.timestamp(args.since) if args.since else cutoff - dt.timedelta(days=30)
        if args.older_than < 0 or start >= cutoff or cutoff > dt.datetime.now(dt.timezone.utc):
            raise ValueError("use an elapsed window with start before cutoff, and an interval of zero or more")
        notes = json.loads(args.review.read_text(encoding="utf-8")) if args.review else {}
        events, discussions = clock.collect(clock.GitHub(os.environ.get("GITHUB_TOKEN")), cutoff)
        result = clock.report(events, discussions, start, cutoff, notes)
        output = unanswered(result, notes, dt.timedelta(minutes=args.older_than))
    except (OSError, ValueError, KeyError, TypeError) as exc:
        print(f"No report: {exc}", file=sys.stderr)
        return 1
    if args.format == "markdown":
        print(markdown(output), end="")
    else:
        print(json.dumps(output, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
