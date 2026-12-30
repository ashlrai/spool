"""The object that a program shows in its first lines is one that it takes.

Somebody who starts with such a program copies that example first. A program that
reads one object from standard input and shows one is tried without being named here.
"""
import ast
import json
from pathlib import Path
import re
import subprocess
import sys
import unittest

HERE = Path(__file__).resolve().parent


def example(file):
    """The first object in the docstring of a program that reads one, or None."""
    text = ast.get_docstring(ast.parse(file.read_text(encoding="utf-8"))) or ""
    if not re.search(r"JSON\s+object\s+(from|on)\s+(standard\s+input|stdin)", text):
        return None
    start = re.search(r"^ {4}(?=\{)", text, re.M)
    return json.JSONDecoder().raw_decode(text, start.end())[0] if start else None


class Examples(unittest.TestCase):
    def test_every_program_takes_its_own_example(self):
        shown = {file.name: example(file) for file in sorted(HERE.glob("*.py"))}
        shown = {name: value for name, value in shown.items() if value is not None}
        self.assertGreater(len(shown), 5, "the examples are written in another way now")
        for name, value in shown.items():
            with self.subTest(name):
                done = subprocess.run([sys.executable, "-I", "-S", "-B", str(HERE / name)],
                                      input=json.dumps(value), capture_output=True,
                                      encoding="utf-8", timeout=30)
                # 1 is an answer too, such as a job that was lost. 2 says that the input is wrong.
                self.assertIn(done.returncode, (0, 1), done.stdout + done.stderr)
                self.assertIsInstance(json.loads(done.stdout), dict)
                self.assertEqual(done.stderr, "")


if __name__ == "__main__":
    unittest.main()
