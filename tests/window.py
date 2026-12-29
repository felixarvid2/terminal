"""The program in a real window, with a mouse and a keyboard, in X11 (Vulkan,
OpenGL and the processor) and in Wayland (weston, and KDE's KWin). All on
displays of their own.

  python3 tests/window.py target/debug/ai-terminal [DIRECTORY] [NAME...]

Pictures of what went wrong are left in DIRECTORY. NAME: x11, gl, wayland, cpu,
cpu-wayland, kwin.
Needs Xvfb, xdotool, xclip, ImageMagick, weston, kwin_wayland, wl-clipboard, dbus-daemon,
python3-dbus, python3-gi, at-spi2-core, gir1.2-atspi-2.0, gir1.2-gtk-3.0, websockets for Python, the font Fira Code, and a Vulkan and OpenGL driver
(mesa's do without a card). After a wanted change of looks:
UPDATE=1 python3 tests/window.py ... x11"""
import contextlib, json, os, pathlib, shutil, socket, subprocess, sys, tempfile, threading, time, traceback

HERE = pathlib.Path(__file__).resolve().parent
# How it is drawn, and on what: with Vulkan or OpenGL, or by the processor.
KINDS = {"x11": "vulkan", "gl": "gl", "wayland": "vulkan", "cpu": "cpu", "cpu-wayland": "cpu", "kwin": "cpu"}
# What the program in the terminal does: it shows this, and writes down what is
# typed. Every test begins with a new window.
# It claims to take pastes as one thing, as a file shown with cat can, but reads lines.
SCRIPT = r"""printf '\033[?2004h'; printf 'alpha beta gamma\nsecond line\n\n\n\n\033[31mred \033[1;32mgreen \033[7mturned\033[0m \342\224\214\342\224\200\342\224\220 \303\245\303\244\303\266\n'
touch "$OUT.ready"
while IFS= read -r line; do printf '%s\n' "$line" >> "$OUT"; done"""


class Failed(Exception):
    pass


def until(what, check, seconds=15):
    end = time.monotonic() + seconds
    while not (got := check()):
        if time.monotonic() > end:
            raise Failed(what)
        time.sleep(0.05)
    return got


class Desk:
    """A display, and the program on it."""

    def __init__(self, kind, exe):
        self.kind, self.exe = kind, exe
        self.wayland = kind.endswith("wayland") or kind == "kwin"
        # In weston every window covers the display, and has no header.
        self.kiosk = self.wayland and kind != "kwin"
        self.dir = pathlib.Path(tempfile.mkdtemp(prefix=f"ai-terminal-{kind}-"))
        self.children, self.app = [], None
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(("XDG_", "WAYLAND_", "LC_", "AI_"))}
        run = self.dir / "run"
        run.mkdir(mode=0o700)
        self.env |= {"HOME": str(self.dir), "XDG_RUNTIME_DIR": str(run), "LANG": "C.UTF-8", "OUT": str(self.dir / "out"),
                     "WINIT_X11_SCALE_FACTOR": "1", "XDG_CONFIG_HOME": str(self.dir / "config"), "XDG_STATE_HOME": str(self.dir / "state")}
        try:
            self.begin()
        except BaseException:
            self.end()
            raise

    def begin(self):
        # Xvfb picks a free number and tells which. Without -noreset it begins
        # again when the last program leaves, and nobody can come in meanwhile.
        r, w = os.pipe()
        self.start(["Xvfb", "-displayfd", str(w), "-screen", "0", "1000x700x24", "-nolisten", "tcp", "-noreset"], pass_fds=[w])
        os.close(w)
        with os.fdopen(r) as f:
            self.env["DISPLAY"] = ":" + f.readline().strip()
        if self.kind == "kwin":
            self.kwin()
        elif self.wayland:
            self.start(["weston", "--backend=x11", "--shell=kiosk", "--socket=test", "--width=1000", "--height=700", "--idle-time=0"])
            until("weston did not start", (self.dir / "run/test").exists)
            self.window = until("weston has no window", lambda: self.x("search", "--onlyvisible", "--class", "weston").split())[0]
            self.x("windowmove", self.window, "0", "0", "windowfocus", self.window)
            self.env["WAYLAND_DISPLAY"] = "test"

    def kwin(self):
        """KDE's, with the windows where they are in X11."""
        rules = [("ai-terminal", "lfs.ainative.Terminal", "0,0"), ("drag", "drag", "810,50")]
        d = self.dir / "config"
        d.mkdir()
        (d / "kwinrulesrc").write_text(f"[General]\ncount={len(rules)}\nrules={','.join(r[0] for r in rules)}\n" + "".join(
            f"[{name}]\nDescription={name}\nwmclass={app}\nwmclassmatch=2\nposition={at}\npositionrule=3\n" for name, app, at in rules))
        with bus(self, stays=True):
            # Drawn by the processor: OpenGL here needs more than Xvfb has.
            self.start(["env", "KWIN_COMPOSE=Q", "kwin_wayland", "--x11-display", self.env["DISPLAY"], "--socket", "test", "--width", "1000", "--height", "700", "--no-lockscreen", "--no-global-shortcuts"])
        until("KWin did not start", (self.dir / "run/test").exists)
        # Beside the root window. It is not found by its name.
        until("KWin has no window", lambda: self.x("search", "--onlyvisible", "--name", ".*").split()[1:])
        self.env["WAYLAND_DISPLAY"] = "test"

    def start(self, argv, **more):
        log = open(self.dir / f"{pathlib.Path(argv[0]).name}.log", "ab")
        p = subprocess.Popen(argv, env=self.env, stdin=subprocess.DEVNULL, stdout=log, stderr=log, **more)
        self.children.append(p)
        return p

    def x(self, *argv):
        return subprocess.run(["xdotool", *map(str, argv)], env=self.env, capture_output=True, text=True, timeout=20).stdout

    def configure(self, terminal="", font="", colors=""):
        d = self.dir / "config/ai-terminal"
        d.mkdir(parents=True, exist_ok=True)
        new = d / "new"
        new.write_text(f'[terminal]\n{terminal}\n[gpu]\napi = "{KINDS[self.kind]}"\n[window]\nwidth = 800.0\nheight = 500.0\nhide_mouse = false\n[font]\n{font}\n[colors]\n{colors}\n[keys]\n"f5" = "select-all"\n')
        new.rename(d / "config.toml")

    def open(self, **env):
        """The program, with something to look at in it."""
        out = pathlib.Path(self.env["OUT"])
        for p in (out, out.with_suffix(".ready")):
            p.unlink(missing_ok=True)
        # The mouse is somewhere else.
        self.x("mousemove", 990, 690)
        self.env |= env
        self.app = self.start([self.exe, "-e", "bash", "-c", SCRIPT])
        for k in env:
            del self.env[k]
        if not env:
            until("the program in the terminal did not start", lambda: self.alive() and out.with_suffix(".ready").exists())
            if not self.wayland:
                w = until("no window", lambda: self.x("search", "--onlyvisible", "--classname", "ai-terminal").split())[-1]
                self.x("windowmove", "--sync", w, 0, 0)
                self.x("windowfocus", "--sync", w)
            self.settled()

    def alive(self):
        if self.app.poll() is not None:
            raise Failed(f"the program ended with {self.app.returncode}")
        return True

    def close(self):
        if self.app and self.app.poll() is None:
            self.app.terminate()
            self.app.wait(10)
        self.app = None
        # What was running in it goes on, but not here.
        for line in self.left():
            self.start([self.exe, "--end", line.split("\t")[0]]).wait(20)

    def left(self):
        """What is in the background."""
        return subprocess.run([self.exe, "--list"], env=self.env, capture_output=True, text=True, timeout=20).stdout.splitlines()

    def end(self):
        for p in reversed(self.children):
            if p.poll() is None:
                p.terminate()
        for p in self.children:
            try:
                p.wait(5)
            except subprocess.TimeoutExpired:
                p.kill()
        shutil.rmtree(self.dir, ignore_errors=True)

    def picture(self, name="now"):
        path = self.dir / f"{name}.png"
        subprocess.run(["import", "-window", "root", "-depth", "8", path], env=self.env, check=True, timeout=20)
        return path

    def settled(self):
        """The picture, when it has stopped changing and there is something in it."""
        last = [None]

        def same():
            self.alive()
            now = self.picture().read_bytes(), self.colors()
            before, last[0] = last[0], now
            return before == now and now[1] > 20
        until("nothing is drawn, or it never stops", same)

    def color(self, x, y):
        self.alive()
        out = subprocess.run(["convert", self.picture(), "-format", f"%[hex:p{{{x},{y}}}]", "info:"], capture_output=True, text=True, check=True).stdout
        return "#" + out[:6]

    def colors(self):
        return int(subprocess.run(["identify", "-format", "%k", self.dir / "now.png"], capture_output=True, text=True, check=True).stdout)

    # ---- The user

    def at(self, column, row):
        """The middle of a cell. In weston's kiosk the window has no header."""
        return round(1 + 8 * column + 4), round((2 if self.kiosk else 50) + 18 * row + 9)

    def drag(self, start, end):
        self.x("mousemove", *self.at(*start), "mousedown", 1)
        middle = [(a + b) // 2 for a, b in zip(self.at(*start), self.at(*end))]
        for p in (middle, self.at(*end)):
            time.sleep(0.05)
            self.x("mousemove", *p)
        time.sleep(0.05)
        self.x("mouseup", 1)

    def click(self, cell, times=1, button=1):
        # So that it is not taken for one more click in the same place.
        time.sleep(0.5)
        self.x("mousemove", *self.at(*cell), "click", "--repeat", times, "--delay", 60, button)

    def written(self):
        p = pathlib.Path(self.env["OUT"])
        return p.read_text() if p.exists() else ""

    def clipboard(self, primary=False):
        argv = ["wl-paste", "-n", *["-p"] * primary] if self.wayland else ["xclip", "-o", "-selection", "primary" if primary else "clipboard"]
        try:
            return subprocess.run(argv, env=self.env, capture_output=True, text=True, timeout=5).stdout
        except subprocess.TimeoutExpired:
            return "(no answer)"

    def give(self, text, primary=False):
        """Another program copies something."""
        # Otherwise wl-copy asks xdg-mime, for which control characters are no text.
        argv = ["wl-copy", "-t", "text/plain", *["-p"] * primary] if self.wayland else ["xclip", "-selection", "primary" if primary else "clipboard"]
        subprocess.run(argv, env=self.env, input=text, text=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=10, check=True)
        self.expect(text, primary)

    def expect(self, text, primary=False):
        # Weston has no primary selection.
        if primary and self.kiosk:
            return
        got = [None]

        def same():
            got[0] = self.clipboard(primary)
            return got[0] == text
        try:
            until("", same, 5)
        except Failed:
            raise Failed(f"{'primary' if primary else 'clipboard'}: {got[0]!r}, not {text!r}") from None


# ---- The tests

def looks(d):
    d.open()
    compare(d, "window")
    # Another theme, as soon as the settings are saved.
    d.configure(colors='theme = "light"')
    until("the light theme did not come", lambda: d.color(300, 300) == "#EFF1F5", 5)
    # When it has been said that the settings have been read.
    until("the message stays", lambda: d.color(400, 466) == "#EFF1F5", 10)
    compare(d, "window-light")


def compare(d, name):
    # In weston there is no header, and nothing to compare with.
    if d.kiosk:
        return
    want = HERE / f"{name}.png"
    got = d.picture("looks")
    if os.environ.get("UPDATE"):
        shutil.copy(got, want)
    # Mesa's OpenGL has no transparent windows in X11, and so no round corners.
    part = ["-crop", "800x476+0+12"] if d.kind == "gl" else []
    # Drivers round differently; letters that move or change are far more.
    r = subprocess.run(["compare", *part, "-metric", "AE", "-fuzz", "12%", want, got, d.dir / "difference.png"], capture_output=True, text=True)
    n = float(r.stderr.split()[0])
    if n > 40:
        raise Failed(f"{n:.0f} pixels are not as in tests/{name}.png")


def follows_the_desktop(d):
    """Light or dark, as xdg-desktop-portal says, and themes in files."""
    says = d.dir / "portal"
    says.write_text("2")
    with bus(d):
        portal = d.start([python_with("dbus", "gi"), str(HERE / "fake_portal.py"), str(says)])
        log = d.dir / f"{pathlib.Path(portal.args[0]).name}.log"
        until("no portal", lambda: "ready" in log.read_text())
        d.configure(colors='theme = "system"\nwhen_dark = "mine"')
        d.open()
        until("not light like the desktop", lambda: d.color(300, 300) == "#EFF1F5", 5)
        themes = d.dir / "config/ai-terminal/themes"
        themes.mkdir()
        time.sleep(0.2)
        (themes / "mine.toml").write_text("background = '#102030'\n")
        says.write_text("1")
        until("not dark like the desktop", lambda: d.color(300, 300) == "#102030", 5)
        (themes / "mine.toml").write_text("background = '#203040'\n")
        until("the theme's file is not read again", lambda: d.color(300, 300) == "#203040", 5)


@contextlib.contextmanager
def bus(d, stays=False):
    """A D-Bus session of its own."""
    path = d.dir / "bus"
    path.unlink(missing_ok=True)
    daemon = d.start(["dbus-daemon", "--session", "--nofork", "--address", f"unix:path={path}"])
    until("no dbus", path.exists)
    d.env["DBUS_SESSION_BUS_ADDRESS"] = f"unix:path={path}"
    try:
        yield
    finally:
        del d.env["DBUS_SESSION_BUS_ADDRESS"]
        if not stays:
            daemon.terminate()


def settings(d):
    """Changed in the window, written in the file, and nothing else in it."""
    d.configure(terminal="# mine", colors='theme = "dark" # my own')
    d.open()
    file = d.dir / "config/ai-terminal/config.toml"
    before = file.read_text()
    d.x("key", "ctrl+comma")
    time.sleep(0.3)
    d.x("key", "Right")
    until("the theme was not written", lambda: file.read_text() == before.replace('"dark" #', '"light" #'))
    # The background, below what the settings cover.
    until("the theme was not changed", lambda: d.color(3, 480 if not d.kiosk else 690) != "#1E1E2E", 5)
    d.x("key", "Down", "Down", "Right")
    until("the size was not written", lambda: "size = 11.5" in file.read_text())
    d.x("key", "End", "Return")
    time.sleep(0.3)
    d.x("type", "still here")
    d.x("key", "Return")
    until("the keys do not go back to the terminal", lambda: d.written() == "still here\n", 5)


def buttons(d):
    """All with the keyboard. Without a header there is the menu instead."""
    d.open()
    d.x("key", "ctrl+shift+f")
    time.sleep(0.2)
    d.x("type", "--delay", 20, "line")
    # Backwards from the field: past the buttons in the header, if there are
    # any, to the panel's.
    d.x("key", "Tab")
    time.sleep(0.2)
    ring = d.picture("ring").read_bytes()
    d.x("key", "Tab")
    until("the ring does not move", lambda: d.picture().read_bytes() != ring, 5)
    # .* older newer close: the search is gone, and the keys are the terminal's.
    d.x("key", "Tab", "Tab", "Return")
    time.sleep(0.3)
    d.x("type", "typed")
    d.x("key", "Return")
    until("the search was not closed", lambda: d.written() == "typed\n", 5)
    d.x("key", "ctrl+shift+b", "Escape")
    d.x("type", "more")
    d.x("key", "Return")
    until("Escape does not go back", lambda: d.written() == "typed\nmore\n", 5)


def screen_reader(d):
    """What is written, where the keyboard is, and pressing buttons."""
    launcher = next((p for p in map(pathlib.Path, ("/usr/libexec/at-spi-bus-launcher", "/usr/lib/at-spi2-core/at-spi-bus-launcher")) if p.exists()), None)
    if not launcher:
        raise Failed("at-spi2-core is not installed")
    with bus(d):
        d.start([launcher, "--launch-immediately", "--a11y=1", "--screen-reader=1"])
        d.open()
        with open(d.dir / "reader.log", "ab") as log:
            reader = subprocess.Popen([python_with("gi"), HERE / "screen_reader.py"], env=d.env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log, text=True)
        d.children.append(reader)

        def ask(question):
            reader.stdin.write(question + "\n")
            reader.stdin.flush()
            return json.loads(reader.stdout.readline())

        def named(name):
            return next((n for n in ask("tree") or [] if isinstance(n, dict) and n["name"] == name), None)

        heard = []

        def hears(what, check):
            def look():
                heard.extend(ask("heard"))
                return any(check(kind, text) for kind, text in heard)
            try:
                until("", look, 5)
            except Failed:
                raise Failed(f"{what} is not heard: {heard} {ask('tree')}") from None
            heard.clear()

        terminal = until("the reader sees no terminal", lambda: next((n for n in ask("tree") or [] if n["role"] == "terminal"), None))
        text = "alpha beta gamma\nsecond line\n\n\n\nred green turned ┌─┐ åäö\n"
        if not terminal["text"].startswith(text) or terminal["caret"] != len(text) or not terminal.get("focused"):
            raise Failed(f"the reader sees {terminal}")
        ask("heard")
        d.x("type", "--delay", 30, "hej")
        d.x("key", "Return")
        hears("what is typed", lambda kind, text: kind.startswith("text-changed:insert") and "h" in text)
        d.x("key", "ctrl+shift+b")
        hears("the button", lambda kind, text: [kind, text] == ["focus", "Menu" if d.kiosk else "New tab"])
        d.x("key", "Escape", "ctrl+comma")
        hears("the setting", lambda kind, text: [kind, text] == ["focus", "Colours"])
        d.x("key", "Escape")
        if d.kiosk:
            d.x("key", "ctrl+shift+b")
        else:
            until("the menu's button cannot be pressed", lambda: ask("press The main menu"), 5)
        d.x("key", "Down")
        hears("the menu", lambda kind, text: [kind, text] == ["focus", "Larger text"])
        d.x("key", "Escape")
        until("the window does not come back", lambda: named("The main menu") or d.kiosk and named("bash"), 5)


def the_agent(d):
    """Marks and copies an answer, looks at a question before it is sent, and
    goes on with the conversation when goose has been started again."""
    log = d.dir / "goose.txt"
    log.write_text("")
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    (d.dir / "agent.toml").write_text(f"[goose]\nport = {port}\n")
    more = {"AI_AGENT_CONFIG": str(d.dir / "agent.toml"), "AI_ACP_SECRET": "test"}
    goose = [python_with("websockets"), str(HERE / "fake_goose.py"), "--port", str(port), "--log", str(log), "--state", str(d.dir / "goose.json")]
    d.env |= more
    try:
        running = d.start(goose)
        until("no goose", lambda: subprocess.run([d.exe, "--check"], env=d.env, capture_output=True).returncode == 0)
        d.open()
        d.x("key", "ctrl+shift+a")
        time.sleep(0.3)
        d.x("type", "--delay", 20, "forsta fragan")
        # With all that goes along, and one word more.
        d.x("key", "ctrl+Return")
        time.sleep(0.3)
        d.x("type", "--delay", 20, "Extra ")
        d.x("key", "Return")
        until("the question was not sent", lambda: "0 before: Extra forsta fragan" in log.read_text())
        time.sleep(1.5)
        d.settled()
        # The panel is the right part, and the answer's last line of code is
        # above its buttons: the user would drag over all of it.
        w, h = (1000, 700) if d.kiosk else (800, 500)
        d.x("mousemove", w - 30, h - 150, "mousedown", 1)
        for y in (h // 2, 150, 110):
            time.sleep(0.1)
            d.x("mousemove", w - 385, y)
        time.sleep(0.1)
        d.x("mouseup", 1)
        until("the answer was not copied", lambda: "rm -rf ~/finns" in d.clipboard())
        if "- Stavade du fel?" not in d.clipboard():
            raise Failed(f"copied: {d.clipboard()!r}")

        running.terminate()
        running.wait(5)
        time.sleep(0.5)
        d.start(goose)
        until("the session was not opened again", lambda: "load: s" in log.read_text(), 15)
        time.sleep(0.5)
        d.x("type", "--delay", 20, "andra fragan")
        d.x("key", "Return")
        # The question and the answer from before.
        until("the conversation did not go on", lambda: "2 before: andra fragan" in log.read_text())
    finally:
        for k in more:
            del d.env[k]


def python_with(*modules):
    """The one that runs this, or one of the system's."""
    pythons = [sys.executable, *sorted(map(str, pathlib.Path("/usr/bin").glob("python3*[0-9]")))]
    return next(p for p in pythons if subprocess.run([p, "-c", f"import {', '.join(modules)}"], capture_output=True).returncode == 0)


def ligatures(d):
    pictures = []
    for on in ("false", "true"):
        d.configure(font=f'family = "Fira Code"\nligatures = {on}')
        d.open()
        d.x("type", "--delay", 20, "a => b != c")
        d.settled()
        pictures.append(d.picture(f"ligatures-{on}").read_bytes())
        d.close()
    if pictures[0] == pictures[1]:
        raise Failed("=> is drawn as before")


def marking_copies(d):
    d.open()
    d.give("before")
    d.click((3, 0))
    d.drag((0, 2), (20, 3))
    time.sleep(0.3)
    d.expect("before")
    d.drag((0, 0), (10, 0))
    # From the middle of the first cell to the middle of the last one.
    until("nothing was marked", lambda: d.clipboard() != "before", 5)
    got = d.clipboard()
    if got not in ("alpha beta", "lpha beta ", "lpha beta", "alpha beta "):
        raise Failed(f"dragging gave {got!r}")
    d.click((7, 0), 2)
    d.expect("beta")
    d.expect("beta", primary=True)
    d.click((7, 1), 3)
    d.expect("second line\n")
    d.x("key", "F5")
    until("select-all did not copy", lambda: d.clipboard().startswith("alpha beta gamma\nsecond line\n"), 5)


def marking_need_not_copy(d):
    d.open()
    d.give("before")
    # The settings count as soon as they are saved.
    d.configure("copy_on_select = false")
    time.sleep(0.5)
    d.click((7, 0), 2)
    d.expect("beta", primary=True)
    d.expect("before")
    d.x("key", "ctrl+shift+c")
    d.expect("beta")


def pasting(d):
    d.open()
    d.give("från ett annat program")
    d.x("key", "ctrl+shift+v")
    d.x("key", "Return")
    until("ctrl+shift+v did not paste", lambda: d.written() == "från ett annat program\n", 5)
    # A whole line would run at once here: it asks first. Control characters
    # would rub out what is seen.
    d.give("en\x15 hel\x7f rad\n")
    d.x("key", "ctrl+shift+v")
    time.sleep(0.5)
    if d.written().count("\n") != 1:
        raise Failed("a whole line was pasted without a question")
    d.x("key", "Return")
    until("the line did not come", lambda: d.written() == "från ett annat program\nen hel rad\n", 5)
    if d.kiosk:
        return
    d.give("the middle button", primary=True)
    d.click((30, 8), button=2)
    d.x("key", "Return")
    until("the middle button did not paste", lambda: d.written().endswith("\nthe middle button\n"), 5)


def dragging(d):
    """Files and text from another window. Weston shows one at a time."""
    if d.kiosk:
        return
    d.open()
    # The last one would press Enter: it is left out.
    files = [d.dir / name for name in ("vanlig.txt", "en fil på it's.txt", "en\nreboot\n")]
    [f.touch() for f in files]
    source = d.start([python_with("gi"), str(HERE / "drag.py"), *[f.as_uri() for f in files], "--", "text"])
    if not d.wayland:
        w = until("no window to drag from", lambda: d.x("search", "--onlyvisible", "--name", "drag-source").split())[-1]
        d.x("windowmove", "--sync", w, 810, 50)
    until("nothing to drag", lambda: d.color(900, 60) != "#000000")
    d.settled()

    def drag(y):
        d.x("mousemove", 900, y)
        time.sleep(0.2)
        d.x("mousedown", 1)
        for x in (880, 850, 700, 500, 420, 400):
            time.sleep(0.1)
            d.x("mousemove", x, 300)
        time.sleep(0.4)
        d.x("mouseup", 1)
        time.sleep(0.7)
        if not d.wayland:
            d.x("windowfocus", "--sync", d.x("search", "--onlyvisible", "--classname", "ai-terminal").split()[-1])

    try:
        drag(80)
        if d.written():
            raise Failed(f"a file's name pressed Enter: {d.written()!r}")
        d.x("key", "Return")
        want = f"{files[0]} '{d.dir}/en fil på it'\\''s.txt' \n"
        until(f"the files: {d.written()!r}", lambda: d.written() == want, 5)
        # In X11 winit knows only of files.
        if d.wayland:
            drag(200)
            d.x("key", "Return")
            until(f"the text: {d.written()!r}", lambda: d.written() == want + "text\n", 5)
    finally:
        source.terminate()


FAKE_SSH = r"""#!/bin/bash
# In the place of ssh: "the server" is a bash here with a home of its own.
if [[ $1 == -G ]]; then echo "sessiontype default"; exit; fi
echo "$PWD ${@:1:$#-1} dir=$AIT_SSH_DIRECTORY" >> "$OUT.ssh"
exec -a ssh python3 -c '
import os, pty, sys
home = os.environ["HOME"] + "/server"
os.makedirs(home, exist_ok=True)
[os.environ.pop(k) for k in list(os.environ) if k.startswith("AIT_")]
os.environ |= {"HOME": home, "SHELL": "/bin/bash"}
sys.exit(os.waitstatus_to_exitcode(pty.spawn(["sh", "-c", sys.argv[-1]])))' "$@"
"""


def over_ssh(d):
    """A shell on a server, and one more on the same."""
    d.configure(terminal='ssh_integration = true\nshell = ["/bin/bash"]')
    out = pathlib.Path(d.env["OUT"])
    calls = pathlib.Path(f"{out}.ssh")
    for p in (out, calls):
        p.unlink(missing_ok=True)
    (d.dir / "bin").mkdir(exist_ok=True)
    (d.dir / "bin/ssh").write_text(FAKE_SSH)
    (d.dir / "bin/ssh").chmod(0o755)
    (d.dir / ".bashrc").write_text("PS1='here> '\n")
    path = d.env["PATH"]
    d.env["PATH"] = f"{d.dir}/bin:{path}"
    try:
        d.app = d.start([d.exe])
    finally:
        d.env["PATH"] = path
    if not d.wayland:
        w = until("no window", lambda: d.x("search", "--onlyvisible", "--classname", "ai-terminal").split())[-1]
        d.x("windowfocus", "--sync", w)
    d.settled()

    def says(command, text):
        out.unlink(missing_ok=True)
        d.x("type", "--delay", 8, command + ' > "$OUT"')
        d.x("key", "Return")
        until(f"{command}: {d.written()!r}, not {text!r}", lambda: d.written() == text + "\n", 8)

    d.x("type", "--delay", 8, "ssh -p 22 me@web1")
    d.x("key", "Return")
    until("ssh was not started", calls.exists, 8)
    d.settled()
    says("cd /usr; echo ~", str(d.dir / "server"))
    # What is copied is the output there: the marks work.
    d.x("type", "--delay", 8, "echo over there")
    d.x("key", "Return")
    d.settled()
    d.x("key", "ctrl+shift+alt+c")
    d.expect("over there")
    d.x("key", "ctrl+shift+p")
    d.x("type", "--delay", 8, "same server tab")
    time.sleep(0.3)
    d.x("key", "Return")
    until("no other tab came", lambda: calls.read_text().count("-p 22 -- me@web1 dir=\n") == 2, 8)
    d.settled()
    says("echo $PWD ~", f"/usr {d.dir}/server")


# Red and blue, a tenth of a second each. A line: it goes out of sight.
FILM = r"""film() { printf '\033_Ga=%s,i=1,q=2,f=24,s=1,v=1,%s;%s\033\\' "$@"; }
film T c=40,r=10 /wAA; film f z=100 AAD/
printf '\033_Ga=a,i=1,r=1,z=100,s=3\033\\'
read -r line; seq 100; read -r line"""


def films(d):
    """Pictures that move, only while they are seen."""
    d.env["AI_TERMINAL_TRACE"] = "1"
    try:
        d.app = d.start([d.exe, "-e", "bash", "-c", FILM])
    finally:
        del d.env["AI_TERMINAL_TRACE"]
    log = d.dir / "ai-terminal.log"

    def drawn(seconds):
        """How many times the window is drawn."""
        before = log.read_text().count("frame:")
        time.sleep(seconds)
        return log.read_text().count("frame:") - before

    def both():
        seen = set()
        until(f"the film stands still: {seen}", lambda: seen.add(d.color(*d.at(20, 4))) or {"#FF0000", "#0000FF"} <= seen)
        # Ten in a second, and not many more. Slow computers make fewer.
        if not 4 <= (n := drawn(1.5)) <= 22:
            raise Failed(f"drawn {n} times in 1.5 s, not about 15")

    def still(what):
        time.sleep(1)
        if (n := drawn(1.5)) > 1:
            raise Failed(f"{what}: drawn {n} times in 1.5 s")

    both()
    if not d.wayland:
        w = until("no window", lambda: d.x("search", "--onlyvisible", "--classname", "ai-terminal").split())[-1]
        d.x("windowfocus", "--sync", w)
    d.x("key", "Return")
    still("above the window")
    d.x("key", "shift+Prior", "shift+Prior", "shift+Prior", "shift+Prior", "shift+Prior", "shift+Prior")
    both()


def sets(d):
    """Tabs saved under a name, and opened again with what ran in them."""
    d.configure(terminal='shell = ["/bin/bash"]')
    (d.dir / ".bashrc").write_text("PS1='here> '\n")
    (d.dir / "kod").mkdir(exist_ok=True)
    folder = d.dir / "config/ai-terminal/sets"
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir()
    out = pathlib.Path(d.env["OUT"])
    out.unlink(missing_ok=True)
    (folder / "work.toml").write_text("""[[tab]]
name = "koden"
part = 0.3
beside = [
  { cwd = "~/kod", command = "pwd >> $OUT; sleep 1000" },
  { cwd = "/usr" },
]

[[tab]]
command = "echo two >> $OUT"
""")

    def begin():
        d.app = d.start([d.exe, "--set", "work"])
        if not d.wayland:
            w = until("no window", lambda: d.x("search", "--onlyvisible", "--classname", "ai-terminal").split())[-1]
            d.x("windowfocus", "--sync", w)
        d.settled()

    def save(name):
        d.x("key", "ctrl+shift+p")
        d.x("type", "--delay", 8, "save the tabs")
        time.sleep(0.3)
        d.x("key", "Return")
        time.sleep(0.3)
        d.x("key", "ctrl+a")
        d.x("type", "--delay", 8, name)
        d.x("key", "Return")

    def ran():
        return sorted(d.written().split()) == sorted([str(d.dir / "kod"), "two"])

    begin()
    until(f"the commands did not run: {d.written()!r}", ran, 8)
    save("again")
    until("nothing was saved", (folder / "again.toml").exists, 8)
    text = (folder / "again.toml").read_text()
    for part in ('name = "koden"', "part = 0.30", 'cwd = "~/kod", command = "pwd >> $OUT; sleep 1000"', '{ cwd = "/usr" }'):
        if part not in text:
            raise Failed(f"no {part} in\n{text}")
    if "echo two" in text:
        raise Failed(f"a command that has ended:\n{text}")
    # Once more, from the palette. The other name asks first.
    out.unlink()
    d.x("key", "ctrl+shift+p")
    d.x("type", "--delay", 8, "open saved")
    time.sleep(0.3)
    d.x("key", "Return")
    time.sleep(0.3)
    d.x("type", "--delay", 8, "wor")
    d.x("key", "Return")
    until(f"it was not opened: {d.written()!r}", ran, 8)
    save("again")
    time.sleep(1)
    if (folder / "again.toml").read_text() != text:
        raise Failed("the file was replaced without a question")
    d.x("key", "Return")
    until("it was not replaced", lambda: (folder / "again.toml").read_text().count("[[tab]]") == 4, 8)


# A program that waits for a line.
WAITS = "sh -c 'read x; echo got $x >> $OUT'"


def lives_on(d):
    """What is running outlives its window, and the next one has it."""
    # A copy, to be replaced by a newer version.
    usual, d.exe = d.exe, str(d.dir / "ai-terminal")
    shutil.copy(usual, d.exe)
    try:
        lives_on_with(d)
    finally:
        d.close()
        d.exe = usual


def lives_on_with(d):
    d.configure(terminal='shell = ["/bin/bash"]')
    (d.dir / ".bashrc").write_text("PS1='here> '\n")
    out = pathlib.Path(d.env["OUT"])
    out.unlink(missing_ok=True)

    def windows():
        return set(d.x("search", "--onlyvisible", "--classname", "ai-terminal").split())

    def begin(resumed=True, *more):
        d.app = d.start([d.exe, *more])
        focus()
        if not resumed:
            line("echo $$ >> $OUT; " + WAITS)
            until("the shell did not start", lambda: len(d.written().split()) == 1)

    def focus():
        if not d.wayland:
            w = until("no window", windows)
            d.x("windowfocus", "--sync", sorted(w, key=int)[-1])
        d.settled()

    def line(text):
        d.x("type", "--delay", 12, text)
        d.x("key", "Return")

    def palette(text):
        d.x("key", "ctrl+shift+p")
        d.x("type", "--delay", 8, text)
        time.sleep(0.3)
        d.x("key", "Return")

    def same(what):
        """The same shell as before, and what waited for a line gets it."""
        line("hej")
        until(f"{what}: the program did not go on: {d.written()!r}", lambda: "got hej" in d.written(), 8)
        [pid] = {w for w in d.written().split() if w.isdigit()}
        line("echo $$ >> $OUT")
        until(f"{what}: another shell: {d.written()!r}", lambda: d.written().split().count(pid) == 2, 8)
        out.write_text(pid + "\n")
        line(WAITS)
        time.sleep(0.3)
        return int(pid)

    def background(what, count=1):
        until(f"{what}: not in the background", lambda: len(d.left()) == count, 8)

    def processes(kind):
        """Those of ours. The keeper may be left from the test before this one,
        and then its program has another name."""
        found = subprocess.run(["pgrep", "-f", f"^[^ ]*/ai-terminal --{kind}"], capture_output=True, text=True).stdout.split()
        run = f"XDG_RUNTIME_DIR={d.env['XDG_RUNTIME_DIR']}".encode()

        def ours(p):
            try:
                return run in pathlib.Path(f"/proc/{p}/environ").read_bytes().split(b"\0")
            except OSError:
                # It has ended.
                return False
        return [int(p) for p in found if ours(p)]

    begin(False)
    # It takes a moment before the window has told where everything is.
    time.sleep(1)
    d.app.kill()
    d.app.wait(10)
    background("killed")
    begin()
    same("killed")
    # The one that looks after it falls over, and so does the keeper.
    d.app.kill()
    d.app.wait(10)
    [first] = until("nobody watches", lambda: processes("watch"))
    os.kill(first, 9)
    until("nobody took over", lambda: processes("watch") not in ([], [first]))
    # The second one that has fallen over in a minute: now it has to be asked for.
    begin(True, "--resume", d.left()[0].split("\t")[0])
    same("watcher")
    [keeper] = processes("keeper")
    os.kill(keeper, 9)
    until("no new keeper", lambda: processes("keeper") not in ([], [keeper]))
    time.sleep(0.5)
    # The dialog: it goes on unless something else is chosen.
    d.x("key", "ctrl+shift+q")
    time.sleep(0.3)
    d.x("key", "Return")
    until("the window did not close", lambda: d.app.poll() is not None)
    if d.app.returncode:
        raise Failed(f"it ended with {d.app.returncode}")
    background("closed")
    begin()
    same("closed")
    # The same tabs in a new window, of the version that is there now.
    shutil.copy(d.exe, d.exe + ".new")
    os.replace(d.exe + ".new", d.exe)
    palette("start the window anew")
    until("the old window did not close", lambda: d.app.poll() is not None)
    d.app = None
    time.sleep(0.5)
    focus_new(d, windows)
    pid = same("anew")
    # In two windows. In weston's kiosk it cannot be said which one is in front.
    if not d.wayland:
        d.x("key", "ctrl+shift+t")
        time.sleep(0.5)
        d.x("key", "ctrl+Prior")
        time.sleep(0.3)
        before = windows()
        if d.kind == "gl":
            palette("move the tab to a new window")
        else:
            # The first tab, out of the window.
            d.x("mousemove", 130, 72, "mousedown", 1)
            for p in ((150, 90), (500, 400), (880, 600), (900, 620)):
                time.sleep(0.1)
                d.x("mousemove", *p)
            time.sleep(0.2)
            d.x("mouseup", 1)
        [new] = until("no second window", lambda: windows() - before)
        d.x("windowfocus", "--sync", new)
        time.sleep(0.7)
        same("moved")
        # Back again, to the window that is left.
        palette("move the tab to another window")
        time.sleep(0.7)
        d.x("key", "Return")
        until("the window without tabs did not close", lambda: windows() == before)
        d.x("windowfocus", "--sync", *before)
        time.sleep(0.7)
        pid = same("moved back")
    # Ended for real.
    d.x("key", "ctrl+shift+q")
    time.sleep(0.3)
    d.x("key", "Tab")
    d.x("key", "Return")
    until("it was not ended", lambda: not pathlib.Path(f"/proc/{pid}").exists(), 8)
    if d.left():
        raise Failed(f"left: {d.left()}")
    until("the keeper stays", lambda: not processes("keeper"), 8)


def focus_new(d, windows):
    """The window that the program has opened by itself."""
    until("no new window", lambda: d.wayland or windows())
    if not d.wayland:
        d.x("windowfocus", "--sync", *windows())
    time.sleep(1)


def typing(d):
    d.open()
    d.x("type", "--delay", 30, "echo Hello_World 123 | cat -n")
    d.x("key", "Return")
    until("what was typed did not arrive", lambda: d.written() == "echo Hello_World 123 | cat -n\n", 5)


def crashes(d):
    state = d.dir / "state/ai-terminal"
    d.open()
    d.close()
    if list(state.glob("crash*")):
        raise Failed("a report without a crash")
    d.open()
    usual = d.picture("usual").read_bytes()
    d.close()
    d.open(AI_TERMINAL_CRASH="1")
    until("it did not crash", lambda: d.app.poll() is not None)
    if d.app.returncode == 0:
        raise Failed("a crash that says that all went well")
    [report] = state.glob("crash-*.txt")
    text = report.read_text()
    for s in ("AI_TERMINAL_CRASH is set", "Graphics: ", "tell_of_crash"):
        if s not in text:
            raise Failed(f"{s!r} is not in the report:\n{text}")
    d.open()
    if (state / "crashed").exists() or d.picture("told").read_bytes() == usual:
        raise Failed("the user was not told of the crash")


# ONLY=typing,sets: not all of them.
ONLY = os.environ.get("ONLY", "").replace(",", " ").split()
TESTS = [looks, follows_the_desktop, settings, buttons, screen_reader, the_agent, ligatures, marking_copies, marking_need_not_copy, pasting, dragging, over_ssh, films, sets, lives_on, typing, crashes]


def main():
    exe, *rest = sys.argv[1:]
    keep = pathlib.Path(rest.pop(0) if rest and rest[0] not in KINDS else "window-test")
    lines = []

    def kind(name):
        try:
            d = Desk(name, str(pathlib.Path(exe).resolve()))
        except Exception:
            lines.append((False, f"{name}: {traceback.format_exc()}"))
            return print(lines[-1][1], flush=True)
        try:
            run(name, d)
        finally:
            d.end()

    def run(name, d):
        for test in TESTS:
            if ONLY and test.__name__ not in ONLY:
                continue
            start = time.monotonic()
            try:
                d.configure()
                test(d)
                lines.append((True, f"{name}: {test.__name__}: ok ({time.monotonic() - start:.1f} s)"))
            except Exception as e:
                what = str(e) if isinstance(e, Failed) else traceback.format_exc()
                log = d.dir / "ai-terminal.log"
                said = log.read_text(errors="replace")[-1500:] if log.exists() else ""
                lines.append((False, f"{name}: {test.__name__}: {what}\n{said}"))
                keep.mkdir(parents=True, exist_ok=True)
                try:
                    d.picture()
                except Exception:
                    pass
                for p in [*d.dir.glob("*.png"), *d.dir.glob("*.log")]:
                    shutil.copy(p, keep / f"{name}-{test.__name__}-{p.name}")
            print(lines[-1][1], flush=True)
            d.close()

    threads = [threading.Thread(target=kind, args=[k]) for k in rest or KINDS]
    [t.start() for t in threads]
    [t.join() for t in threads]
    wrong = [text for ok, text in lines if not ok]
    print(f"window: {len(wrong)} failed" if wrong else "window: ok")
    sys.exit(bool(wrong))


if __name__ == "__main__":
    main()
