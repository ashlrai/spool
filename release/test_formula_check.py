"""The formula check only reads made-up formula files and takes a supplied tag."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().with_name("formula_check.py")
TARGETS = (
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
)


def formula(version):
    return "\n".join(
        f'      url "https://github.com/ashlrai/spool/releases/download/v{version}/'
        f'spool-v{version}-{target}"' for target in TARGETS
    )


class FormulaTests(unittest.TestCase):
    def setUp(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.root = Path(room.name)
        self.path = self.root / "spool.rb"

    def check(self, text, published="v0.10.0"):
        if text is not None:
            self.path.write_text(text, encoding="utf-8")
        before = self.path.read_bytes() if self.path.exists() else None
        result = subprocess.run(
            [sys.executable, "-I", "-S", str(SCRIPT), published, "--formula", str(self.path)],
            cwd=self.root, env={"HOME": str(self.root)}, capture_output=True, text=True,
        )
        after = self.path.read_bytes() if self.path.exists() else None
        self.assertEqual(before, after)
        self.assertEqual(list(self.root.iterdir()), [] if before is None else [self.path])
        return result

    def test_current_older_and_newer(self):
        for version, code, words in [
            ("0.10.0", 0, "matches published"),
            ("0.9.9", 1, "older than published"),
            ("0.11.0", 1, "newer than published"),
        ]:
            with self.subTest(version=version):
                result = self.check(formula(version))
                self.assertEqual(result.returncode, code, result)
                self.assertIn(words, result.stdout)

    def test_missing(self):
        result = self.check(None)
        self.assertEqual((result.returncode, result.stdout.strip()), (2, "Homebrew formula missing."))

    def test_malformed_and_mixed(self):
        good = formula("0.10.0")
        for text in [
            "", good.splitlines()[0], good + "\n" + good.splitlines()[0],
            good.replace("spool-v0.10.0-", "spool-v0.9.0-", 1),
            good.replace("v0.10.0", "v0.9.9", 2),
            good.replace(TARGETS[0], TARGETS[1]),
            good.replace("ashlrai/spool", "other/spool"),
            good + '\n  version "0.9.9"',
            "x" * 65537,
        ]:
            with self.subTest(text=text[:100]):
                result = self.check(text)
                self.assertEqual(result.returncode, 2, result)
                self.assertEqual(result.stdout.strip(), "Homebrew formula could not be recognized.")

    def test_invalid_published_tag(self):
        for tag in ["latest", "v0.10", "v0.10.0-rc1", "v01.2.3"]:
            result = self.check(formula("0.10.0"), tag)
            self.assertEqual(result.returncode, 2, result)
            self.assertEqual(result.stdout, "")
