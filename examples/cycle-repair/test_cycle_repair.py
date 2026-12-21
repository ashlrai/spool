"""Check two reviewed reference forms, never a worker proposal."""

import hashlib
from itertools import product
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import check

HERE = Path(__file__).resolve().parent
STATUSES = ["verified", "already_passing", "failed"]


class CycleRepair(unittest.TestCase):
    def setUp(self):
        self.fixed = (HERE / "fixed.txt").read_bytes()
        self.assertEqual(hashlib.sha256(self.fixed).hexdigest(), check.EXPECTED)

    def test_only_known_forms_accepted(self):
        alternate = check.swapped(self.fixed)
        with tempfile.TemporaryDirectory() as path:
            src = Path(path) / "src"
            src.mkdir()
            for body, expected in [
                (self.fixed, [0, 0]),
                (alternate, [1, 0]),
                ((HERE / "before.txt").read_bytes(), [1, 1]),
                (alternate.replace(b"break;", b"continue;"), [1, 1]),
                (alternate + b"extra", [1, 1]),
                (self.fixed.replace(b"verified", b"repaired"), [1, 1]),
            ]:
                (src / "lab.rs").write_bytes(body)
                for flags, code in zip([[], ["--either-order"]], expected):
                    out = subprocess.run(
                        [sys.executable, "-I", "-S", HERE / "check.py", *flags],
                        cwd=path,
                        capture_output=True,
                        timeout=5,
                    )
                    self.assertEqual(out.returncode, code, out.stderr)

    def test_status_and_stop_position(self):
        # Compile only the pinned, repository-authored blocks above. Test
        # every path through the two nonterminal states and early return.
        program = ["struct Record { status: &'static str }"]
        for index, reference in enumerate([self.fixed, check.swapped(self.fixed)]):
            text = reference.decode()
            declaration = next(line for line in text.splitlines() if "let mut status" in line)
            guards = text[text.index("        if record.status") : text.index("    Ok(json!")]
            program.extend(
                [
                    f"fn reduce_{index}(tasks: &[&'static str]) -> (&'static str, usize) {{",
                    declaration,
                    "let mut seen = 0;",
                    "for &value in tasks { let record = Record { status: value }; seen += 1;",
                    guards,
                    "(status, seen) }",
                ]
            )
        program.append("fn main() {")
        for count in range(1, 4):
            for statuses in product(STATUSES, repeat=count):
                failed = "failed" in statuses
                expected = (
                    "failed"
                    if failed
                    else ("verified" if "verified" in statuses else "already_passing")
                )
                seen = statuses.index("failed") + 1 if failed else count
                args = ", ".join(f'"{value}"' for value in statuses)
                for version in (0, 1):
                    program.append(
                        f'assert_eq!(reduce_{version}(&[{args}]), ("{expected}", {seen}));'
                    )
        program.append("}")
        with tempfile.TemporaryDirectory() as path:
            root = Path(path)
            (root / "cases.rs").write_text("\n".join(program))
            subprocess.run(
                ["rustc", "--edition=2021", "cases.rs"], cwd=root, check=True, timeout=60
            )
            subprocess.run([root / "cases"], cwd=root, check=True, timeout=10)


if __name__ == "__main__":
    unittest.main()
