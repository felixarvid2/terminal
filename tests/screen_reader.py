"""What a screen reader is told of the window, over AT-SPI. For tests/window.py.

  python3 tests/screen_reader.py

Every line on stdin is a question; the answer is a line of JSON."""
import json, sys

import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib

heard = []


def on_event(e):
    try:
        if e.type.startswith("object:text-changed"):
            heard.append([e.type.removeprefix("object:"), e.any_data])
        elif e.type.startswith("object:announcement"):
            heard.append(["said", e.any_data])
        elif e.type.startswith("object:state-changed:focused") and e.detail1:
            heard.append(["focus", e.source.get_name()])
    except GLib.Error:
        pass


def window():
    desktop = Atspi.get_desktop(0)
    for i in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(i)
        if app and app.get_toolkit_name() == "ai-terminal" and app.get_child_count():
            return app.get_child_at_index(0)
    return None


def walk(node, depth=0):
    yield node, depth
    for i in range(min(node.get_child_count(), 200)):
        if child := node.get_child_at_index(i):
            yield from walk(child, depth + 1)


def described(node):
    states = node.get_state_set()
    out = {"role": node.get_role_name(), "name": node.get_name()}
    if about := node.get_description():
        out["description"] = about
    if text := node.get_text_iface():
        n = Atspi.Text.get_character_count(text)
        out |= {"text": Atspi.Text.get_text(text, 0, n), "caret": Atspi.Text.get_caret_offset(text)}
    for s in ("FOCUSED", "CHECKED", "SELECTED"):
        if states.contains(getattr(Atspi.StateType, s)):
            out[s.lower()] = True
    return out


def answer(question):
    word, _, rest = question.partition(" ")
    if word == "heard":
        out = heard[:]
        heard.clear()
        return out
    if not (w := window()):
        return None
    for node, _ in walk(w):
        if word == "press" and node.get_name() == rest and (action := node.get_action_iface()):
            return Atspi.Action.do_action(action, 0)
    return [described(node) for node, _ in walk(w)] if word == "tree" else None


Atspi.init()
listener = Atspi.EventListener.new(on_event)
for kind in ("object:text-changed", "object:announcement", "object:state-changed:focused"):
    listener.register(kind)


def on_line(channel, condition):
    line = sys.stdin.readline()
    if not line:
        Atspi.event_quit()
        return False
    try:
        out = answer(line.strip())
    except GLib.Error as e:
        out = {"error": str(e)}
    print(json.dumps(out), flush=True)
    return True


GLib.io_add_watch(0, GLib.IO_IN | GLib.IO_HUP, on_line)
Atspi.event_main()
