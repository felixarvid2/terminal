"""A pretend xdg-desktop-portal that says whether the desktop is light (2) or
dark (1): what is in the file, and again when it changes.

  dbus-run-session -- python3 tests/fake_portal.py FILE"""
import pathlib, sys

import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

NAME = "org.freedesktop.portal.Settings"
WHAT = ("org.freedesktop.appearance", "color-scheme")


class Portal(dbus.service.Object):
    def __init__(self, bus, path, file):
        super().__init__(bus, path)
        self.file, self.last = file, self.now(file)

    @staticmethod
    def now(file):
        return dbus.UInt32(int(file.read_text()), variant_level=1)

    @dbus.service.method(NAME, in_signature="ss", out_signature="v")
    def ReadOne(self, space, key):
        if (space, key) != WHAT:
            raise dbus.DBusException("no such setting", name="org.freedesktop.portal.Error.NotFound")
        return self.last

    @dbus.service.signal(NAME, signature="ssv")
    def SettingChanged(self, space, key, value):
        pass

    def look(self):
        now = self.now(self.file)
        if now != self.last:
            self.last = now
            self.SettingChanged(*WHAT, now)
        return True


DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
name = dbus.service.BusName("org.freedesktop.portal.Desktop", bus)
portal = Portal(bus, "/org/freedesktop/portal/desktop", pathlib.Path(sys.argv[1]))
GLib.timeout_add(100, portal.look)
print("ready", flush=True)
GLib.MainLoop().run()
