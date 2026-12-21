"""Independent behavioral checks for Spool's bundled offline worker."""

import json
import unittest

import worker


class WorkerBehavior(unittest.TestCase):
    def repaired(self, mode, source, goal):
        proposal = worker.propose(mode, source, goal)
        return worker.apply(source, [json.dumps(proposal)])[0]

    def test_utf8_offsets_and_closing_parentheses(self):
        for expr in ["sum(π)", "(sum(π))", "(((sum(π)) )\t)"]:
            with self.subTest(expr=expr):
                src = f"def fits(π, cap): return {expr}\t< cap\n"
                self.assertEqual(self.repaired("quick", src, "at most the cap"),
                                 src.replace("<", "<="))
        src = "def free(cap, used): return max(0, ((cap)) + used)\n"
        self.assertEqual(self.repaired("quick", src, "remaining capacity"),
                         src.replace("+", "-"))

    def test_unrelated_words_do_not_trigger_edits(self):
        cases = [
            ("reduction", "max(0, balance + used)", "freeze a balance", "free balance"),
            ("boundary", "range(n, 1, -1)", "a nonemptyish case", "nonempty items"),
            ("reduction", "min(t for t in times)", "small before next", "all before next"),
            ("reduction", "min(t for t in times)", "all beforehand", "all, before next"),
        ]
        for mode, src, unrelated, intended in cases:
            with self.subTest(goal=unrelated):
                self.assertEqual(self.repaired(mode, src, unrelated), src)
                self.assertNotEqual(self.repaired(mode, src, intended), src)

    def test_limit_hints_match_whole_words_and_ignore_case(self):
        cases = [
            ("quick", "sum(costs) < bound", "<", "<="),
            ("boundary", "total + cost >= bound", ">=", ">"),
            ("boundary", "while i <= limit:\n    i += 1", "<=", "<"),
        ]
        for mode, src, old, new in cases:
            for hint in ("At MOST, use the limit.", "at\tmost one", "fit AT  MOST budget"):
                with self.subTest(hint=hint, source=src):
                    self.assertEqual(self.repaired(mode, src, hint), src.replace(old, new))
            for hint in ("repeat most jobs", "at mostly full capacity", "at a cost of most"):
                with self.subTest(hint=hint, source=src):
                    self.assertEqual(self.repaired(mode, src, hint), src)
        src = "max(0, cap + busy)"
        self.assertEqual(self.repaired("quick", src, "Remaining capacity"), src.replace("+", "-"))
