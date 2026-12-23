"""A local GTK fixture for testing Hands through AT-SPI."""

import sys


DRAG_TARGET = "application/x-spool-shop-order"
DRAG_ORDER = b"sample-order"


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
        content.pack_start(self.order_menu(), False, False, 0)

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

        content.pack_start(self.drag_area(), False, False, 0)

        scroll = gtk.ScrolledWindow()
        self.items = gtk.ListBox()
        self.items.get_accessible().set_name("Items")
        for number in range(1, 61):
            self.items.add(gtk.Label(label=f"Item {number}", margin=4))
        self.items.connect("row-selected", self.show_item)
        self.items.connect("row-activated", self.show_item)
        scroll.add(self.items)
        content.pack_start(scroll, True, True, 0)

        self.details = gtk.Button(label="Show details")
        self.details.connect("clicked", self.show_details)
        content.pack_start(self.details, False, False, 0)
        self.dialog = None
        self.second = None
        self.window.connect("destroy", self.close_children)

    def order_menu(self):
        gtk = self.gtk
        bar = gtk.MenuBar()
        order = gtk.MenuItem(label="Order")
        menu = gtk.Menu()
        reset = gtk.MenuItem(label="Reset summary")
        reset.connect("activate", lambda _item: self.set_status("No order"))
        menu.append(reset)
        order.set_submenu(menu)
        bar.append(order)
        return bar

    def drag_area(self):
        from gi.repository import Gdk

        gtk = self.gtk
        area = gtk.Box(spacing=8)
        self.drag_source = gtk.EventBox()
        self.drag_source.add(gtk.Label(label="Sample order", margin=4))
        self.drop_target = gtk.EventBox()
        self.drop_target.add(gtk.Label(label="Drop here", margin=4))
        area.pack_start(self.drag_source, True, True, 0)
        area.pack_start(self.drop_target, True, True, 0)
        targets = [gtk.TargetEntry.new(DRAG_TARGET, gtk.TargetFlags.SAME_APP, 0)]
        self.drag_source.drag_source_set(Gdk.ModifierType.BUTTON1_MASK, targets, Gdk.DragAction.COPY)
        self.drop_target.drag_dest_set(
            gtk.DestDefaults.MOTION | gtk.DestDefaults.HIGHLIGHT, targets, Gdk.DragAction.COPY
        )
        self.drag_source.connect("drag-data-get", self.drag_order)
        self.drop_target.connect("drag-drop", self.request_order)
        self.drop_target.connect("drag-data-received", self.receive_order)
        return area

    def drag_order(self, _source, _context, data, _info, _time):
        data.set(data.get_target(), 8, DRAG_ORDER)

    def request_order(self, widget, context, _x, _y, time):
        target = widget.drag_dest_find_target(context)
        if target is None:
            return False
        widget.drag_get_data(context, target, time)
        return True

    def receive_order(self, _target, context, _x, _y, data, _info, time):
        accepted = data.get_data() == DRAG_ORDER
        if accepted:
            self.set_status("Sample order dropped")
        self.gtk.drag_finish(context, accepted, False, time)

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
        if row is not None:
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
