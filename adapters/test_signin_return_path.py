import json
import subprocess
import sys
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("signin_return_path.py")


def run(text):
    return subprocess.run(
        [sys.executable, "-I", "-S", str(SCRIPT)],
        input=text, capture_output=True, text=True, timeout=30)


class SigninReturnPath(unittest.TestCase):
    def answer(self, request):
        done = run(json.dumps(request))
        self.assertEqual((done.returncode, done.stderr), (0, ""), request)
        return json.loads(done.stdout)

    def falls_back(self, path):
        self.assertEqual(self.answer({"return_path": path}), {"path": "/account", "fallback": True}, path)

    def test_a_local_page_is_kept_as_it_was_asked_for(self):
        for path in ["/account?tab=billing", "/cloud/device#code", "/account/a%20b?next=%2Fdocs",
                     "/search?q=100%25", "/a/../account", "/"]:
            self.assertEqual(self.answer({"return_path": path}), {"path": path, "fallback": False})

    def test_a_missing_path_returns_the_account_page(self):
        for request in [{}, {"return_path": None}]:
            self.assertEqual(self.answer(request), {"path": "/account", "fallback": True})

    def test_other_sites_fall_back(self):
        for path in ["https://example.com", "//example.com", "///example.com", "javascript:alert(1)",
                     "example.com", "", " /account", "/\\example.com", "/a\\b", "/\t/example.com",
                     "/a\r\nSet-Cookie: x", "/a\u202eb", "/.//example.com", "/a/..//example.com"]:
            self.falls_back(path)

    def test_encoded_ways_out_fall_back(self):
        for path in ["/%2Fexample.com", "/%252Fexample.com", "/%25252Fexample.com",
                     "%2F%2Fexample.com", "https%3A%2F%2Fexample.com", "/%5Cexample.com",
                     "/%255Cexample.com", "/%0d%0aLocation:x", "/%2e%2e//example.com",
                     "/.%252e//example.com"]:
            self.falls_back(path)

    def test_broken_and_endless_encoding_falls_back(self):
        for path in ["/a%", "/a%2", "/a%zz", "/a%ff", "/%25252541", "/" + "a" * 3000]:
            self.falls_back(path)
        # Three rounds are still inspected.
        self.assertFalse(self.answer({"return_path": "/%252541"})["fallback"])

    def test_malformed_input_writes_nothing(self):
        for text in ["", "x", "[]", '"/account"', '{"return_path": 3}', '{"path": "/a"}',
                     '{"return_path": "/a", "return_path": "/b"}', "[" * 100_000]:
            done = run(text)
            self.assertEqual((done.returncode, done.stdout), (2, ""), text[:40])
            self.assertIn("signin_return_path:", done.stderr)


if __name__ == "__main__":
    unittest.main()
