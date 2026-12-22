"""Run independent tests, or the cases of one test, at once.

Each has its own folder and starts its own processes, so all they shared
was the waiting.
"""

from concurrent.futures import ThreadPoolExecutor
import unittest


def cases(test, jobs):
    """Run every (fields, function). Each function gets a fresh copy of the test."""
    def run(job):
        copy = type(test)(test._testMethodName)
        try:
            copy.setUp()
            job[1](copy)
        except Exception as error:
            return error
        finally:
            copy.doCleanups()

    with ThreadPoolExecutor(8) as pool:
        for (fields, _), error in zip(jobs, pool.map(run, jobs)):
            with test.subTest(**fields):
                if error:
                    raise error


class Suite(unittest.TestSuite):
    """Its tests run at once, after those that change the whole process."""

    alone = ()

    def run(self, result, debug=False):
        def run(test):
            own = unittest.TestResult()
            test.run(own)
            return own

        first = [t for t in self if t._testMethodName in self.alone]
        rest = [t for t in self if t._testMethodName not in self.alone]
        with ThreadPoolExecutor(8) as pool:
            for own in (*map(run, first), *pool.map(run, rest)):
                result.testsRun += own.testsRun
                for kind in ("errors", "failures", "skipped", "expectedFailures", "unexpectedSuccesses"):
                    getattr(result, kind).extend(getattr(own, kind))
        return result


def suite(tests, alone=()):
    """Every test in a tree of suites, side by side. For `load_tests`."""
    def flat(node):
        for item in node:
            yield from flat(item) if isinstance(item, unittest.TestSuite) else [item]

    made = Suite(flat(tests))
    made.alone = alone
    return made
