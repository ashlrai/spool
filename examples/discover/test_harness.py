"""Verify harness edits entirely as text and syntax trees."""

import ast
from pathlib import Path
import runpy
import unittest


harness = runpy.run_path(str(Path(__file__).with_name("harness.py")))
analyze = harness["analyze"]
render = harness["render"]


class HarnessTests(unittest.TestCase):
    def test_source_order_and_exact_edits(self):
        original = (
            b'import subprocess\n'
            b'check = "assert would_run()"\n'
            b'subprocess.run([spool, *args], cwd=root)  # wait\n'
            b'assert spool(*args, "--resume")["status"] == "verified"\n'
            b'assert done.is_set(), details()  # keep lazy\n'
            b'subprocess.check_output(\n'
            b'    ["git", "apply", "-"], input=patch, env=env,\n'
            b')\n'
        )
        a, b, c = analyze(original)
        self.assertIn("60-300", a)
        self.assertIn("--resume", b)
        self.assertIn("5-60", c)
        output = render(original, ["180", "Resume did not reach verified status", "15"])
        expected = (
            b'import subprocess\n'
            b'check = "assert would_run()"\n'
            b'subprocess.run([spool, *args], cwd=root, timeout=180)  # wait\n'
            b'if not (spool(*args, "--resume")["status"] == "verified"):\n'
            b"    raise AssertionError('Resume did not reach verified status')\n"
            b'if not (done.is_set()):\n'
            b'    raise AssertionError(details())  # keep lazy\n'
            b'subprocess.check_output(\n'
            b'    ["git", "apply", "-"], input=patch, env=env, timeout=15,\n'
            b')\n'
        )
        self.assertEqual(output, expected)
        self.assertEqual(analyze(output), [])
        self.assertEqual(render(output, []), output)

    def test_utf8_crlf_comments_and_worker_text_is_only_a_literal(self):
        source = 'def check():\r\n\tassert match("東京")  # résultat\r\n'.encode()
        message = """match failed'); unexpected("call") #"""
        result = render(source, [message])
        self.assertEqual(result, (
            'def check():\r\n\tif not (match("東京")):\r\n'
            f'\t\traise AssertionError({message!r})  # résultat\r\n'
        ).encode())
        error = ast.parse(result).body[0].body[0].body[0].exc
        self.assertEqual(error.args[0].value, message)

    def test_existing_messages_are_preserved_without_answers(self):
        src = b'assert ok() and other(), (a, b)'
        self.assertEqual(analyze(src), [])
        self.assertEqual(render(src, []),
                         b'if not (ok() and other()):\n    raise AssertionError((a, b))')

    def test_timeout_boundaries_and_non_targets(self):
        unchanged = b'subprocess.run(cmd, timeout=5)\nobj.run(cmd)\nsubprocess.Popen(cmd)\n'
        self.assertEqual(render(unchanged, []), unchanged)
        for command, low, high in [
            ('["/usr/bin/git", "status"]', 5, 60),
            ('args=["git", "apply"]', 5, 60),
            ('[tool, "git"]', 60, 300),
        ]:
            src = f'subprocess.run({command})'.encode()
            for value in (low, high):
                self.assertIn(f'timeout={value}'.encode(), render(src, [str(value)]))
            for value in (str(low - 1), str(high + 1), "060", "60 ", "+60", "60.0", "６０", 60):
                with self.subTest(command=command, value=value), self.assertRaises(ValueError):
                    render(src, [value])

    def test_invalid_diagnostics_and_counts(self):
        src = b'assert manifest.is_relative_to(home)\n'
        for answers in (
            [], ["Manifest path not under home", "extra"], "Manifest path not under home",
            [None], ["Manifest"], ["Manifest manifest manifest"], ["Something went wrong"],
            ["Manifest path\nmissing"], ["Missing manifest è"], [" Missing manifest file"],
            ["Missing manifest " + "a" * 85]
        ):
            with self.subTest(answers=answers), self.assertRaises(ValueError):
                render(src, answers)
        self.assertEqual(len(analyze(src * 15)), 15)
        with self.assertRaises(ValueError):
            analyze(src * 16)

    def test_refuse_unsupported_shapes(self):
        for src in (
            b'assert (', b'\xff', b'if thing: assert check()', b'assert ok; f()',
            b'assert (\n a and b\n)', b'AssertionError = custom\nassert value',
            b'subprocess.run(cmd, **options)', b'assert subprocess.run(cmd)',
        ):
            with self.subTest(src=src), self.assertRaises(ValueError):
                analyze(src)
