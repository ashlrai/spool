import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from xml.etree import ElementTree


FIXTURE = Path(__file__).with_name("hands-windows.xaml")
POWERSHELL = ["powershell.exe", "-NoLogo", "-NoProfile", "-NonInteractive", "-STA", "-File"]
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
        self.assertEqual(named["Status"].get("AutomationProperties.AutomationId"), "Status")

    def test_drag_controls_are_labeled_and_only_the_target_accepts_drops(self):
        window = ElementTree.parse(FIXTURE).getroot()
        named = {node.get(NAME): node for node in window.iter() if node.get(NAME)}
        self.assertEqual(named["DragSource"].get("Content"), "Sample order")
        self.assertIsNone(named["DragSource"].get("AllowDrop"))
        self.assertEqual(named["DropTarget"].get("Content"), "Drop here")
        self.assertEqual(named["DropTarget"].get("AllowDrop"), "True")

    def test_order_menu_contains_the_reset_action(self):
        window = ElementTree.parse(FIXTURE).getroot()
        menu = window.find(f"./{WPF}DockPanel/{WPF}Menu")
        self.assertIsNotNone(menu)
        order, = menu
        reset, = order
        self.assertEqual((order.tag, order.get(NAME), order.get("Header")),
                         (WPF + "MenuItem", "OrderMenu", "Order"))
        self.assertEqual((reset.tag, reset.get(NAME), reset.get("Header")),
                         (WPF + "MenuItem", "ResetSummary", "Reset summary"))

    def test_preview_has_a_labeled_button_and_starts_empty(self):
        window = ElementTree.parse(FIXTURE).getroot()
        named = {node.get(NAME): node for node in window.iter() if node.get(NAME)}
        self.assertEqual(named["LoadPreview"].tag, WPF + "Button")
        self.assertEqual(named["LoadPreview"].get("Content"), "Load preview")
        self.assertEqual(named["Preview"].tag, WPF + "TextBlock")
        self.assertEqual(named["Preview"].get("Text", ""), "")

    @unittest.skipUnless(os.name == "nt", "requires Windows WPF")
    def test_native_controls_and_order_flow(self):
        with tempfile.TemporaryDirectory() as scratch:
            reply = subprocess.run(
                [*POWERSHELL, str(FIXTURE.with_suffix(".ps1").resolve()), "-SelfTest"],
                cwd=scratch, capture_output=True, text=True, timeout=30, check=False,
            )
        self.assertEqual(reply.returncode, 0, reply.stdout + reply.stderr)
        self.assertIn("Windows Shop fixture: OK", reply.stdout)

    @unittest.skipUnless(os.name == "nt" and os.environ.get("SPOOL_TEST_UIA") == "1",
                         "requires an isolated interactive Windows desktop")
    def test_external_uia_client_checks_preview_details_confirmation_and_reset(self):
        shop_script = FIXTURE.with_suffix(".ps1").resolve()
        probe_script = FIXTURE.with_name("test-hands-uia.ps1").resolve()
        with tempfile.TemporaryDirectory() as scratch, subprocess.Popen(
            [*POWERSHELL, str(shop_script)], cwd=scratch,
            creationflags=subprocess.CREATE_NO_WINDOW, stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
        ) as shop:
            try:
                reply = subprocess.run(
                    [*POWERSHELL, str(probe_script), "-ShopProcessId", str(shop.pid)],
                    cwd=scratch, capture_output=True, text=True, timeout=60, check=False,
                )
                self.assertEqual(reply.returncode, 0, reply.stdout + reply.stderr)
                self.assertIn("Windows Shop UI Automation: OK", reply.stdout)
            finally:
                shop.terminate()


if __name__ == "__main__":
    unittest.main()
