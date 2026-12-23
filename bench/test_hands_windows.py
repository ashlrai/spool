import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from xml.etree import ElementTree


FIXTURE = Path(__file__).with_name("hands-windows.xaml")
WPF = "{http://schemas.microsoft.com/winfx/2006/xaml/presentation}"
NAME = "{http://schemas.microsoft.com/winfx/2006/xaml}Name"


class ShopTests(unittest.TestCase):
    def test_main_controls_have_stable_accessibility_names(self):
        window = ElementTree.parse(FIXTURE).getroot()
        self.assertEqual((window.tag, window.get("Title")), (WPF + "Window", "Shop"))
        named = {node.get(NAME): node for node in window.iter() if node.get(NAME)}
        for control, kind, label in (
            ("NameEntry", "TextBox", "Name"),
            ("SizeEntry", "ComboBox", "Size"),
            ("Items", "ListBox", "Items"),
        ):
            self.assertEqual(named[control].tag, WPF + kind)
            self.assertEqual(named[control].get("AutomationProperties.Name"), label)
        self.assertEqual([item.get("Content") for item in named["SizeEntry"]], ["Small", "Large"])
        self.assertEqual(named["Items"].get("ScrollViewer.VerticalScrollBarVisibility"), "Auto")

    @unittest.skipUnless(os.name == "nt", "requires Windows WPF")
    def test_native_controls_and_order_flow(self):
        with tempfile.TemporaryDirectory() as scratch:
            reply = subprocess.run(
                ["powershell.exe", "-NoLogo", "-NoProfile", "-NonInteractive", "-STA",
                 "-File", str(FIXTURE.with_suffix(".ps1").resolve()), "-SelfTest"],
                cwd=scratch, capture_output=True, text=True, timeout=30, check=False,
            )
        self.assertEqual(reply.returncode, 0, reply.stdout + reply.stderr)
        self.assertIn("Windows Shop fixture: OK", reply.stdout)


if __name__ == "__main__":
    unittest.main()
