"""Independent synthetic regression: every generated case must report its result."""
import threading
import unittest
from unittest.mock import patch
from together import cases, suite
class GeneratedCases(unittest.TestCase):
    def test_one_shot_cases_do_not_hide_failed_assertions(self):
        class Fixture(unittest.TestCase):
            def test_cases(self):
                def rejected(copy):
                    copy.fail("sentinel case must fail")
                cases(self, (({"case": index}, callback) for index, callback in
                             enumerate((lambda copy: None, rejected, lambda copy: None))))
        result = unittest.TestResult()
        Fixture("test_cases").run(result)
        self.assertEqual(result.testsRun, 1)
        self.assertEqual(len(result.failures), 1)
        self.assertIn("sentinel case must fail",result.failures[0][1])
    def test_list_cases_keep_reporting_failures(self):
        class Fixture(unittest.TestCase):
            def test_cases(self):
                cases(self,[({"case": 1},lambda copy: copy.fail("list failure"))])
        result=unittest.TestResult()
        Fixture("test_cases").run(result)
        self.assertEqual(len(result.failures),1)
    def test_what_replaces_something_for_all_runs_beside_nothing(self):
        beside, left = threading.Barrier(2), threading.Semaphore(0)
        class Fixture(unittest.TestCase):
            def count(self):
                with patch("json.loads") as loads:
                    # Whoever runs at the same time would call it now.
                    self.assertFalse(left.acquire(timeout=.2))
                self.assertEqual(loads.call_count, 0)
            @patch("json.dumps")
            def around(self, _dumps):
                self.assertFalse(left.acquire(timeout=.2))
            def other(self):
                left.release()
                beside.wait(5)
        result = unittest.TestResult()
        suite([Fixture(name) for name in ("other", "count", "around", "other")]).run(result)
        self.assertEqual((result.testsRun, result.errors, result.failures), (4, [], []))
if __name__=="__main__":
    unittest.main()
