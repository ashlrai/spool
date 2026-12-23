import contextlib
import io
import os
import unittest
from unittest.mock import patch

import hands_linux


class LaunchTests(unittest.TestCase):
    def test_missing_gtk_explains_what_to_install(self):
        with patch.object(hands_linux, "toolkit", side_effect=ImportError("no gi")):
            with contextlib.redirect_stderr(io.StringIO()) as error:
                self.assertEqual(hands_linux.main(), 1)
        self.assertIn("Python PyGObject and GTK 3", error.getvalue())

    def test_missing_display_is_reported(self):
        with patch.object(hands_linux, "toolkit") as toolkit:
            toolkit.return_value.init_check.return_value = (False, [])
            with contextlib.redirect_stderr(io.StringIO()) as error:
                self.assertEqual(hands_linux.main(), 1)
        self.assertIn("needs a display", error.getvalue())


@unittest.skipUnless(os.environ.get("SPOOL_TEST_GTK_FIXTURE") == "1", "needs an isolated GTK display")
class ShopTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.gtk = hands_linux.toolkit()
        if not cls.gtk.init_check()[0]:
            raise RuntimeError("GTK fixture needs a display")

    def setUp(self):
        self.shop = hands_linux.Shop(self.gtk)
        self.addCleanup(self.shop.window.destroy)
        self.shop.window.show_all()

    def test_empty_name_does_not_open_confirmation(self):
        self.shop.name.set_text(" ")
        self.shop.add.clicked()
        self.assertIsNone(self.shop.dialog)
        self.assertEqual(self.shop.status.get_text(), "Enter a name")

    def test_popup_selection_and_dialog_confirm_or_cancel(self):
        shop = self.shop
        self.assertEqual(shop.name.get_accessible().get_name(), "Name")
        self.assertEqual(shop.size.get_accessible().get_name(), "Size")
        shop.name.set_text("Ada")
        shop.size.set_active(1)
        shop.add.clicked()
        self.assertEqual(shop.dialog.get_property("secondary-text"), "Large for Ada")
        self.assertTrue(shop.dialog.get_modal())
        self.assertIs(shop.dialog.get_transient_for(), shop.window)
        shop.dialog.response(self.gtk.ResponseType.CANCEL)
        self.assertIsNone(shop.dialog)
        self.assertEqual(shop.status.get_text(), "No order")
        shop.add.clicked()
        shop.dialog.response(self.gtk.ResponseType.OK)
        self.assertIsNone(shop.dialog)
        self.assertEqual(shop.status.get_text(), "Large for Ada")

    def test_scrolling_list_and_second_window(self):
        shop = self.shop
        self.assertEqual(shop.items.get_accessible().get_name(), "Items")
        self.assertEqual(len(shop.items.get_children()), 60)
        viewport = shop.items.get_parent()
        self.assertIsInstance(viewport.get_parent(), self.gtk.ScrolledWindow)
        shop.details.clicked()
        second = shop.second
        self.assertEqual(second.get_title(), "Order details")
        self.assertEqual(second.get_child().get_text(), "No order")
        shop.details.clicked()
        self.assertIs(shop.second, second)
        shop.items.emit("row-activated", shop.items.get_row_at_index(59))
        self.assertEqual(shop.status.get_text(), "Selected Item 60")
        self.assertEqual(second.get_child().get_text(), "Selected Item 60")
        second.destroy()
        self.assertIsNone(shop.second)
        shop.details.clicked()
        self.assertIsNot(shop.second, second)
        self.assertEqual(shop.second.get_child().get_text(), "Selected Item 60")


if __name__ == "__main__":
    unittest.main()
