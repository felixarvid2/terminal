"""A window with something to drag out of it: files above, text below.

  python3 tests/drag.py ADDRESS... -- TEXT"""
import sys

# GTK takes "--" away when it is loaded.
at = sys.argv.index("--")
files, text = sys.argv[1:at], sys.argv[at + 1]

import gi
gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, Gtk

window = Gtk.Window(title="drag-source", decorated=False)
window.set_default_size(180, 200)
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, homogeneous=True)
for name, add, give in [
    ("files", Gtk.TargetList.add_uri_targets, lambda data: data.set_uris(files)),
    ("text", Gtk.TargetList.add_text_targets, lambda data: data.set_text(text, -1)),
]:
    part = Gtk.EventBox()
    part.add(Gtk.Label(label=name))
    part.drag_source_set(Gdk.ModifierType.BUTTON1_MASK, [], Gdk.DragAction.COPY)
    kinds = Gtk.TargetList.new([])
    add(kinds, 0)
    part.drag_source_set_target_list(kinds)
    part.connect("drag-data-get", lambda _w, _c, data, _i, _t, give=give: give(data))
    box.add(part)
window.add(box)
window.connect("destroy", Gtk.main_quit)
window.show_all()
Gtk.main()
