"""Per-check pass cache in tests/windows.py isolates unrelated file changes."""
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import windows


class WindowsCacheTests(unittest.TestCase):
    def test_release_script_ignores_rust_engine_edits(self):
        files = ["src/engine.rs", "site/install.ps1", "release/test_script.py", "tests/community.rs", "adapters/worker.py"]
        self.assertNotIn("src/engine.rs", windows.needed_files("release/script", files))
        self.assertIn("site/install.ps1", windows.needed_files("release/script", files))
        self.assertIn("src/engine.rs", windows.needed_files("release/source", files))

    def test_rust_integration_test_ignores_other_integration_tests(self):
        files = ["Cargo.toml", "src/main.rs", "tests/community.rs", "tests/lead.rs", "tests/support/mod.rs"]
        need = windows.needed_files("community", files)
        self.assertIn("tests/community.rs", need)
        self.assertIn("tests/support/mod.rs", need)
        self.assertNotIn("tests/lead.rs", need)

    def test_key_changes_when_needed_file_changes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "a.txt").write_text("one", encoding="utf-8")
            k1 = windows.check_key("smoke", ["a.txt"], root, {}, "sig")
            (root / "a.txt").write_text("two", encoding="utf-8")
            k2 = windows.check_key("smoke", ["a.txt"], root, {}, "sig")
            self.assertNotEqual(k1, k2)


if __name__ == "__main__":
    unittest.main()
