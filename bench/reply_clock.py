"""Measure Spool's first useful reply. Reads GitHub, writes a report to stdout."""

import argparse
import collections
import datetime as dt
import json
import os
import re
import sys
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from pathlib import Path


API = "https://api.github.com"
REPO = "/repos/ashlrai/spool"
WEB = "https://github.com/ashlrai/spool"
HOUR = dt.timedelta(hours=1)
DAY = dt.timedelta(days=1)
OUTSIDE = {"NONE", "FIRST_TIMER", "FIRST_TIME_CONTRIBUTOR"}
MEMBER = {"OWNER", "MEMBER", "COLLABORATOR"}
ACK = re.compile(r"(?:thanks(?: for (?:the report|reporting|opening (?:this|an) issue))?|"
                 r"thank you|received|ack(?:nowledged)?|looking into (?:it|this))[.! ]*", re.I)
ACTOR_FIELDS = "__typename login ... on User { databaseId } ... on Bot { databaseId }"
POST_FIELDS = f"id url createdAt body authorAssociation author {{ {ACTOR_FIELDS} }}"


def timestamp(value):
    result = dt.datetime.fromisoformat(value.replace("Z", "+00:00"))
    if result.tzinfo is None:
        raise ValueError("timestamps need a timezone")
    return result.astimezone(dt.timezone.utc)


def stamp(value):
    return value.isoformat().replace("+00:00", "Z")


@dataclass(frozen=True)
class Event:
    key: str
    thread: str
    at: dt.datetime
    url: str
    actor: str
    association: str
    kind: str
    bot: bool
    body: str

    def reference(self):
        return {"id": self.key, "thread": self.thread, "url": self.url, "at": stamp(self.at), "kind": self.kind}


class NoRedirect(urllib.request.HTTPRedirectHandler):
    # Keep credentials on the fixed API origin instead of following redirects.
    def redirect_request(self, request, response, code, message, headers, new_url):
        return None


class GitHub:
    def __init__(self, token=None):
        self.token = token
        self.opener = urllib.request.build_opener(NoRedirect())

    def read(self, path, query=None):
        if path != "/graphql" and path != REPO and not path.startswith(REPO + "/"):
            raise ValueError("request outside Spool")
        headers = {"Accept": "application/vnd.github+json", "User-Agent": "spool-reply-clock"}
        if self.token:
            headers["Authorization"] = "Bearer " + self.token
        payload = None
        if query is not None:
            if path != "/graphql" or not self.token:
                raise ValueError("a read token is required when Discussions is enabled")
            headers["Content-Type"] = "application/json"
            payload = json.dumps(query).encode()
        request = urllib.request.Request(API + path, data=payload, headers=headers)
        try:
            with self.opener.open(request, timeout=30) as response:
                return json.load(response), response.headers.get("Link", "")
        except urllib.error.HTTPError as exc:
            raise ValueError(f"GitHub HTTP {exc.code}; snapshot incomplete (no report written)") from None

    def pages(self, endpoint, **params):
        path = endpoint + "?" + urllib.parse.urlencode({"per_page": 100, **params})
        seen = set()
        while path:
            if path in seen:
                raise ValueError("GitHub repeated a pagination link")
            seen.add(path)
            rows, links = self.read(path)
            if not isinstance(rows, list):
                raise ValueError("expected a GitHub list")
            yield from rows
            path = ""
            for url in re.findall(r'<([^>]+)>; rel="next"', links):
                parsed = urllib.parse.urlsplit(url)
                if parsed.scheme != "https" or parsed.netloc != "api.github.com" or not parsed.query:
                    raise ValueError("unexpected GitHub pagination link")
                # GitHub switches repo paths to numeric IDs in its Link header.
                # Keep the requested repo/endpoint and take only the cursor/query.
                path = endpoint + "?" + parsed.query

    def discussion_pages(self, owner, field, fields, **variables):
        cursor = None
        seen = set()
        while True:
            declarations = "$cursor: String" + (", $id: ID!" if "id" in variables else "")
            end_fragment = " }" if "id" in variables else ""
            query = (f"query({declarations}) {{ {owner} {{ {field}(first: 100, after: $cursor) {{ "
                     f"nodes {{ {fields} }} pageInfo {{ hasNextPage endCursor }} }} }}{end_fragment} }}")
            result, _ = self.read("/graphql", {"query": query, "variables": {"cursor": cursor, **variables}})
            if result.get("errors") or not result.get("data"):
                raise ValueError("GitHub Discussions query failed; no partial report written")
            parent = result["data"].get("repository") or result["data"].get("node")
            if not parent or not parent.get(field):
                raise ValueError("GitHub Discussions connection missing")
            connection = parent[field]
            yield from connection["nodes"]
            page = connection["pageInfo"]
            if not page["hasNextPage"]:
                return
            cursor = page["endCursor"]
            if not cursor or cursor in seen:
                raise ValueError("GitHub repeated a Discussions cursor")
            seen.add(cursor)


def event(row, thread, kind, *, discussion=False):
    actor = (row.get("author") if discussion else row.get("user")) or {}
    uid = actor.get("databaseId") if discussion else actor.get("id")
    login = actor.get("login") or ""
    account = f"id:{uid}" if uid is not None else f"login:{login.casefold()}" if login else ""
    event_id = str(row["id"]) if discussion else row.get("node_id") or str(row["id"])
    when = row.get("createdAt") if discussion else row.get("submitted_at") or row["created_at"]
    affiliation = row.get("authorAssociation" if discussion else "author_association") or ""
    return Event(f"{kind}:{event_id}", thread, timestamp(when), row.get("url" if discussion else "html_url") or "",
                 account, affiliation, kind, actor.get("__typename" if discussion else "type") == "Bot"
                 or login.lower().endswith("[bot]"), (row.get("body") or "").strip())


def collect(api, cutoff):
    meta, _ = api.read(REPO)
    if meta.get("full_name") != "ashlrai/spool" or meta.get("private") is not False:
        raise ValueError("refusing to collect anything but public ashlrai/spool data")
    if not isinstance(meta.get("has_discussions"), bool):
        raise ValueError("cannot verify whether Discussions is enabled")
    events, prs, threads = [], [], set()
    for item in api.pages(REPO + "/issues", state="all", sort="created", direction="asc"):
        if timestamp(item["created_at"]) >= cutoff:
            continue
        is_pr = "pull_request" in item
        thread = str(item["number"])
        threads.add(thread)
        events.append(event(item, thread, "pr" if is_pr else "issue"))
        if is_pr:
            prs.append(thread)
    for endpoint, kind, url_field in (("/issues/comments", "comment", "issue_url"),
                                      ("/pulls/comments", "inline", "pull_request_url")):
        for row in api.pages(REPO + endpoint, sort="created", direction="asc"):
            thread = row[url_field].rsplit("/", 1)[-1]
            if thread in threads:
                events.append(event(row, thread, kind))
    for thread in prs:
        for row in api.pages(f"{REPO}/pulls/{thread}/reviews"):
            if row.get("submitted_at") and row.get("state") != "PENDING":
                events.append(event(row, thread, "review"))
    if meta["has_discussions"]:
        for row in api.discussion_pages('repository(owner: "ashlrai", name: "spool")', "discussions",
                                        "number " + POST_FIELDS):
            if timestamp(row["createdAt"]) >= cutoff:
                continue
            thread = "d" + str(row["number"])
            events.append(event(row, thread, "discussion", discussion=True))
            for comment in api.discussion_pages("node(id: $id) { ... on Discussion", "comments", POST_FIELDS,
                                                id=row["id"]):
                events.append(event(comment, thread, "discussion-comment", discussion=True))
                for reply in api.discussion_pages("node(id: $id) { ... on DiscussionComment", "replies",
                                                  POST_FIELDS, id=comment["id"]):
                    events.append(event(reply, thread, "discussion-reply", discussion=True))
    return events, meta["has_discussions"]


OPENING = {"issue", "pr", "discussion"}
BUCKETS = ("within_hour", "answered_late", "unanswered_overdue", "hour_open", "review_pending")


def ordered_unique(events, cutoff):
    by_key = {}
    for record in events:
        if record.at >= cutoff:
            continue
        if record.key in by_key and by_key[record.key] != record:
            raise ValueError("GitHub returned conflicting versions of an event; retry the snapshot")
        by_key[record.key] = record
    return sorted(by_key.values(), key=lambda x: (x.at, x.kind not in OPENING, x.key))


def candidates(arrival, thread):
    replies, acknowledgements = [], []
    for record in thread:
        if record.kind in OPENING or record.at <= arrival.at or record.actor == arrival.actor or not record.body:
            continue
        if record.bot and ACK.fullmatch(record.body):
            acknowledgements.append(record)
        else:
            replies.append(record)
    return replies, acknowledgements


def outcome(arrival, replies, answer_review, cutoff):
    # Unknown earlier replies could move the first useful answer. Don't guess.
    for reply in replies:
        decision = answer_review.get(reply.key)
        if decision is None:
            return "review_pending", None
        if decision == "useful":
            return ("within_hour" if reply.at - arrival.at <= HOUR else "answered_late"), reply
    return ("hour_open" if cutoff - arrival.at < HOUR else "unanswered_overdue"), None


def fault_counts(notes, start, cutoff, eligible):
    totals = collections.Counter({"confirmed": 0, "within_day": 0, "late": 0, "day_open": 0, "overdue": 0})
    for arrival, fault in notes.items():
        if arrival not in eligible:
            continue
        at = timestamp(fault["confirmed_at"])
        if not start <= at < cutoff:
            continue
        totals["confirmed"] += 1
        result = fault.get("result")
        if result:
            done = timestamp(result["at"])
            link = result.get("url", "")
            if done < at or result.get("kind") not in {"failing_test_job", "repair"} or not re.match(
                r"^https://github\.com/ashlrai/spool/(?:issues|pull|commit)/[^\s]+$", link
            ):
                raise ValueError("invalid confirmed fault evidence")
            if done < cutoff:
                totals["within_day" if done - at <= DAY else "late"] += 1
                continue
        totals["day_open" if cutoff - at < DAY else "overdue"] += 1
    return dict(totals)


def report(events, discussions, start, cutoff, review):
    rows = ordered_unique(events, cutoff)
    if start >= cutoff:
        raise ValueError("the report window is empty")
    seen, arrivals = set(), []
    question_review = review.get("questions", {})
    newcomer_review = review.get("newcomers", {})
    if any(v not in {"question", "not_question"} for v in question_review.values()):
        raise ValueError("invalid question review decision")
    if any(v not in {"newcomer", "not_newcomer"} for v in newcomer_review.values()):
        raise ValueError("invalid newcomer review decision")
    answer_reviews = review.get("answers", {})
    threads, evidence, uncertain = collections.defaultdict(list), [], []
    for row in rows:
        threads[row.thread].append(row)
        if row.bot or (row.actor and row.actor in seen):
            continue
        if row.actor:
            seen.add(row.actor)
        classification = newcomer_review.get(row.key) if row.actor else None
        if row.association in MEMBER or classification == "not_newcomer":
            continue
        established_new = row.association in OUTSIDE or classification == "newcomer"
        if not row.actor or not established_new or (
            row.kind not in OPENING and question_review.get(row.key) is None
        ):
            if start <= row.at:
                uncertain.append({**row.reference(), "association": row.association})
            continue
        if row.kind in OPENING or question_review.get(row.key) == "question":
            arrivals.append(row)
    totals = collections.Counter(dict.fromkeys(BUCKETS, 0))
    for arrival in sorted(arrivals, key=lambda x: (x.at, x.key)):
        if arrival.at < start:
            continue
        replies, acks = candidates(arrival, threads[arrival.thread])
        per_arrival = answer_reviews.get(arrival.key, {})
        if any(v not in {"useful", "not_useful"} for v in per_arrival.values()):
            raise ValueError("invalid answer review decision")
        bucket, first = outcome(arrival, replies, per_arrival, cutoff)
        totals[bucket] += 1
        evidence.append({"arrival": arrival.reference(), "bucket": bucket,
                         "candidates": [reply.reference() for reply in replies], "bot_acknowledgements": len(acks),
                         "first_useful": first.reference() if first else None,
                         "lag_seconds": (first.at - arrival.at).total_seconds() if first else None})
    mature_flags = [x for x in evidence if cutoff - timestamp(x["arrival"]["at"]) >= HOUR]
    mature_passes = sum(x["bucket"] == "within_hour" for x in mature_flags)
    mature_pending = sum(x["bucket"] == "review_pending" for x in mature_flags)
    misses = sum(x["bucket"] in {"answered_late", "unanswered_overdue"} for x in mature_flags)
    rate = None if (not mature_flags or mature_pending or uncertain) else mature_passes / len(mature_flags)
    return {"window": {"start": stamp(start), "cutoff": stamp(cutoff)},
            "discussions": "enabled" if discussions else "disabled", "eligible": len(evidence),
            "mature_eligible": len(mature_flags), "mature_review_pending": mature_pending,
            "confirmed_hour_misses": misses, "on_time_rate": rate,
            "buckets": dict(totals), "unclassified_arrival_candidates": uncertain,
            "faults": fault_counts(review.get("faults", {}), start, cutoff, {x.key for x in arrivals}),
            "evidence": evidence}


def duration(seconds):
    whole = max(0, int(seconds))
    hours, remainder = divmod(whole, 3600)
    minutes, seconds = divmod(remainder, 60)
    parts = []
    if hours:
        parts.append(f"{hours}h")
    if minutes or hours:
        parts.append(f"{minutes}m")
    parts.append(f"{seconds}s")
    return " ".join(parts)


def report_time(value):
    return timestamp(value).strftime("%Y-%m-%d %H:%M:%S UTC")


def reference_label(reference):
    kind = reference.get("kind", "")
    thread = str(reference.get("thread", ""))
    if kind == "issue" and thread.isdigit():
        return f"Issue #{thread}"
    if kind == "pr" and thread.isdigit():
        return f"PR #{thread}"
    if kind.startswith("discussion"):
        number = thread[1:] if thread.startswith("d") else thread
        return f"Discussion #{number}" if number.isdigit() else "Discussion"
    if kind in {"review", "inline"} and thread.isdigit():
        return f"PR #{thread} {kind}"
    if thread.isdigit():
        return f"Thread #{thread} {kind}".strip()
    return kind.replace("-", " ").capitalize() or "Arrival"


def reference_link(reference):
    label = reference_label(reference)
    url = reference.get("url", "")
    try:
        parsed = urllib.parse.urlsplit(url)
    except ValueError:
        return label
    path_ok = re.fullmatch(r"/ashlrai/spool/(?:issues|pull|discussions)/[0-9]+", parsed.path)
    fragment_ok = not parsed.fragment or re.fullmatch(
        r"(?:issuecomment-[0-9]+|pullrequestreview-[0-9]+|discussion_r[0-9]+|discussioncomment-[0-9]+)",
        parsed.fragment,
    )
    if parsed.scheme == "https" and parsed.netloc == "github.com" and path_ok and not parsed.query and fragment_ok:
        return f"[{label}]({url})"
    return label


def markdown_report(result):
    evidence = result.get("evidence", [])
    mature = result.get("mature_eligible", 0)
    cutoff = timestamp(result["window"]["cutoff"])
    on_time = sum(
        item.get("bucket") == "within_hour"
        and cutoff - timestamp(item["arrival"]["at"]) >= HOUR
        for item in evidence
    )
    rate = result.get("on_time_rate")
    if rate is None:
        reasons = []
        if not mature:
            reasons.append("no arrivals at least one hour old")
        if result.get("mature_review_pending"):
            reasons.append("human usefulness review pending")
        if result.get("unclassified_arrival_candidates"):
            reasons.append("newcomer/question review pending")
        rate_text = "N/A (" + "; ".join(reasons or ["not enough reviewed data"]) + ")"
    else:
        rate_text = f"{rate:.1%} ({on_time}/{mature})"

    lines = [
        "# Spool newcomer reply times",
        "",
        f"Window: {report_time(result['window']['start'])} to "
        f"{report_time(result['window']['cutoff'])} (end exclusive).",
        f"Eligible arrivals: {len(evidence)}. Mature arrivals: {mature}.",
        f"Within-hour rate among mature arrivals: {rate_text}.",
        f"Confirmed hour misses: {result.get('confirmed_hour_misses', 0)}.",
        "",
        "## Arrival waits",
    ]
    if not evidence:
        lines.append("No eligible newcomer arrivals in this window.")
    for item in evidence:
        arrival = item["arrival"]
        label = reference_link(arrival)
        bucket = item.get("bucket")
        first = item.get("first_useful")
        if first:
            detail = f"first useful reply in {duration(item['lag_seconds'])}"
            if bucket == "answered_late":
                detail += " (over one hour)"
            lines.append(f"- {label}: {detail}.")
        elif bucket == "review_pending":
            candidates_found = item.get("candidates", [])
            word = "reply" if len(candidates_found) == 1 else "replies"
            detail = f"human usefulness review pending for {len(candidates_found)} possible {word}"
            lines.append(f"- {label}: {detail}.")
            if candidates_found:
                lines.append("  Candidates: " + ", ".join(reference_link(ref) for ref in candidates_found) + ".")
        else:
            elapsed = duration((cutoff - timestamp(arrival["at"])).total_seconds())
            if bucket == "hour_open":
                detail = f"no reviewed useful reply yet; {elapsed} elapsed (hour still open)"
            else:
                detail = f"no reviewed useful reply after {elapsed} (over one hour)"
            lines.append(f"- {label}: {detail}.")

    unclassified = result.get("unclassified_arrival_candidates", [])
    if unclassified:
        lines.extend(("", "## Arrival review", "Classify these public arrivals before relying on the rate:"))
        lines.extend(f"- {reference_link(ref)}." for ref in unclassified)
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--until", help="exclusive cutoff with timezone; defaults to now")
    parser.add_argument("--since", help="inclusive start with timezone; defaults to seven days before cutoff")
    parser.add_argument("--review", type=Path, help="JSON decisions made after reading the public threads")
    parser.add_argument("--format", choices=("json", "markdown"), default="json",
                        help="print machine-readable JSON or a post-ready Markdown summary")
    args = parser.parse_args(argv)
    try:
        cutoff = timestamp(args.until) if args.until else dt.datetime.now(dt.timezone.utc)
        start = timestamp(args.since) if args.since else cutoff - dt.timedelta(days=7)
        if start >= cutoff or cutoff > dt.datetime.now(dt.timezone.utc):
            raise ValueError("use an elapsed window with start before cutoff")
        notes = json.loads(args.review.read_text(encoding="utf-8")) if args.review else {}
        events, discussions = collect(GitHub(os.environ.get("GITHUB_TOKEN")), cutoff)
        output = report(events, discussions, start, cutoff, notes)
    except (OSError, ValueError, KeyError, TypeError) as exc:
        print(f"No report: {exc}", file=sys.stderr)
        return 1
    if args.format == "markdown":
        print(markdown_report(output), end="")
    else:
        print(json.dumps(output, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
