"""A local GTK fixture for testing Hands through AT-SPI."""

import sys


def toolkit():
    import gi

    gi.require_version("Gtk", "3.0")
    from gi.repository import GLib, Gtk

    return Gtk, GLib


class Shop:
    def __init__(self, gtk, glib):
        self.gtk = gtk
        self.glib = glib
        self.window = gtk.Window(title="Shop", default_width=360, default_height=420)
        content = gtk.Box(orientation=gtk.Orientation.VERTICAL, spacing=8, margin=12)
        self.window.add(content)

        self.name = gtk.Entry()
        self.name.get_accessible().set_name("Name")
        self.name.set_placeholder_text("Name")
        content.pack_start(self.name, False, False, 0)
        self.size = gtk.ComboBoxText()
        self.size.get_accessible().set_name("Size")
        for size in ("Small", "Large"):
            self.size.append_text(size)
        self.size.set_active(0)
        content.pack_start(self.size, False, False, 0)
        self.add = gtk.Button(label="Add order")
        self.add.connect("clicked", self.add_order)
        content.pack_start(self.add, False, False, 0)
        self.status = gtk.Label(label="No order")
        content.pack_start(self.status, False, False, 0)

        self.load = gtk.Button(label="Load preview")
        self.load.connect("clicked", self.load_preview)
        content.pack_start(self.load, False, False, 0)
        self.preview = gtk.Label()
        content.pack_start(self.preview, False, False, 0)
        self.preview_timer = None

        scroll = gtk.ScrolledWindow()
        self.items = gtk.ListBox()
        self.items.get_accessible().set_name("Items")
        for number in range(1, 61):
            self.items.add(gtk.Label(label=f"Item {number}", margin=4))
        self.items.connect("row-activated", self.show_item)
        scroll.add(self.items)
        content.pack_start(scroll, True, True, 0)

        self.details = gtk.Button(label="Show details")
        self.details.connect("clicked", self.show_details)
        content.pack_start(self.details, False, False, 0)
        self.dialog = None
        self.second = None
        self.window.connect("destroy", self.close_children)

    def add_order(self, _button):
        if self.dialog is not None:
            self.dialog.present()
            return
        name = self.name.get_text().strip()
        if not name:
            self.set_status("Enter a name")
            return
        order = f"{self.size.get_active_text()} for {name}"
        gtk = self.gtk
        self.dialog = gtk.MessageDialog(
            transient_for=self.window, modal=True, destroy_with_parent=True,
            message_type=gtk.MessageType.QUESTION, text="Confirm order",
            secondary_text=order,
        )
        self.dialog.add_button("Cancel", gtk.ResponseType.CANCEL)
        self.dialog.add_button("Confirm", gtk.ResponseType.OK)

        def respond(dialog, response):
            if response == gtk.ResponseType.OK:
                self.set_status(order)
            dialog.destroy()

        self.dialog.connect("response", respond)
        self.dialog.connect("destroy", self.clear_dialog)
        self.dialog.show_all()

    def clear_dialog(self, _dialog):
        self.dialog = None

    def show_item(self, _list, row):
        self.set_status(f"Selected {row.get_child().get_text()}")

    def load_preview(self, _button):
        if self.preview_timer is not None:
            return
        self.load.set_sensitive(False)
        self.preview.set_text("Loading…")
        self.preview_timer = self.glib.timeout_add(2000, self.finish_preview)

    def finish_preview(self):
        self.preview_timer = None
        self.preview.set_text("Preview ready")
        self.load.set_sensitive(True)
        return False

    def set_status(self, label):
        self.status.set_text(label)
        if self.second is not None:
            self.second.get_child().set_text(label)

    def show_details(self, _button):
        if self.second is None:
            self.second = self.gtk.Window(title="Order details", default_width=220, default_height=100)
            self.second.add(self.gtk.Label(label=self.status.get_text()))
            self.second.connect("destroy", self.clear_second)
            self.second.show_all()
        else:
            self.second.present()

    def clear_second(self, _window):
        self.second = None

    def close_children(self, _window):
        if self.preview_timer is not None:
            self.glib.source_remove(self.preview_timer)
            self.preview_timer = None
        if self.second is not None:
            self.second.destroy()


def main():
    try:
        gtk, glib = toolkit()
    except (ImportError, ValueError) as error:
        print(f"The Shop fixture needs Python PyGObject and GTK 3: {error}", file=sys.stderr)
        return 1
    if not gtk.init_check()[0]:
        print("The Shop fixture needs a display.", file=sys.stderr)
        return 1
    shop = Shop(gtk, glib)
    shop.window.connect("destroy", lambda _window: gtk.main_quit())
    shop.window.show_all()
    gtk.main()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
