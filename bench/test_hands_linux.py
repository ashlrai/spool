import contextlib
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

import hands_linux


class LaunchTests(unittest.TestCase):
    def test_missing_gtk_explains_what_to_install(self):
        with patch.object(hands_linux, "toolkit", side_effect=ImportError("no gi")):
            with contextlib.redirect_stderr(io.StringIO()) as error:
                self.assertEqual(hands_linux.main(), 1)
        self.assertIn("Python PyGObject and GTK 3", error.getvalue())

    def test_missing_display_is_reported(self):
        gtk = Mock()
        gtk.init_check.return_value = (False, [])
        with patch.object(hands_linux, "toolkit", return_value=(gtk, Mock())):
            with contextlib.redirect_stderr(io.StringIO()) as error:
                self.assertEqual(hands_linux.main(), 1)
        self.assertIn("needs a display", error.getvalue())


@unittest.skipUnless(os.environ.get("SPOOL_TEST_GTK_FIXTURE") == "1", "needs an isolated GTK display")
class ShopTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.gtk, cls.glib = hands_linux.toolkit()
        if not cls.gtk.init_check()[0]:
            raise RuntimeError("GTK fixture needs a display")

    def setUp(self):
        self.shop = hands_linux.Shop(self.gtk, self.glib)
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

        shop.items.select_row(shop.items.get_row_at_index(0))
        self.assertEqual(shop.status.get_text(), "Selected Item 1")
        self.assertEqual(shop.second.get_child().get_text(), "Selected Item 1")
        shop.items.unselect_all()
        self.assertIsNone(shop.items.get_selected_row())
        self.assertEqual(shop.status.get_text(), "Selected Item 1")

    def test_order_menu_resets_the_summary_in_both_windows(self):
        shop = self.shop
        bar = shop.window.get_child().get_children()[0]
        self.assertIsInstance(bar, self.gtk.MenuBar)
        order, = bar.get_children()
        reset, = order.get_submenu().get_children()
        self.assertEqual(order.get_accessible().get_name(), "Order")
        self.assertEqual(reset.get_accessible().get_name(), "Reset summary")
        reset.activate()
        self.assertEqual(shop.status.get_text(), "No order")

        shop.name.set_text("Ada")
        shop.add.clicked()
        shop.dialog.response(self.gtk.ResponseType.OK)
        shop.details.clicked()
        self.assertEqual(shop.second.get_child().get_text(), "Small for Ada")
        reset.activate()
        self.assertEqual(shop.status.get_text(), "No order")
        self.assertEqual(shop.second.get_child().get_text(), "No order")
        self.assertEqual(shop.name.get_text(), "Ada")

    def test_preview_is_empty_then_loads_without_changing_order_status(self):
        shop = self.shop
        self.assertEqual(shop.preview.get_text(), "")
        shop.load.clicked()
        self.assertEqual(shop.preview.get_text(), "Loading…")
        self.assertFalse(shop.load.get_sensitive())
        timer = shop.preview_timer
        shop.load.clicked()
        self.assertEqual(shop.preview_timer, timer)

        loop = self.glib.MainLoop()

        def stop(*_):
            loop.quit()
            return True

        guard = self.glib.timeout_add(5000, stop)
        handler = shop.preview.connect("notify::label", stop)
        try:
            loop.run()
        finally:
            shop.preview.disconnect(handler)
            self.glib.source_remove(guard)

        self.assertEqual(shop.preview.get_text(), "Preview ready")
        self.assertTrue(shop.load.get_sensitive())
        self.assertIsNone(shop.preview_timer)
        self.assertEqual(shop.status.get_text(), "No order")

    def test_closing_shop_cancels_pending_preview(self):
        self.shop.load.clicked()
        timer = self.shop.preview_timer
        context = self.glib.MainContext.default()
        self.assertIsNotNone(context.find_source_by_id(timer))
        self.shop.window.destroy()
        self.assertIsNone(context.find_source_by_id(timer))
        self.assertIsNone(self.shop.preview_timer)

    def test_drag_source_and_drop_target_copy_only_the_sample_order(self):
        from gi.repository import Gdk

        shop = self.shop
        target = Gdk.Atom.intern("application/x-spool-shop-order", False)
        self.assertTrue(shop.drag_source.drag_source_get_target_list().find(target)[0])
        self.assertTrue(shop.drop_target.drag_dest_get_target_list().find(target)[0])
        data = Mock()
        data.get_target.return_value = target
        shop.drag_order(shop.drag_source, None, data, 0, 0)
        data.set.assert_called_once_with(target, 8, b"sample-order")
        drop = Mock()
        context = object()
        drop.drag_dest_find_target.return_value = None
        self.assertFalse(shop.request_order(drop, context, 0, 0, 17))
        drop.drag_get_data.assert_not_called()
        drop.drag_dest_find_target.return_value = target
        self.assertTrue(shop.request_order(drop, context, 0, 0, 17))
        drop.drag_get_data.assert_called_once_with(context, target, 17)
        for payload, accepted in [(b"", False), (b"other-order", False), (b"sample-order", True)]:
            with self.subTest(payload=payload), patch.object(self.gtk, "drag_finish") as finish:
                data.get_data.return_value = payload
                shop.receive_order(shop.drop_target, context, 0, 0, data, 0, 17)
                finish.assert_called_once_with(context, accepted, False, 17)
                self.assertEqual(shop.status.get_text(), "Sample order dropped" if accepted else "No order")


def children(node):
    for index in range(node.get_child_count()):
        child = node.get_child_at_index(index)
        if child is not None:
            yield child


@unittest.skipUnless(os.environ.get("SPOOL_TEST_ATSPI") == "1", "needs an isolated AT-SPI session")
class AccessibilityBusTests(unittest.TestCase):
    def test_shop_exports_the_fixture_controls(self):
        import gi

        gi.require_version("Atspi", "2.0")
        from gi.repository import Atspi

        Atspi.set_timeout(1000, 2000)
        desktop = Atspi.get_desktop(0)
        self.assertIsNotNone(desktop, "AT-SPI registry is unavailable")
        self.assertEqual(desktop.get_child_count(), 0, "run in a fresh accessibility session")
        fixture = Path(hands_linux.__file__).resolve()
        with tempfile.TemporaryDirectory() as scratch, subprocess.Popen(
            [sys.executable, "-B", str(fixture)], cwd=scratch,
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
        ) as process:
            try:
                shop = self.find_window(desktop, process, "Shop")
                observed = {(node.get_name(), node.get_role()) for node in self.tree(shop)}
                self.assertIn(("Name", Atspi.Role.TEXT), observed)
                self.assertIn(("Size", Atspi.Role.COMBO_BOX), observed)
                self.assertIn(("Add order", Atspi.Role.PUSH_BUTTON), observed)
                self.assertIn(("Show details", Atspi.Role.PUSH_BUTTON), observed)
                self.assertIn(("Items", Atspi.Role.LIST_BOX), observed)
                self.assertIn(("Item 60", Atspi.Role.LABEL), observed)
                self.check_name_editing(shop, Atspi)
                self.check_preview(shop, Atspi)
                self.check_details(desktop, process, shop, Atspi)
                self.check_confirmation(shop, Atspi)
                self.check_reset_menu(shop, self.find_window(desktop, process, "Order details"), Atspi)
                self.check_list_selection(shop, Atspi)
                self.check_size_popup(shop, Atspi)
            finally:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()

    def check_name_editing(self, shop, atspi):
        name, = (node for node in self.tree(shop)
                 if node.get_name() == "Name" and node.get_role() == atspi.Role.TEXT)
        self.assertEqual(name.get_text(0, -1), "")
        for value in ("Café 茶", "Sample", ""):
            with self.subTest(value=value):
                self.assertTrue(name.set_text_contents(value))
                self.assertEqual(name.get_text(0, -1), value)

    def check_size_popup(self, shop, atspi):
        size, = (node for node in self.tree(shop)
                 if node.get_name() == "Size" and node.get_role() == atspi.Role.COMBO_BOX)
        self.assertEqual(size.get_selected_child(0).get_name(), "Small")
        large, = (node for node in self.tree(size)
                  if node.get_name() == "Large" and node.get_role() == atspi.Role.MENU_ITEM)
        self.assertTrue(size.do_action(0))
        deadline = time.monotonic() + 5
        while not large.get_state_set().contains(atspi.StateType.SHOWING):
            if time.monotonic() >= deadline:
                self.fail("the Size popup did not show Large")
            time.sleep(0.05)

        self.assertTrue(large.do_action(0))
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            selected = size.get_selected_child(0)
            if (selected is not None and selected.get_name() == "Large"
                    and not large.get_state_set().contains(atspi.StateType.SHOWING)):
                return
            time.sleep(0.05)
        self.fail("the Size popup did not close with Large selected")

    def find_window(self, desktop, process, title):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            self.assertIsNone(process.poll(), "the Shop fixture exited before it registered")
            for app in children(desktop):
                if app.get_process_id() == process.pid:
                    for window in children(app):
                        if window.get_name() == title:
                            return window
            time.sleep(0.05)
        self.fail(f"the Shop fixture did not register {title!r} on the accessibility bus")

    def tree(self, node):
        yield node
        for child in children(node):
            yield from self.tree(child)

    def check_details(self, desktop, process, shop, atspi):
        def press(name):
            button, = (node for node in self.tree(shop)
                       if node.get_name() == name and node.get_role() == atspi.Role.PUSH_BUTTON)
            self.assertEqual(button.get_n_actions(), 1)
            self.assertTrue(button.do_action(0))

        def has_label(window, name):
            return any(node.get_name() == name and node.get_role() == atspi.Role.LABEL
                       for node in self.tree(window))

        self.assertNotIn("Order details", {node.get_name() for node in children(shop.get_parent())})
        press("Show details")
        details = self.find_window(desktop, process, "Order details")
        self.assertTrue(has_label(details, "No order"))

        press("Add order")
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            if has_label(shop, "Enter a name") and has_label(details, "Enter a name"):
                return
            time.sleep(0.05)
        self.fail("the main and details windows did not both show the missing-name status")

    def check_preview(self, shop, atspi):
        load, = (node for node in self.tree(shop)
                 if node.get_name() == "Load preview" and node.get_role() == atspi.Role.PUSH_BUTTON)
        panel = load.get_parent()

        def labels():
            return {node.get_name() for node in children(panel)
                    if node.get_role() == atspi.Role.LABEL}

        self.assertNotIn("Preview ready", labels())
        self.assertIn("No order", labels())
        self.assertEqual(load.get_n_actions(), 1)
        self.assertTrue(load.do_action(0))
        deadline = time.monotonic() + 5
        while True:
            observed = labels()
            if "Preview ready" in observed:
                break
            if time.monotonic() >= deadline:
                self.fail("the preview did not become ready after the AT-SPI action")
            time.sleep(0.05)
        self.assertIn("No order", observed)

    def check_confirmation(self, shop, atspi):
        def press(window, name):
            button, = (node for node in self.tree(window)
                       if node.get_name() == name and node.get_role() == atspi.Role.PUSH_BUTTON)
            self.assertEqual(button.get_n_actions(), 1)
            self.assertTrue(button.do_action(0))

        def labels(window):
            return {node.get_name() for node in self.tree(window) if node.get_role() == atspi.Role.LABEL}

        def dialogs():
            return [window for window in children(shop.get_parent())
                    if window.get_role() in (atspi.Role.ALERT, atspi.Role.DIALOG)]

        def wait_for(condition, message):
            deadline = time.monotonic() + 5
            while not condition():
                if time.monotonic() >= deadline:
                    self.fail(message)
                time.sleep(0.05)

        self.assertFalse(dialogs())
        name, = (node for node in self.tree(shop)
                 if node.get_name() == "Name" and node.get_role() == atspi.Role.TEXT)
        self.assertTrue(name.set_text_contents("Sample"))

        for button, status in (("Cancel", "Enter a name"), ("Confirm", "Small for Sample")):
            with self.subTest(button=button):
                press(shop, "Add order")
                wait_for(dialogs, "Shop did not open a confirmation dialog")
                dialog, = dialogs()
                self.assertIn("Small for Sample", labels(dialog))
                press(dialog, button)
                wait_for(lambda: not dialogs(), f"{button} did not close the confirmation dialog")
                self.assertIn(status, labels(shop))

    def check_reset_menu(self, shop, details, atspi):
        def has_status(window, status):
            return any(node.get_name() == status and node.get_role() == atspi.Role.LABEL
                       for node in self.tree(window))

        self.assertTrue(has_status(details, "Small for Sample"))
        bar, = (node for node in self.tree(shop) if node.get_role() == atspi.Role.MENU_BAR)
        order, = (node for node in children(bar) if node.get_name() == "Order")
        reset, = (node for node in self.tree(order)
                  if node.get_name() == "Reset summary" and node.get_role() == atspi.Role.MENU_ITEM)
        self.assertEqual(order.get_n_actions(), 1)
        self.assertTrue(order.do_action(0))
        deadline = time.monotonic() + 5
        while not reset.get_state_set().contains(atspi.StateType.SHOWING):
            if time.monotonic() >= deadline:
                self.fail("the Order menu did not show Reset summary")
            time.sleep(0.05)
        self.assertEqual(reset.get_n_actions(), 1)
        self.assertTrue(reset.do_action(0))

        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            if has_status(shop, "No order") and has_status(details, "No order"):
                return
            time.sleep(0.05)
        self.fail("the Order menu did not reset the summary in both windows")

    def check_list_selection(self, shop, atspi):
        items, = (node for node in self.tree(shop)
                  if node.get_name() == "Items" and node.get_role() == atspi.Role.LIST_BOX)

        def has_label(node, name):
            return any(label.get_name() == name and label.get_role() == atspi.Role.LABEL
                       for label in self.tree(node))

        row, = (child for child in children(items) if has_label(child, "Item 60"))
        self.assertFalse(row.get_state_set().contains(atspi.StateType.SELECTED))
        self.assertTrue(items.select_child(row.get_index_in_parent()))
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            selected = items.get_selected_child(0) if items.get_n_selected_children() == 1 else None
            if selected is not None and has_label(selected, "Item 60") and has_label(shop, "Selected Item 60"):
                return
            time.sleep(0.05)
        self.fail("Shop did not select Item 60 and report it in the summary")


if __name__ == "__main__":
    unittest.main()
