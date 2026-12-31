"""Synthetic events for the reply clock. No network or real accounts."""

import datetime as dt
import io
import json
import sys
import unittest
from unittest.mock import patch

import reply_clock as clock

WEB = "https://github.com/ashlrai/spool"

START = clock.timestamp("2026-01-01T00:00:00Z")
CUTOFF = START + dt.timedelta(hours=4)


def row(key, minutes=0, seconds=0, *, actor="visitor", kind="issue", affiliation="NONE",
        thread="1", bot=False, body="A question"):
    return clock.Event(key, thread, START + dt.timedelta(minutes=minutes, seconds=seconds),
                       f"{WEB}/issues/{thread}", actor, affiliation, kind, bot, body)


def reply(key, minutes, seconds=0, *, bot=False, body="Run the check and send the error.", thread="1"):
    return row(key, minutes, seconds, actor="helper", kind="comment", affiliation="MEMBER",
               thread=thread, bot=bot, body=body)


def report(*events, answers=None, questions=None, faults=None, newcomers=None, cutoff=CUTOFF):
    return clock.report(events, False, START, cutoff,
                        {"answers": answers or {}, "questions": questions or {}, "faults": faults or {},
                         "newcomers": newcomers or {}})


def rest_row(number, minute, *, body="", user_type="User", affiliation="NONE", **extra):
    return {"id": number, "number": number, "created_at": clock.stamp(START + dt.timedelta(minutes=minute)),
            "updated_at": clock.stamp(CUTOFF), "body": body, "user": {"id": number, "type": user_type},
            "author_association": affiliation, "html_url": f"{WEB}/issues/{number}", **extra}


class ClockTests(unittest.TestCase):
    def test_duplicate_rows_and_bot_ack_do_not_measure_the_answer(self):
        question = row("q")
        ack = reply("ack", 1, bot=True, body="Thanks for the report!")
        answer = reply("a", 25)
        result = report(question, question, ack, answer, answer, answers={"q": {"a": "useful"}})
        self.assertEqual(1, result["eligible"])
        entry, = result["evidence"]
        self.assertEqual(["a"], [x["id"] for x in entry["candidates"]])
        self.assertEqual(1, entry["bot_acknowledgements"])
        self.assertEqual(1500, entry["lag_seconds"])
        self.assertEqual(1, result["on_time_rate"])

    def test_a_disclosed_agent_can_give_a_useful_answer(self):
        agent = reply("a", 5, bot=True, body="I'm an agent. Try `spool check --list` to find that check.")
        pending = report(row("q"), agent)
        self.assertEqual(1, pending["buckets"]["review_pending"])
        self.assertIsNone(pending["on_time_rate"])
        done = report(row("q"), agent, answers={"q": {"a": "useful"}})
        self.assertEqual("a", done["evidence"][0]["first_useful"]["id"])

    def test_exactly_an_hour_is_on_time_but_an_hour_and_one_second_is_late(self):
        for second, bucket in ((0, "within_hour"), (1, "answered_late")):
            with self.subTest(second=second):
                result = report(row("q"), reply("a", 60, second), answers={"q": {"a": "useful"}})
                self.assertEqual(1, result["buckets"][bucket])
                self.assertEqual(second, result["confirmed_hour_misses"])

    def test_open_hour_and_overdue_unanswered(self):
        early = row("early", 20)
        late = row("late", 230, actor="other", thread="2")
        result = report(early, late, reply("ack", 22, bot=True, body="Received."))
        self.assertEqual(1, result["buckets"]["unanswered_overdue"])
        self.assertEqual(1, result["buckets"]["hour_open"])
        self.assertEqual(1, result["mature_eligible"])

    def test_earlier_unreviewed_reply_blocks_a_first_useful_answer(self):
        q, a, b = row("q"), reply("a", 2), reply("b", 45)
        self.assertEqual(1, report(q, a, b, answers={"q": {"b": "useful"}})["mature_review_pending"])
        result = report(q, a, b, answers={"q": {"a": "not_useful", "b": "useful"}})
        self.assertEqual("b", result["evidence"][0]["first_useful"]["id"])

    def test_roles_and_activity_before_the_window(self):
        earlier = row("prior", -1, actor="known")
        q = row("q", actor="known", thread="2")
        member = row("member", actor="member", affiliation="MEMBER", thread="3")
        bot = row("bot", actor="bot", bot=True, thread="4")
        ambiguous = row("unclear", actor="unclear", affiliation="CONTRIBUTOR", thread="5")
        result = report(earlier, q, member, bot, ambiguous)
        self.assertEqual(0, result["eligible"])
        self.assertIsNone(result["on_time_rate"])
        self.assertEqual(["unclear"], [x["id"] for x in result["unclassified_arrival_candidates"]])

    def test_a_review_can_resolve_ambiguous_association_but_not_prior_activity(self):
        q = row("q", affiliation="CONTRIBUTOR")
        review = {"q": "newcomer"}
        self.assertEqual(1, report(q, newcomers=review)["eligible"])
        self.assertEqual(0, report(row("prior", -1), q, newcomers=review)["eligible"])
        self.assertEqual([], report(q, newcomers={"q": "not_newcomer"})["unclassified_arrival_candidates"])

    def test_review_a_first_question_in_an_existing_thread(self):
        opening = row("old", -20, actor="maintainer", affiliation="OWNER")
        comment = row("question", 15, kind="comment")
        self.assertEqual(0, report(opening, comment)["eligible"])
        yes = report(opening, comment, questions={"question": "question"})
        self.assertEqual("question", yes["evidence"][0]["arrival"]["id"])
        self.assertEqual([], report(opening, comment, questions={"question": "not_question"})[
            "unclassified_arrival_candidates"])

    def test_edits_and_reopens_do_not_restart_the_clock(self):
        closed = rest_row(1, 0, closed_at=clock.stamp(START), state="open")
        opening = clock.event(closed, "1", "issue")
        result = report(opening, reply("a", 61), answers={opening.key: {"a": "useful"}})
        self.assertEqual(1, result["buckets"]["answered_late"])
        self.assertEqual(clock.stamp(START), result["evidence"][0]["arrival"]["at"])

    def test_disabled_discussions_and_empty_cohort(self):
        result = report()
        self.assertEqual("disabled", result["discussions"])
        self.assertIsNone(result["on_time_rate"])
        self.assertEqual(0, result["confirmed_hour_misses"])

    def test_confirmed_faults_are_separate_from_answers(self):
        q, other = row("q"), row("other", 1, actor="other", thread="2")
        cutoff = START + dt.timedelta(days=2)
        faults = {"q": {"confirmed_at": clock.stamp(START), "result": {
            "at": clock.stamp(START + dt.timedelta(days=1)), "kind": "repair", "url": f"{WEB}/pull/2"}},
            "other": {"confirmed_at": clock.stamp(START)}}
        counts = report(q, other, faults=faults, cutoff=cutoff)
        self.assertEqual({"confirmed": 2, "within_day": 1, "late": 0, "day_open": 0, "overdue": 1}, counts["faults"])
        self.assertEqual(2, counts["buckets"]["unanswered_overdue"])


class MarkdownTests(unittest.TestCase):
    def test_report_lists_each_first_useful_wait_and_the_mature_rate(self):
        stats = report(row("q", thread="42"), reply("a", 15, thread="42"),
                       answers={"q": {"a": "useful"}}, cutoff=START + dt.timedelta(hours=2))
        text = clock.markdown_report(stats)
        self.assertIn("Within-hour rate among mature arrivals: 100.0% (1/1).", text)
        self.assertIn("[Issue #42](https://github.com/ashlrai/spool/issues/42)", text)
        self.assertIn("first useful reply in 15m 0s.", text)

    def test_empty_mature_cohort_is_reported_as_na(self):
        text = clock.markdown_report(report())
        self.assertIn("Within-hour rate among mature arrivals: N/A (no arrivals at least one hour old).", text)
        self.assertIn("No eligible newcomer arrivals in this window.", text)

    def test_unreviewed_reply_stays_pending_and_does_not_set_a_rate(self):
        stats = report(row("q", thread="17"), reply("a", 15, thread="17"),
                       cutoff=START + dt.timedelta(hours=2))
        text = clock.markdown_report(stats)
        self.assertIn("Within-hour rate among mature arrivals: N/A (human usefulness review pending).", text)
        self.assertIn("human usefulness review pending for 1 possible reply.", text)
        self.assertIn("Candidates: [Thread #17 comment]", text)
        self.assertNotIn("first useful reply in", text)

    def test_open_hour_shows_elapsed_time_not_a_response_time(self):
        text = clock.markdown_report(report(row("q"), cutoff=START + dt.timedelta(minutes=30)))
        self.assertIn("no reviewed useful reply yet; 30m 0s elapsed (hour still open).", text)
        self.assertIn("N/A (no arrivals at least one hour old)", text)

    def test_late_and_overdue_arrivals_are_distinct_in_the_summary(self):
        stats = report(
            row("late", thread="21"), reply("late-answer", 61, 1, thread="21"),
            row("overdue", actor="other", thread="22"),
            answers={"late": {"late-answer": "useful"}}, cutoff=START + dt.timedelta(hours=2),
        )
        text = clock.markdown_report(stats)
        self.assertIn("Within-hour rate among mature arrivals: 0.0% (0/2).", text)
        self.assertIn("first useful reply in 1h 1m 1s (over one hour).", text)
        self.assertIn("no reviewed useful reply after 2h 0m 0s (over one hour).", text)

    def test_unclassified_arrivals_explain_an_na_rate(self):
        arrival = row("unknown", affiliation="CONTRIBUTOR")
        text = clock.markdown_report(report(arrival))
        self.assertIn("N/A (no arrivals at least one hour old; newcomer/question review pending)", text)
        self.assertIn("## Arrival review", text)

    def test_untrusted_event_urls_are_not_rendered_as_links(self):
        arrival = clock.Event("issue:bad", "42", START, "https://example.invalid/issue/42",
                              "visitor", "NONE", "issue", False, "Question")
        text = clock.markdown_report(report(arrival, cutoff=START + dt.timedelta(hours=2)))
        self.assertNotIn("example.invalid", text)
        self.assertNotIn("[Issue #42](", text)

    def test_cli_keeps_json_as_default_and_offers_markdown(self):
        base = ["--since", clock.stamp(START), "--until", clock.stamp(CUTOFF)]
        with patch.object(clock, "collect", return_value=([], False)):
            with patch.object(sys, "stdout", new_callable=io.StringIO) as output:
                self.assertEqual(0, clock.main(base))
                self.assertEqual(0, len(json.loads(output.getvalue())["evidence"]))
            with patch.object(sys, "stdout", new_callable=io.StringIO) as output:
                self.assertEqual(0, clock.main(base + ["--format", "markdown"]))
                self.assertTrue(output.getvalue().startswith("# Spool newcomer reply times"))


class SourceTests(unittest.TestCase):
    def test_disabled_discussions_never_queries_graphql_and_reviews_use_submission_time(self):
        class Source:
            def read(self, path):
                self.assert_path(path)
                return {"full_name": "ashlrai/spool", "private": False, "has_discussions": False}, ""

            def assert_path(self, path):
                if path != clock.REPO:
                    raise AssertionError(path)

            def pages(self, path, **params):
                suffix = path.removeprefix(clock.REPO)
                data = {"/issues": [rest_row(1, 1, pull_request={})], "/issues/comments": [], "/pulls/comments": [],
                        "/pulls/1/reviews": [rest_row(2, 3, body="Read this file.",
                                                     submitted_at=clock.stamp(START + dt.timedelta(minutes=5)))]}
                return data[suffix]

        events, enabled = clock.collect(Source(), CUTOFF)
        self.assertFalse(enabled)
        self.assertEqual(["pr", "review"], [x.kind for x in events])
        self.assertEqual(START + dt.timedelta(minutes=5), events[1].at)

    def test_paginates_but_cannot_follow_another_origin(self):
        api = clock.GitHub()
        base = clock.REPO + "/issues"
        expected = [(base + "?per_page=100",), (base + "?page=2",)]
        with patch.object(api, "read", side_effect=[([1], '<https://api.github.com/repositories/123/issues?page=2>; rel="next"'),
                                                  ([2], "")]) as read:
            self.assertEqual([1, 2], list(api.pages(base)))
        self.assertEqual(expected, [c.args for c in read.call_args_list])
        with patch.object(api, "read", return_value=([], '<https://example.invalid/?page=2>; rel="next"')):
            with self.assertRaisesRegex(ValueError, "pagination link"):
                list(api.pages(base))

    def test_discussions_pages_use_fixed_queries_and_cursor_variables(self):
        api = clock.GitHub()
        def page(cursor, more):
            return {"data": {"node": {"replies": {"nodes": [cursor], "pageInfo": {
                "hasNextPage": more, "endCursor": cursor}}}}}, ""

        with patch.object(api, "read", side_effect=[page("c1", True), page("c2", False)]) as read:
            nodes = list(api.discussion_pages("node(id: $id) { ... on DiscussionComment", "replies", "id", id="D1"))
        self.assertEqual(["c1", "c2"], nodes)
        for call, cursor in zip(read.call_args_list, (None, "c1")):
            path, request = call.args
            self.assertEqual("/graphql", path)
            self.assertEqual(request["query"].count("{"), request["query"].count("}"))
            self.assertEqual({"id": "D1", "cursor": cursor}, request["variables"])


if __name__ == "__main__":
    unittest.main()
