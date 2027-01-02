"""Run independent tests, or the cases of one test, at once.

Each has its own folder and starts its own processes, so all they shared
was the waiting.
"""

from concurrent.futures import ThreadPoolExecutor
from functools import lru_cache
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

# For macOS a failed precondition is a crash, with a report and maybe a dialog.
QUIET = """
func precondition(_ holds: @autoclosure () -> Bool, _ why: String = "", line: Int = #line) {
    if !holds() { fatalError("Line \\(line) does not hold. " + why) }
}
func fatalError(_ why: String) -> Never {
    FileHandle.standardError.write(Data((why + "\\n").utf8))
    exit(1)
}
"""


@lru_cache(None)
def fenced():
    """Whether this Mac runs the tests in a sandbox. No second one starts there."""
    nested = ["/usr/bin/sandbox-exec", "-p", "(version 1) (allow default)", "true"]
    return sys.platform == "darwin" and subprocess.run(nested, capture_output=True).returncode != 0


def outside(test, needs):
    """Leave a test out in a sandbox that keeps from it what it needs."""
    if fenced():
        test.skipTest(needs + " does not work in a sandbox")


def swift(test, define, source, *flags, data=b""):
    """What the cases print that `source` runs on a helper written in Swift."""
    outside(test, "The cache of Swift")
    options = dict(cwd="/", env={"PATH": "/usr/bin:/bin"}, capture_output=True)
    if subprocess.run(["/usr/bin/xcode-select", "--print-path"], timeout=2, **options).returncode:
        test.skipTest("No selected Apple developer tools")
    with tempfile.TemporaryDirectory() as folder:
        script = Path(folder) / "cases.swift"
        script.write_text(source + QUIET, encoding="utf-8")
        result = subprocess.run(["/usr/bin/swift", "-D", define, script, *flags],
                                input=data, timeout=45, **options)
    test.assertEqual(result.returncode, 0, result.stderr)
    test.assertEqual(result.stderr, b"")
    return result.stdout


def cases(test, jobs):
    """Run every (fields, function). Each function gets a fresh copy of the test."""
    jobs = list(jobs)  # Read twice below, which would exhaust a generator.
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

    def changes(self, test):
        """One that uses `patch`, also around itself, changes what the others call too. It would
        count their calls."""
        name = test._testMethodName
        made = getattr(test, name)
        return name in self.alone or hasattr(made, "__wrapped__") or "patch" in made.__code__.co_names

    def run(self, result, debug=False):
        def run(test):
            own = unittest.TestResult()
            test.run(own)
            return own

        first = [t for t in self if self.changes(t)]
        rest = [t for t in self if not self.changes(t)]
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
