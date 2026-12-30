"""Synthetic events for the unanswered report. No network or real accounts."""

import datetime as dt
import io
import json
import sys
import unittest
from unittest.mock import patch

import unanswered
from test_reply_clock import CUTOFF, START, clock, reply, report, row

HOUR = dt.timedelta(hours=1)


def view(*events, answers=None, older_than=HOUR, **review):
    result = report(*events, answers=answers, **review)
    return unanswered.unanswered(result, {"answers": answers or {}}, older_than)


def ids(rows):
    return [x["id"] for x in rows]


class UnansweredTests(unittest.TestCase):
    def test_a_bot_ack_is_no_reply_and_a_young_arrival_waits(self):
        young = row("young", 230, actor="other", thread="2")
        result = view(row("q"), reply("ack", 1, bot=True, body="Received."), young)
        self.assertEqual(["q"], ids(result["no_reply"]))
        self.assertEqual(1, result["no_reply"][0]["bot_acknowledgements"])
        self.assertEqual(4 * 3600, result["no_reply"][0]["waited_seconds"])
        self.assertEqual([], result["replies_to_review"])
        self.assertEqual(["q", "young"], ids(view(row("q"), young, older_than=dt.timedelta())["no_reply"]))

    def test_a_reply_is_read_before_it_counts(self):
        events = row("q"), reply("a", 5)
        pending = view(*events)
        self.assertEqual(["q"], ids(pending["replies_to_review"]))
        self.assertEqual(["a"], ids(pending["replies_to_review"][0]["replies_to_review"]))
        weak = view(*events, answers={"q": {"a": "not_useful"}})
        self.assertEqual((["q"], []), (ids(weak["no_reply"]), weak["replies_to_review"]))
        done = view(*events, answers={"q": {"a": "useful"}})
        self.assertEqual(([], []), (done["no_reply"], done["replies_to_review"]))

    def test_a_late_useful_reply_answers_even_after_an_unread_one(self):
        result = view(row("q"), reply("a", 2), reply("b", 90), answers={"q": {"b": "useful"}})
        self.assertEqual(([], []), (result["no_reply"], result["replies_to_review"]))

    def test_prs_and_questions_count_and_possible_arrivals_stay_apart(self):
        pr = row("pr", kind="pr")
        question = row("ask", 1, actor="asker", kind="comment", thread="9")
        unclear = row("unclear", 2, actor="unclear", affiliation="CONTRIBUTOR", thread="3")
        member = row("member", actor="member", affiliation="MEMBER", thread="4")
        result = view(pr, question, unclear, member, questions={"ask": "question"})
        self.assertEqual(["pr", "ask"], ids(result["no_reply"]))
        self.assertEqual(["unclear"], ids(result["unclassified"]))

    def test_cli_prints_json_or_markdown_without_a_network(self):
        base = ["--since", clock.stamp(START), "--until", clock.stamp(CUTOFF)]
        with patch.object(clock, "collect", return_value=([row("q")], False)):
            with patch.object(sys, "stdout", new_callable=io.StringIO) as output:
                self.assertEqual(0, unanswered.main(base))
                self.assertEqual(["q"], ids(json.loads(output.getvalue())["no_reply"]))
            with patch.object(sys, "stdout", new_callable=io.StringIO) as output:
                self.assertEqual(0, unanswered.main(base + ["--format", "markdown"]))
                self.assertIn(f"- [Issue #1]({clock.WEB}/issues/1): 4h 0m 0s.", output.getvalue())
                self.assertIn("None.", output.getvalue())
        with patch.object(sys, "stderr", new_callable=io.StringIO):
            self.assertEqual(1, unanswered.main(base + ["--older-than", "-1"]))


if __name__ == "__main__":
    unittest.main()
