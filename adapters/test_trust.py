"""Every adapter ships as one file, so each carries its own copy of trust()."""
from pathlib import Path
import re
import ssl
import sys
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
FILES = [p for p in [*HERE.glob("*.py"), HERE.parent / "release" / "install.py"]
         if not p.name.startswith("test_")]


def body(path):
    found = re.search(r"^def trust\(\):\n(?:(?:    .*)?\n)+", path.read_text(), re.M)
    return found and found[0].strip()


class TrustTests(unittest.TestCase):
    def test_every_https_connection_uses_the_same_checked_context(self):
        users = [p for p in FILES if re.search(r"HTTPSConnection\(|HTTPSHandler\(|IMAP4_SSL\(", p.read_text())]
        self.assertGreater(len(users), 7)
        self.assertEqual(len({body(p) for p in users}), 1)
        for path in users:
            text = path.read_text()
            for call in re.findall(r"HTTPSConnection\([^\n]*|HTTPSHandler\([^\n]*", text):
                self.assertIn("context=trust()", call, path.name)
            for weak in ("CERT_NONE", "_create_unverified", "check_hostname = False"):
                self.assertNotIn(weak, text, path.name)

    def test_a_bare_python_borrows_the_roots_and_still_verifies(self):
        space = {"ssl": ssl, "sys": sys}
        exec(body(HERE / "models.py"), space)
        with patch.object(ssl.SSLContext, "load_default_certs", lambda *_: None):
            context = space["trust"]()
        self.assertEqual(context.verify_mode, ssl.CERT_REQUIRED)
        self.assertTrue(context.check_hostname)
        if sys.platform == "darwin" and not ssl.get_default_verify_paths().capath:
            self.assertGreater(context.cert_store_stats()["x509_ca"], 20)


if __name__ == "__main__":
    unittest.main()
