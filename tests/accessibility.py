#!/usr/bin/python3
"""Read the terminal through AT-SPI from a separate process in a private bus."""
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile
import time

import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib

exe = Path(sys.argv[1] if len(sys.argv) > 1 else "build/ai-terminal-blood").resolve()


def wait(check):
    end = time.monotonic() + 6
    while time.monotonic() < end:
        while GLib.MainContext.default().iteration(False):
            pass
        try:
            if value := check():
                return value
        except GLib.Error:
            pass
        time.sleep(.04)
    raise AssertionError(f"no result from {check}")


def nodes(node):
    yield node
    for i in range(node.get_child_count()):
        if child := node.get_child_at_index(i):
            yield from nodes(child)


def find(role, name=None):
    desktop = Atspi.get_desktop(0)
    for i in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(i)
        if app and app.get_process_id() == child.pid:
            for node in nodes(app):
                if node.get_role() == role and (name is None or node.get_name() == name):
                    return node


changes = []


def event(e):
    if e.type.startswith("object:text-changed:insert"):
        changes.append(e.any_data)


def keyboard(*args):
    return sp.check_output(["xdotool", *args], text=True, timeout=4).strip()


def active():
    try:
        return keyboard("search", "--onlyvisible", "--name", "AI Terminal").splitlines()[-1]
    except (sp.CalledProcessError, IndexError):
        return None


with tempfile.TemporaryDirectory() as home:
    os.environ.pop("NO_AT_BRIDGE", None)
    os.environ.update(HOME=home, XDG_CONFIG_HOME=home, XDG_RUNTIME_DIR=home, XDG_STATE_HOME=home,
                      GTK_A11Y="1", LC_ALL="C.UTF-8", SHELL="/bin/bash", GDK_BACKEND="x11")
    launcher = next(p for p in ("/usr/libexec/at-spi-bus-launcher", "/usr/lib/at-spi2-core/at-spi-bus-launcher")
                    if Path(p).exists())
    with sp.Popen([launcher, "--launch-immediately", "--a11y=1", "--screen-reader=1"]) as bus:
        try:
            time.sleep(.35)
            Atspi.init()
            listener = Atspi.EventListener.new(event)
            listener.register("object:text-changed")
            cmd = r"printf 'alpha beta gamma\nsecond line\n\n\n\n\033[31mred \033[1;32mgreen \033[7mturned\033[0m ┌─┐ åäö\n'; read -r line"
            with sp.Popen([exe, "-e", "/bin/bash", "-c", cmd]) as child:
                try:
                    win = wait(active)
                    keyboard("windowfocus", "--sync", win)
                    term = wait(lambda: find(Atspi.Role.TERMINAL))
                    text = term.get_text_iface()
                    assert text is not None
                    expected = "alpha beta gamma\nsecond line\n\n\n\nred green turned ┌─┐ åäö\n"
                    wait(lambda: Atspi.Text.get_character_count(text) >= len(expected))
                    assert Atspi.Text.get_text(text, 0, -1) == expected
                    assert Atspi.Text.get_caret_offset(text) == len(expected)
                    assert term.get_state_set().contains(Atspi.StateType.FOCUSED)
                    changes.clear()
                    keyboard("type", "--delay", "50", "hej")
                    wait(lambda: "hej" in "".join(changes))
                    assert Atspi.Text.get_text(text, 0, -1) == expected + "hej"
                    plus = wait(lambda: find(Atspi.Role.PUSH_BUTTON, "New tab"))
                    assert plus.get_action_iface()
                    keyboard("key", "Return")
                    assert child.wait(4) == 0
                    print("AT-SPI: terminal text, Unicode caret, focus, typed changes and named buttons: ok")
                finally:
                    if child.poll() is None:
                        child.terminate()
            Atspi.exit()
        finally:
            bus.terminate()
