"""HTTPS adapters share one checked TLS context, from runtime.py or a matching copy."""
from pathlib import Path
import re
import ssl
import sys
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
FILES = [p for p in [*HERE.glob("*.py"), HERE.parent / "release" / "install.py"]
         if not p.name.startswith("test_")]
SHARED = ("upkeep.py", "grok.py", "chat.py", "glm_usage.py", "hosted.py", "models.py", "news.py", "push.py",
          "slack_bus.py")


def body(path):
    found = re.search(r"^def trust\(\):\n(?:(?:    .*)?\n)+", path.read_text(), re.M)
    return found and found[0].strip()


class TrustTests(unittest.TestCase):
    def test_every_https_connection_uses_the_same_checked_context(self):
        users = [p for p in FILES if re.search(r"HTTPSConnection\(|HTTPSHandler\(|IMAP4_SSL\(", p.read_text())]
        self.assertGreater(len(users), 7)
        canonical = body(HERE / "runtime.py")
        self.assertTrue(canonical)
        copies = []
        for path in users:
            text = path.read_text()
            own = body(path)
            if path.name in SHARED:
                self.assertIsNone(own, path.name)
                self.assertIn('with_name("runtime.py")', text)
            else:
                self.assertEqual(own, canonical, path.name)
                copies.append(own)
            for call in re.findall(r"HTTPSConnection\([^\n]*|HTTPSHandler\([^\n]*", text):
                self.assertIn("context=trust()", call, path.name)
            for weak in ("CERT_NONE", "_create_unverified", "check_hostname = False"):
                self.assertNotIn(weak, text, path.name)
        self.assertEqual(set(copies), {canonical})

    def test_a_bare_python_borrows_the_roots_and_still_verifies(self):
        space = {"ssl": ssl, "sys": sys}
        exec(body(HERE / "runtime.py"), space)
        with patch.object(ssl.SSLContext, "load_default_certs", lambda *_: None):
            context = space["trust"]()
        self.assertEqual(context.verify_mode, ssl.CERT_REQUIRED)
        self.assertTrue(context.check_hostname)
        if sys.platform == "darwin" and not ssl.get_default_verify_paths().capath:
            self.assertGreater(context.cert_store_stats()["x509_ca"], 20)


if __name__ == "__main__":
    unittest.main()
