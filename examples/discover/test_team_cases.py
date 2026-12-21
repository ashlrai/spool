import unittest
from itertools import product

import team_cases


class TeamCases(unittest.TestCase):
    def test_witnesses_and_single_step_controls(self):
        for target, case, field, change in (
            ("writer-reuse", [1, 0, 2, 1, 4, 3, 0], 5, 1),
            ("parallel-slots", [1, 2, 1, 1, 4, 4, 0], 3, 1),
            ("weighted-grant", [1, 3, 2, 3, 7, 6, 0], 5, 1),
            ("inherited-scope", [1, 2, 1, 3, 4, 5, 1], 5, -1),
            ("account-short", [1, 2, 3, 2, 5, 6, 0], 4, 1),
        ):
            self.assertEqual(team_cases.evaluate(case), {target})
            control = case.copy()
            control[field] += change
            self.assertEqual(team_cases.evaluate(control), set())

    def test_shape_and_range_are_strict(self):
        for malformed in (None, "[]", {}, (), [], [1] * 6, [1] * 8, [1] * 17):
            self.assertEqual(team_cases.evaluate(malformed), set())
        good = [1, 0, 2, 1, 4, 3, 0]
        for i, n in enumerate(good):
            for bad in (bool(n), float(n), str(n), [n], {}, -1, 2**31 - 1):
                case = good.copy()
                case[i] = bad
                self.assertEqual(team_cases.evaluate(case), set(), case)
        for case in ([2, 1, 3, 2, 5, 6, 0], [1, 1, 2, 2, 3, 4, 0],
                     [1, 0, 7, 1, 9, 8, 0], [1, 2, 1, 3, 4, 5, 2]):
            self.assertEqual(team_cases.evaluate(case), set(), case)

    def test_independent_boundary_equations_cover_every_target(self):
        # The grant must exactly cover the team to change the winning writer,
        # except when testing the single repeated writer unit. Enumerate all
        # cost orderings and both sides of each account and grant boundary.
        counts = dict.fromkeys(team_cases.TARGETS, 0)
        for a, b, w in product(range(1, 7), range(7), range(1, 7)):
            if b and b <= a:
                continue
            total = a + b + w
            limits = range(max(1, total - 2), total + 3)
            for slots, account, grant, repeat in product(range(1, 4), limits, limits, (0, 1)):
                case = [a, b, w, slots, account, grant, repeat]
                boundary = (slots, account - total, grant - total, repeat)
                expected = set()
                if not b and a < w and boundary == (1, 1, 0, 0):
                    expected.add("writer-reuse")
                if b and boundary == (1, 0, 0, 0):
                    expected.add("parallel-slots")
                if a < w < b and boundary == (3, 1, 0, 0):
                    expected.add("weighted-grant")
                if b and w == 1 and boundary == (3, 0, 1, 1):
                    expected.add("inherited-scope")
                if 0 < b < w and boundary == (2, -1, 0, 0):
                    expected.add("account-short")
                found = team_cases.evaluate(case)
                self.assertEqual(found, expected, case)
                for name in found:
                    counts[name] += 1
        self.assertEqual(counts, {
            "writer-reuse": 15, "parallel-slots": 90, "weighted-grant": 20,
            "inherited-scope": 15, "account-short": 20,
        })


if __name__ == "__main__":
    unittest.main()
