"""Independent synthetic regression: every generated case must report its result."""
import unittest
from together import cases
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
if __name__=="__main__":
    unittest.main()
