#!/usr/bin/env python3
"""Exercise the actual GTK window, shell, PTY and ACP connection in an isolated X server.

    xvfb-run -a -s '-screen 0 1280x900x24' python3 tests/window.py
"""

import contextlib
import json
import os
from pathlib import Path
import socket
import shutil
import subprocess as sp
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
BIN = Path(sys.argv[1] if len(sys.argv) > 1 else HERE.parent / "build/ai-terminal-blood").resolve()
CAPTURES = os.environ.get("TEST_SCREENSHOTS")


def run(*args, **kw):
    return sp.check_output(args, timeout=5, **kw).decode().strip()


def x(*args):
    return run("xdotool", *(str(arg) for arg in args))


def key(*keys):
    x("key", "--delay", "24", *keys)
    time.sleep(0.08)


def type_text(text):
    x("type", "--delay", "5", "--", text)


def wait(check, timeout=6):
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        result = check()
        if result:
            return result
        time.sleep(0.06)
    raise AssertionError(f"condition not met: {check}")


def capture(name):
    if CAPTURES:
        time.sleep(0.16)
        run("import", "-window", "root", "-depth", "8", str(Path(CAPTURES) / f"{name}.png"))


def windows():
    try:
        return x("search", "--onlyvisible", "--name", "AI Terminal").splitlines()
    except sp.CalledProcessError:
        return []


@contextlib.contextmanager
def process(args, log, **kw):
    with open(log, "ab") as out:
        child = sp.Popen(args, stdout=out, stderr=sp.STDOUT, **kw)
        try:
            yield child
        finally:
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=5)
            if data := log.read_text():
                print(data, file=sys.stderr)


def new_window(home, *args):
    return process([BIN, "--working-directory", home, *args], home / "window.log")


def focus():
    win = wait(windows)[-1]
    x("windowmove", win, 0, 0)
    x("windowfocus", "--sync", win)
    time.sleep(0.3)
    return win


def palette(action):
    key("ctrl+shift+p")
    type_text(action)
    time.sleep(0.15)
    key("Return")


def clipboard(text):
    sp.run(["xclip", "-selection", "clipboard", "-in"], input=text.encode(),
           stdout=sp.DEVNULL, stderr=sp.DEVNULL, timeout=5, check=True)


def test_keyboard(home):
    with new_window(home) as app:
        win = focus()
        type_text("printf 'first line\\nmore blood123\\n'")
        key("Return", "ctrl+shift+f")
        type_text("blood")
        def highlighted():
            return pixel_count(screen_bytes(), b"\x58\x5b\x70")
        wait(lambda: highlighted() > 650)
        literal = highlighted()
        capture("search")
        key("ctrl+a")
        type_text("blood[0-9]+")
        wait(lambda: highlighted() < literal - 450)
        x("mousemove", 958, 735, "click", 1)
        wait(lambda: highlighted() > literal + 300)
        capture("regex")
        key("Escape", "ctrl+shift+p")
        type_text("rename-tab")
        capture("palette")
        key("Return")
        type_text("Min flik")
        key("Return")
        wait(lambda: "Min flik" in x("getwindowname", win))
        key("ctrl+shift+t", "ctrl+shift+d")
        type_text("echo second > result")
        key("Return")
        wait(lambda: (home / "result").exists())
        key("ctrl+shift+Left")
        type_text("echo first >> result")
        key("Return")
        wait(lambda: (home / "result").read_text() == "second\nfirst\n")
        capture("split")
        key("ctrl+shift+o")
        capture("overview")
        key("Escape", "alt+1")
        assert "Min flik" in x("getwindowname", win)
        key("ctrl+shift+alt+c")
        assert "more blood123" in run("xclip", "-o", "-selection", "clipboard")
        key("ctrl+shift+x", "k", "0", "v", "l", "l", "l", "y")
        assert run("xclip", "-o", "-selection", "clipboard") == "more"
        key("ctrl+shift+x", "k", "0", "w", "v", "e", "o", "ctrl+c")
        assert run("xclip", "-o", "-selection", "clipboard") == "blood123"
        key("ctrl+shift+x", "k", "0", "w", "v", "Escape", "b", "space", "e", "Return")
        assert run("xclip", "-o", "-selection", "clipboard") == "more"
        clipboard("echo one > pasted\necho two >> pasted\n")
        key("ctrl+shift+v")
        capture("confirm")
        assert not (home / "pasted").exists()
        key("Escape")
        assert not (home / "pasted").exists()
        key("ctrl+shift+v", "Tab", "Return")
        time.sleep(0.3)
        key("Return")
        wait(lambda: (home / "pasted").exists() and (home / "pasted").read_text() == "one\ntwo\n")
        key("ctrl+shift+q")
        assert app.wait(timeout=5) == 0
    print("search, keyboard, tabs, splits, copy mode and multiline paste: ok")


def test_sets(home):
    sets = home / "config/ai-terminal-blood/sets"
    sets.mkdir(exist_ok=True)
    (sets / "work.toml").write_text("""
[[tab]]
name = 'Projekt'
beside = [
  {cwd='~', command='echo $$ > first.pid'},
  {cwd='~', command='echo $$ > second.pid'}
]
[[tab]]
name = 'Manual'
cwd = '~'
""")
    with process([BIN, "--set", "work"], home / "sets.log") as app:
        win = focus()
        wait(lambda: (home / "first.pid").exists() and (home / "second.pid").exists())
        first = (home / "first.pid").read_text()
        second = (home / "second.pid").read_text()
        assert first != second
        assert "Projekt" in x("getwindowname", win)
        key("ctrl+shift+Right")
        type_text("echo still-here")
        key("Return")
        palette("save-set")
        type_text("test-saved")
        key("Return")
        saved = sets / "test-saved.toml"
        wait(saved.exists)
        assert "beside" in saved.read_text() and "still-here" not in saved.read_text()
        assert saved.stat().st_mode & 0o777 == 0o600
        palette("leave-window")
        assert app.wait(timeout=5) == 0
    listing = wait(lambda: run(BIN, "--list"))
    assert len(listing.splitlines()) == 1, listing
    number = listing.split()[0]
    with process([BIN, "--resume", number], home / "resume.log") as app:
        win = focus()
        assert "Projekt" in x("getwindowname", win)
        assert not run(BIN, "--list")
        type_text("echo $$ > current.pid")
        key("Return")
        wait(lambda: (home / "current.pid").exists())
        assert (home / "current.pid").read_text() == second
        key("ctrl+shift+Left")
        type_text("echo $$ > left.pid")
        key("Return")
        wait(lambda: (home / "left.pid").exists())
        assert (home / "left.pid").read_text() == first
        capture("resumed")
        key("ctrl+shift+q")
        assert app.wait(timeout=5) == 0
    assert not run(BIN, "--list")
    bad = sets / "bad.toml"
    bad.write_text("[[tab]]\ncommand='touch should-never-exist'\n[[tab]]\ncommand=5\n")
    assert sp.run([BIN, "--set", "bad"], cwd=home, capture_output=True, timeout=4).returncode == 1
    assert not (home / "should-never-exist").exists()
    print("named layouts, live PTYs and group resume: ok")


def test_reopen(home):
    sets = home / "config/ai-terminal-blood/sets"
    sets.mkdir(exist_ok=True)
    for name in ("left", "right"):
        (home / name).mkdir()
    (sets / "undo.toml").write_text("""
[[tab]]
name = 'Åter'
beside = [
  {cwd='~/left', command='echo $$ >> runs'},
  {cwd='~/right', command='echo $$ >> runs'}
]
[[tab]]
name = 'Manual'
cwd = '~'
""")
    with process([BIN, "--set", "undo"], home / "reopen.log") as app:
        win = focus()
        wait(lambda: all((home / d / "runs").exists() for d in ("left", "right")))
        assert "Åter" in x("getwindowname", win)
        key("ctrl+shift+Right")
        x("mousemove", 533, 79, "click", 1)
        wait(lambda: "Manual" in x("getwindowname", win))
        key("ctrl+shift+alt+t")
        wait(lambda: "Åter" in x("getwindowname", win))
        time.sleep(.2)
        for directory in ("right", "left"):
            type_text("echo $$ > reopened")
            key("Return")
            target = home / directory
            wait(lambda: (target / "reopened").exists())
            runs = (target / "runs").read_text().splitlines()
            assert len(runs) == 1 and (target / "reopened").read_text().strip() != runs[0]
            key("ctrl+shift+Left")
        capture("reopen")
        key("ctrl+shift+q")
        assert app.wait(timeout=5) == 0
    print("reopen keeps tab name, both directories and focus without replaying commands: ok")


def test_close(home):
    with new_window(home, "-e", "/bin/sleep", "60") as app:
        focus()
        key("ctrl+shift+q")
        capture("close")
        assert app.poll() is None
        key("Escape")
        assert app.poll() is None
        key("ctrl+shift+q", "Tab", "Tab", "Return")
        assert app.wait(timeout=5) == 0
    number = wait(lambda: run(BIN, "--list")).split()[0]
    run(BIN, "--end", number)
    assert not run(BIN, "--list")
    print("close confirmation, leave running and end from CLI: ok")


def test_crash(home):
    import signal
    import resource

    def no_core():
        resource.setrlimit(resource.RLIMIT_CORE, (0, 0))

    # Terminate only the disposable GUI, keeping its real PTY helper alive.
    report = home / "state/ai-terminal-blood/crash/last-crash.txt"
    before = home / "before-crash.pid"
    with process([BIN, "--working-directory", home], home / "crash.log",
                 preexec_fn=no_core, env=dict(os.environ, AI_ACP_SECRET="private-key")) as app:
        focus()
        type_text("echo $$ > before-crash.pid; echo private-content")
        key("Return")
        wait(lambda: before.exists() and before.stat().st_size)
        app.send_signal(signal.SIGABRT)
        assert app.wait(timeout=5) == -signal.SIGABRT
        assert report.stat().st_mode & 0o777 == 0o600
        assert report.parent.stat().st_mode & 0o777 == 0o700
        lines = report.read_text().splitlines()
        assert lines[0].startswith("ai-terminal-blood ") and lines[1:] == [
            f"PID {app.pid}", "GTK 3", "SIGABRT"]
        assert "private" not in report.read_text()
    wait(lambda: run(BIN, "--list"))
    log = home / "after-crash.log"
    with process([BIN], log) as app:
        focus()
        wait(lambda: str(report) in log.read_text())
        capture("after-crash")
        assert not (report.parent / "unread").exists()
        type_text("echo $$ > after-crash.pid")
        key("Return")
        after = home / "after-crash.pid"
        wait(lambda: after.exists() and after.read_text() == before.read_text())
        key("ctrl+shift+q")
        assert app.wait(timeout=5) == 0
    assert not run(BIN, "--list")
    print("local metadata-only crash report, one-time notice and live shell recovery: ok")


def test_pressure(home):
    # The first program pauses halfway through reading and must get exactly
    # what was pasted. The second stops reading entirely. End must still work
    # and must never accidentally leave the process running in the background.
    text = "0123456789abcdef" * 65536
    (home / "input.py").write_text("""
import os, sys, time, tty
from pathlib import Path
tty.setraw(0)
Path("input.pid").write_text(str(os.getpid()))
seen = bytearray(os.read(0, 16))
Path("input.started").touch()
time.sleep(.45 if sys.argv[1] == "drain" else 60)
while len(seen) < 1048576:
    part = os.read(0, 65536)
    assert part
    seen.extend(part)
Path("input.result").write_bytes(seen)
""")
    for mode in ("drain", "stop"):
        with new_window(home, "-e", sys.executable, "input.py", mode) as app:
            focus()
            pid = home / "input.pid"
            wait(lambda: pid.exists() and pid.stat().st_size)
            child = Path("/proc") / pid.read_text()
            assert child.is_dir()
            clipboard(text)
            key("ctrl+shift+v")
            started = home / "input.started"
            wait(started.exists)
            if mode == "stop":
                time.sleep(.2)
                key("ctrl+shift+q", "Tab", "Return")
            assert app.wait(timeout=8) == 0
            wait(lambda: not child.exists())
            assert not run(BIN, "--list")
            if mode == "drain":
                assert (home / "input.result").read_text() == text
            started.unlink()
            pid.unlink()
    print("1 MiB paste with PTY backpressure and explicit end while blocked: ok")


def test_settings(home):
    import tomllib
    config_dir = home / "config/ai-terminal-blood"
    file = config_dir / "config.toml"
    file.write_text("# keep me\n[font]\nsize = 10.5  # points\n\n[keys]\n'f5'='rename-tab'\n")
    with new_window(home) as app:
        win = focus()
        key("ctrl+comma")
        capture("settings")
        type_text("colors.theme")
        key("Return")
        wait(lambda: tomllib.loads(file.read_text()).get("colors", {}).get("theme") == "light")
        capture("light")
        type_text("font.size")
        key("Return")
        type_text("12.5")
        key("Return")
        wait(lambda: tomllib.loads(file.read_text())["font"]["size"] == 12.5)
        type_text("window.restore_tabs")
        key("Return")
        wait(lambda: tomllib.loads(file.read_text()).get("window", {}).get("restore_tabs"))
        key("Escape", "F5")
        type_text("Restored")
        key("Return")
        assert "Restored" in x("getwindowname", win)
        key("ctrl+shift+d")
        type_text("echo DONTSTORE")
        key("Return")
        time.sleep(0.25)
        key("ctrl+shift+q")
        assert app.wait(timeout=5) == 0
    assert "# keep me" in file.read_text() and "# points" in file.read_text()
    assert file.stat().st_mode & 0o777 == 0o600
    layout = home / "state/ai-terminal-blood/tabs.toml"
    assert "beside" in layout.read_text() and "DONTSTORE" not in layout.read_text()
    with process([BIN], home / "restore.log") as app:
        win = focus()
        assert "Restored" in x("getwindowname", win)
        capture("restored")
        key("ctrl+shift+q")
        assert app.wait(timeout=5) == 0
    file.unlink()
    print("live settings, shortcut override, comments, automatic restore without commands: ok")


def pixel_count(data, rgb):
    # Compare complete pixels. Matching across a boundary would also find
    # red inside a run of pure green or blue pixels.
    n, offset = 0, 0
    while (i := data.find(rgb, offset)) >= 0:
        n += int(i % 3 == 0)
        offset = i + 3
    return n


def screen_bytes():
    return sp.check_output(["import", "-window", "root", "-depth", "8", "rgb:-"], timeout=4)


# Red and blue, a tenth of a second each. A line: it goes out of sight.
FILM = r"""film() { printf '\033_Ga=%s,i=1,q=2,f=24,s=1,v=1,%s;%s\033\\' "$@"; }
film T c=40,r=10 /wAA; film f z=100 AAD/
printf '\033_Ga=a,i=1,r=1,z=100,s=3\033\\'
read -r line; seq 100; read -r line"""


def test_tui(home):
    # Like Claude Code's startup dialog, redraw a full-width border after
    # every resize. The accessible text used to enlarge the window in a loop.
    script = home / "tui.py"
    script.write_text(r"""import os, select, tty
from pathlib import Path
tty.setraw(0)
assert os.read(0, 1) == b"a"
last = None
while True:
    size = os.get_terminal_size()
    if size != last:
        assert size.columns < 350, "runaway resize"
        last = size
        frame = "\033[H\033[2J\033[48;2;0;255;0m" + "─" * size.columns + "\033[0m"
        os.write(1, frame.encode())
        with open("tui-sizes", "a") as out:
            print(size.columns, size.lines, file=out)
    if select.select([0], [], [], .05)[0]:
        Path("tui-input").write_bytes(os.read(0, 1))
        break
""")
    with new_window(home, "-e", sys.executable, script) as app:
        win = focus()
        sizes = home / "tui-sizes"

        def geometry():
            info = dict(line.split("=", 1) for line in x("getwindowgeometry", "--shell", win).splitlines())
            return int(info["WIDTH"]), int(info["HEIGHT"])

        def check_frame(expected):
            wait(lambda: pixel_count(screen_bytes(), b"\x00\xff\x00") > expected[0] * 5)
            time.sleep(.4)
            assert geometry() == expected, (expected, geometry())

        initial = geometry()
        key("a")
        wait(lambda: sizes.exists() and sizes.read_text())
        check_frame(initial)
        small = (700, 410)
        x("windowsize", win, *small)
        wait(lambda: len(sizes.read_text().splitlines()) >= 2)
        check_frame(small)
        widths = [int(line.split()[0]) for line in sizes.read_text().splitlines()]
        assert widths[-1] < widths[0], widths
        key("b")
        assert app.wait(timeout=4) == 0
        assert (home / "tui-input").read_bytes() == b"b"
    print("full-width TUI redraw, stable window, manual resize and input: ok")


def test_protocol(home):
    # Collect the bytes received by an application, not just what's visible.
    script = home / "protocol.py"
    script.write_text(r"""import os, select, tty, time
from pathlib import Path
tty.setraw(0)
os.write(1,b"\033[>11u\033[?2004h")
Path("listening").touch()
buf = b""
end = time.monotonic() + 5
while time.monotonic() < end and b"\033[201~" not in buf:
    if select.select([0],[],[],.1)[0]:
        buf += os.read(0, 4096)
Path("keys").write_bytes(buf)
""")
    with new_window(home, "-e", sys.executable, script) as app:
        focus()
        wait(lambda: (home / "listening").exists())
        key("a")
        clipboard("åäö")
        key("ctrl+shift+v")
        wait(lambda: (home / "keys").exists())
        raw = (home / "keys").read_bytes()
        assert raw == "\033[97u\033[97;1:3u\033[200~åäö\033[201~".encode(), raw
        assert app.wait(timeout=4) == 0
    print("Kitty keyboard, key release and bracketed UTF-8 paste: ok")


def test_scroll(home):
    with new_window(home) as app:
        win = focus()
        geom = dict(line.split("=", 1) for line in x("getwindowgeometry", "--shell", win).splitlines())
        width, height = int(geom["WIDTH"]), int(geom["HEIGHT"])
        type_text("seq 1 400")
        key("Return", "shift+Page_Up")
        time.sleep(.2)

        def pinned():
            return pixel_count(screen_bytes(), b"\x58\x5b\x70") >= width * 10

        wait(pinned)
        capture("pinned")
        x("mousemove", "--window", win, 100, 72, "click", 1)
        wait(lambda: not pinned())
        # Drag from the top of the scrollback to roughly the middle.
        x("mousemove", "--window", win, width-9, 75, "mousedown", 1)
        x("mousemove", "--window", win, width-9, height//2)
        x("mouseup", 1)
        wait(pinned)
        capture("dragged")
        x("mousemove", "--window", win, width-9, height-12, "click", 1)
        wait(lambda: not pinned())
        key("ctrl+shift+q")
        assert app.wait(timeout=5) == 0
    print("pinned command, jump to prompt and scrollbar drag: ok")


def test_shells(home):
    original = os.environ["SHELL"]
    (home / ".zshrc").write_text('PROMPT="zsh %% "\n')
    for shell in ("bash", "zsh", "fish"):
        path = shutil.which(shell)
        if not path:
            print("optional shell unavailable:", shell)
            continue
        os.environ["SHELL"] = path
        with new_window(home) as app:
            focus()
            time.sleep(.2)
            clipboard("unmodified")
            type_text(f"echo output-{shell}")
            key("Return")
            time.sleep(.3)
            key("ctrl+shift+alt+c")
            capture(shell)
            out = run("xclip", "-o", "-selection", "clipboard")
            assert out.strip() == f"output-{shell}", (shell, repr(out))
            key("ctrl+shift+q")
            assert app.wait(timeout=5) == 0
        print(f"{shell} command markers and copy: ok")
    os.environ["SHELL"] = original


def test_drag(home):
    files = [home / name for name in ("normal", "en fil på ö", r"ett\'citat", 'a"b', "percent%20", "a; b", "a&b")]
    for path in files:
        path.touch()
    url = "https://example.invalid/search?q=x&lang=sv"
    result = home / "arguments.json"
    (home / "save.py").write_text("import json,sys\nopen('arguments.json','w').write(json.dumps(sys.argv[1:]))\n")

    def source(paths):
        return process(["/usr/bin/python3", HERE / "drag.py", *[p.as_uri() for p in paths], "--", url],
                       home / "source.log")

    def position():
        def find():
            try:
                return x("search", "--onlyvisible", "--name", "drag-source").splitlines()[-1]
            except (sp.CalledProcessError, IndexError):
                return None
        src = wait(find)
        x("windowmove", src, 1090, 60)
        x("windowraise", src)
        time.sleep(.2)

    def send(win, y, expected):
        if result.exists():
            result.unlink()
        x("windowfocus", "--sync", win)
        type_text("python3 save.py ")
        x("mousemove", 1180, y)
        time.sleep(.1)
        x("mousedown", 1)
        for xx in (1160, 1130, 1060, 940, 780, 560, 400):
            x("mousemove", xx, 260)
            time.sleep(.055)
        time.sleep(.2)
        x("mouseup", 1)
        time.sleep(.4)
        x("windowfocus", "--sync", win)
        assert not result.exists(), "drag sent a newline"
        capture("drop")
        key("Return")
        wait(lambda: result.exists() and result.stat().st_size)
        assert json.loads(result.read_text()) == expected, (expected, result.read_text())

    original = os.environ["SHELL"]
    with source(files):
        position()
        for shell in ("bash", "zsh", "fish", "dash"):
            path = shutil.which(shell)
            if not path:
                continue
            os.environ["SHELL"] = path
            with new_window(home) as app:
                win = focus()
                position()
                time.sleep(.2)
                send(win, 100, list(map(str, files)))
                if shell == "bash":
                    send(win, 210, [url])
                key("ctrl+shift+q")
                assert app.wait(timeout=5) == 0
            print(f"{shell} file drop with quoting: ok")
    os.environ["SHELL"] = original
    with source([home / "line\nbreak"]), new_window(home) as app:
        win = focus()
        position()
        send(win, 100, [])
        key("ctrl+shift+q")
        assert app.wait(timeout=5) == 0
    print("URL as one argument and filename with a newline rejected: ok")


def test_clipboard(home):
    config = home / "config/ai-terminal-blood/config.toml"
    query = home / "query.py"
    query.write_text(r"""import os, select, tty
tty.setraw(0)
os.write(1,b"\033]52;c;?\007")
assert not select.select([0],[],[],.35)[0], "clipboard read was answered"
open("query-done","w").close()
""")
    for allow in (True, False):
        config.write_text(f"[terminal]\nclipboard_write = {str(allow).lower()}\n")
        with new_window(home) as app:
            focus()
            clipboard("unchanged")
            type_text(r"printf '\033]52;c;SGVqIQ==\007'")
            key("Return")
            time.sleep(.2)
            assert run("xclip", "-o", "-selection", "clipboard") == ("Hej!" if allow else "unchanged")
            if allow:
                type_text("python3 query.py")
                key("Return")
                wait(lambda: (home / "query-done").exists())
            key("ctrl+shift+q")
            assert app.wait(timeout=5) == 0
    config.unlink()
    print("OSC 52 write policy and clipboard read refusal: ok")


def test_renderer(home):
    # Use the same grid on both paths. Red and green ANSI backgrounds, a
    # Kitty image and text at the same coordinates expose flips and clipping.
    config = home / "config/ai-terminal-blood/config.toml"
    log = home / "renderer.log"
    (home / "colors").write_text(r"""#!/bin/bash
printf '\e[48;2;255;0;0m             \e[0m\n'
printf '   åäö 終端 glyphs\n'
printf '\e[48;2;0;255;0m                  \e[0m\n'
printf '\e_Ga=T,q=2,f=24,i=3,c=10,r=4,s=1,v=1;AAD/\e\\'
""")
    colors = (b"\xff\x00\x00", b"\x00\xff\x00", b"\x00\x00\xff")

    def sample():
        frame = screen_bytes()
        return [(frame.find(c), pixel_count(frame, c)) for c in colors]

    config.write_text("[gpu]\napi='cpu'\n")
    with process([BIN, "--working-directory", home], log, env=dict(os.environ, AIT_RENDER_INFO="1")) as app:
        win = focus()
        type_text("bash colors")
        key("Return")
        time.sleep(.45)
        cpu = sample()
        assert all(total > 900 for pos, total in cpu), cpu
        capture("renderer-cpu")
        config.write_text("[gpu]\napi='gl'\n")
        wait(lambda: "OpenGL " in log.read_text())
        time.sleep(.4)
        capture("renderer-gl")
        assert "unavailable" not in log.read_text(), log.read_text()
        assert sample() == cpu, (sample(), cpu)
        key("ctrl+shift+d")
        type_text("echo $$ > gl.pid")
        key("Return")
        wait(lambda: (home / "gl.pid").exists())
        x("windowsize", win, 920, 600)
        time.sleep(.35)
        capture("renderer-split")
        assert all(total > 900 for pos, total in sample()), sample()
        config.write_text("[gpu]\napi='cpu'\n")
        wait(lambda: log.read_text().count("CPU / Cairo") == 2)
        time.sleep(.25)
        assert all(total > 900 for pos, total in sample())
        key("ctrl+shift+q")
        assert app.wait(timeout=5) == 0
    config.write_text("[gpu]\napi='gpu'\n")
    with process([BIN, "--working-directory", home], log,
                 env=dict(os.environ, GDK_GL="disable", AIT_RENDER_INFO="1")) as app:
        focus()
        wait(lambda: "Falling back to Cairo" in log.read_text())
        type_text("bash colors")
        key("Return")
        time.sleep(.3)
        assert all(total > 900 for pos, total in sample())
        capture("renderer-fallback")
        key("ctrl+shift+q")
        assert app.wait(timeout=5) == 0
    config.unlink()
    print("OpenGL and CPU grid coordinates, switching, pictures, resize and fallback: ok")


def test_images(home):
    # A red Kitty cell image and 36 rows of green Sixel graphics.
    emit = home / "graphics"
    emit.write_text(r"""#!/bin/bash
printf '\e_Ga=T,q=2,f=24,i=3,c=10,r=4,s=1,v=1;/wAA\e\\'
printf '\r\n\ePq#1;2;0;100;0!72~-!72~-!72~-!72~-!72~-!72~\e\\'
""")
    with new_window(home) as app:
        focus()
        type_text("bash graphics")
        key("Return")
        time.sleep(0.35)
        capture("images")
        rgb = screen_bytes()
        assert pixel_count(rgb, b"\xff\x00\x00") > 200, "missing Kitty RGB"
        assert pixel_count(rgb, b"\x00\xff\x00") > 300, "missing Sixel"
        type_text("seq 1 100")
        key("Return")
        time.sleep(0.2)
        assert pixel_count(screen_bytes(), b"\xff\x00\x00") < 50
        key("shift+Home")
        time.sleep(0.1)
        assert pixel_count(screen_bytes(), b"\xff\x00\x00") > 200
        key("shift+End")
        type_text(r"printf '\e_Ga=d,d=I,i=3,q=2\e\\'")
        key("Return")
        time.sleep(0.35)
        capture("after_delete")
        key("shift+Home")
        time.sleep(0.25)
        capture("deleted")
        assert pixel_count(screen_bytes(), b"\xff\x00\x00") < 50
        key("ctrl+shift+q")
        assert app.wait(timeout=5) == 0
    with new_window(home, "-e", "bash", "-c", FILM) as app:
        focus()
        observed = set()

        def frames():
            frame = screen_bytes()
            for color in (b"\xff\x00\x00", b"\x00\x00\xff"):
                if pixel_count(frame, color) > 4000:
                    observed.add(color)
            return len(observed) == 2

        wait(frames)
        key("Return")
        time.sleep(0.35)
        observed.clear()
        assert not frames() and not observed
        key("Return")
        assert app.wait(timeout=5) == 0
    print("Kitty, Sixel, scrolling, deletion and animation: ok")


def test_hints(home):
    pager = home / "my_pager"
    pager.write_text('#!/bin/sh\ncat > "$HOME/pager-input"\n')
    pager.chmod(0o700)
    env = dict(os.environ, PAGER=str(pager))
    with process([BIN, "--working-directory", home], home / "hints.log", env=env) as app:
        focus()
        type_text("echo /tmp/abcd-ef")
        key("Return", "ctrl+shift+space")
        capture("hints")
        key("a")
        assert run("xclip", "-o", "-selection", "clipboard") == "/tmp/abcd-ef"
        key("ctrl+shift+h")
        wait(lambda: (home / "pager-input").exists())
        text = (home / "pager-input").read_text()
        assert "echo /tmp/abcd-ef" in text and "\x1b" not in text, text
        time.sleep(0.2)
        key("ctrl+shift+q")
        assert app.wait(timeout=5) == 0
    print("path hints and pager over an anonymous file descriptor: ok")


def test_ssh(home):
    binary = home / "bin"
    binary.mkdir(exist_ok=True)
    run("cc", "-o", binary / "ssh", HERE / "ssh.c")
    server = home / "server"
    server.mkdir(exist_ok=True)
    (server / ".hushlogin").touch()
    (server / ".bash_profile").write_text("PS1='remote> '\n")
    calls = home / "calls"
    env = dict(os.environ, PATH=f"{binary}:{os.environ['PATH']}", CALLS=str(calls), OUT=str(home / "out"))
    config = home / "config/ai-terminal-blood/config.toml"
    config.write_text("[terminal]\nssh_integration = true\n")
    with process([BIN, "--working-directory", home], home / "remote.log", env=env) as app:
        win = focus()
        type_text("ssh -p 22 me@web1")
        key("Return")
        time.sleep(0.65)
        capture("ssh")
        wait(lambda: calls.exists() and "-t -p 22 -- me@web1 dir=" in calls.read_text())
        type_text('cd /usr; echo ~ > "$OUT"')
        key("Return")
        wait(lambda: (home / "out").exists() and (home / "out").read_text().strip() == str(server))
        type_text("echo remote-marker")
        key("Return")
        time.sleep(0.3)
        key("ctrl+shift+alt+c")
        assert run("xclip", "-o", "-selection", "clipboard") == "remote-marker"
        wait(lambda: "me@web1" in x("getwindowname", win))
        palette("server-tab")
        wait(lambda: calls.read_text().count("-t -p 22 -- me@web1 dir=\n") == 2)
        time.sleep(0.65)
        type_text('echo "$PWD" > "$OUT"')
        key("Return")
        wait(lambda: (home / "out").read_text().strip() == "/usr")
        capture("ssh-two")
        type_text("exit")
        key("Return")
        time.sleep(0.35)
        type_text("exit")
        key("Return")
        time.sleep(0.35)
        key("ctrl+shift+q")
        assert app.wait(timeout=5) == 0
    config.unlink()
    print("interactive SSH prompt integration, copied output and same server tab: ok")


def test_transfer(home):
    with new_window(home) as app:
        initial = focus()
        key("ctrl+shift+t")
        palette("rename-tab")
        type_text("Transfer")
        key("Return")
        type_text("echo $$ > before")
        key("Return")
        wait(lambda: (home / "before").exists())
        before = (home / "before").read_text()
        palette("tab-to-new-window")
        second = wait(lambda: next((w for w in windows() if w != initial), None))
        x("windowfocus", "--sync", second)
        time.sleep(0.35)
        assert "Transfer" in x("getwindowname", second)
        type_text("echo $$ > after")
        key("Return")
        wait(lambda: (home / "after").exists())
        assert (home / "after").read_text() == before
        palette("tab-to-window")
        capture("transfer")
        key("Return")
        wait(lambda: windows() == [initial])
        x("windowfocus", "--sync", initial)
        wait(lambda: "Transfer" in x("getwindowname", initial))
        type_text("echo $$ > returned")
        key("Return")
        wait(lambda: (home / "returned").exists())
        assert (home / "returned").read_text() == before
        palette("restart")
        assert app.wait(timeout=5) == 0
        win = focus()
        assert "Transfer" in x("getwindowname", win)
        type_text("echo $$ > restarted")
        key("Return")
        wait(lambda: (home / "restarted").exists())
        assert (home / "restarted").read_text() == before
        key("ctrl+shift+q")
        wait(lambda: not windows())
        assert not run(BIN, "--list")
    print("new window, tab transfer back, restart with the same PTY: ok")


def screenshot(home):
    """Use the same PTY and local ACP test service as the integration suite."""
    project = home / "projekt"
    project.mkdir()
    for folder in ("data", "skript"):
        (project / folder).mkdir()
    (project / "data/december.csv").write_text(
        "Datum,Temperatur,Nederbörd\n2026-12-01,2.1,0.2\n2026-12-02,1.3,1.8\n"
        "2026-12-03,0.4,2.0\n2026-12-04,-0.5,0.0\n2026-12-05,-1.7,0.8\n"
    )
    (project / "README.md").write_text("Väderstationen i Lund\n")
    (project / "skript/medel.py").write_text(
        "import csv, statistics\nwith open('data/december.csv') as file:\n"
        "    rows = list(csv.DictReader(file))\n"
        "    print(f'{len(rows)} mätningar')\n"
        "    print(f'Medeltemperatur   {statistics.mean(float(r[\"Temperatur\"]) for r in rows):.1f} °C')\n"
        "    print(f'Nederbörd totalt  {sum(float(r[\"Nederbörd\"]) for r in rows):.1f} mm')\n"
    )
    (home / ".bashrc").write_text(
        r"""PS1='\[\e[1;32m\]felix@lfs\[\e[m\]:\[\e[1;34m\]\w\[\e[m\]\$ '
alias ls='ls --color=auto'
""")
    (home / "config/ai-terminal-blood/config.toml").write_text(
        "[font]\nsize = 12\nline_height = 1.08\n[window]\nwidth = 1100\nheight = 640\n")
    state, ready = home / "state.json", home / "port"
    cmd = [sys.executable, HERE / "fake_goose.py", "--port", "0", "--ready", ready,
           "--state", state, "--log", home / "agent.log"]
    with process(cmd, home / "server.log"):
        wait(lambda: ready.exists() and ready.read_text())
        config = home / "agent.toml"
        config.write_text(f"[goose]\nport={ready.read_text()}\n")
        os.environ.update(AI_AGENT_CONFIG=str(config), AI_ACP_SECRET="test")
        with process([BIN, "--working-directory", project], home / "window.log") as app:
            win = focus()
            for command in ("ls", "cat data/december.csv", "python3 skript/medel.py", "ls rapporter"):
                type_text(command)
                key("Return")
                time.sleep(.18)
            key("ctrl+shift+e")
            wait(lambda: state.exists() and "Temperatur" not in state.read_text() and "felkod 2" in state.read_text())
            time.sleep(1.6)
            run("import", "-window", win, "-depth", "8", str(Path(CAPTURES) / "terminal.png"))
            key("ctrl+shift+q")
            assert app.wait(timeout=5) == 0


def test_agent(home):
    log = home / "agent.log"
    state = home / "state.json"
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    agent_config = home / "agent.toml"
    agent_config.write_text(f"[goose]\nport={port}\n[privacy]\nredact_keys=['pinkod']\n")
    os.environ.update(AI_AGENT_CONFIG=str(agent_config), AI_ACP_SECRET="test")
    cmd = [sys.executable, HERE / "fake_goose.py", "--port", str(port),
           "--state", state, "--log", log]
    with process(cmd, home / "server.log"), new_window(home) as app:
        focus()
        type_text("ls /finns/inte")
        key("Return")
        time.sleep(0.25)
        capture("error")
        key("ctrl+shift+a")
        type_text("why? password=abc123 pinkod=9999")
        key("ctrl+Return")
        capture("review")
        assert log.exists() and not log.read_text(), "context sent before explicit request"
        key("Return")
        wait(lambda: state.exists() and "katalogen" in state.read_text())
        time.sleep(0.8)
        capture("answer")
        payload = log.read_text()
        assert "why?" in payload and "REDACTED" in payload, payload
        assert not any(s in payload for s in ("abc123", "9999", "/finns/inte")), payload
        key("ctrl+shift+e")
        wait(lambda: "/finns/inte" in log.read_text())
        time.sleep(1.7)
        capture("explain")
        assert "Exit status: 2" in log.read_text(), log.read_text()
        # The first command is harmless inside this private home. Selection
        # copies, and insertion into Bash must wait for an explicit Return.
        clipboard("unchanged")
        x("mousemove", 741, 266, "click", "--repeat", 2, "--delay", 60, 1)
        time.sleep(.2)
        assert run("xclip", "-o", "-selection", "clipboard") == "mkdir"
        x("mousemove", 748, 311, "click", 1)
        time.sleep(.3)
        assert not (home / "finns").exists()
        capture("inserted")
        key("Return")
        wait(lambda: (home / "finns/inte").is_dir())
        x("mousemove", 860, 670, "click", 1)
        type_text("restart")
        key("Return")
        wait(lambda: "restart" in log.read_text())
        time.sleep(0.9)
        capture("approval")
        assert "approval:" not in log.read_text()
        key("Escape")
        wait(lambda: "approval:" in log.read_text())
        assert "'optionId': 'no'" in log.read_text()
        assert len(json.loads(state.read_text())) == 1
        key("ctrl+shift+q")
        assert app.wait(timeout=5) == 0
    print("agent review, redaction, error context and approval: ok")


def test_reconnect(home):
    state = home / "reconnect.json"
    server_log = home / "reconnect-server.log"
    log = home / "reconnect.log"
    config = home / "reconnect.toml"
    ready = home / "ready"
    os.environ.update(AI_AGENT_CONFIG=str(config), AI_ACP_SECRET="test")
    cmd = [sys.executable, HERE / "fake_goose.py", "--state", state, "--log", log,
           "--ready", ready, "--port"]
    with new_window(home) as app:
        focus()
        with process(cmd + ["0"], server_log):
            port = wait(lambda: ready.exists() and ready.read_text())
            config.write_text(f"[goose]\nport={port}\n")
            key("ctrl+shift+a")
            type_text("first-question")
            key("Return")
            wait(lambda: state.exists() and "katalogen" in state.read_text())
            time.sleep(.7)
        time.sleep(.4)
        ready.unlink()
        with process(cmd + [port], server_log):
            wait(lambda: ready.exists() and ready.read_text())
            type_text("second-question")
            key("Return")
            wait(lambda: "second-question" in log.read_text())
            assert "load: s1" in log.read_text() and "prompt in s1, 2 before" in log.read_text()
            wait(lambda: len(json.loads(state.read_text())["s1"]) == 4)
            time.sleep(.75)
        # When Goose has forgotten the session, a fresh one should work too.
        time.sleep(.4)
        ready.unlink()
        state.write_text("{}")
        with process(cmd + [port], server_log):
            wait(lambda: ready.exists() and ready.read_text())
            type_text("fresh-session")
            key("Return")
            wait(lambda: "fresh-session" in log.read_text())
            wait(lambda: "katalogen" in state.read_text())
            time.sleep(.75)
            assert log.read_text().count("load: s1") == 2, log.read_text()
            assert len(json.loads(state.read_text())["s1"]) == 2
            capture("new-session")
            key("ctrl+shift+q")
            assert app.wait(timeout=5) == 0
    print("ACP reconnect with saved session and fallback to a new one: ok")


def main():
    if not os.environ.get("DISPLAY"):
        raise SystemExit("use xvfb-run")
    with tempfile.TemporaryDirectory() as work:
        home = Path(work)
        for sub in ("config/ai-terminal-blood", "run", "state"):
            (home / sub).mkdir(mode=0o700, parents=True)
        os.environ.pop("LC_ALL", None)
        os.environ.update(XDG_RUNTIME_DIR=str(home / "run"), XDG_CONFIG_HOME=str(home / "config"),
                          XDG_STATE_HOME=str(home / "state"), HOME=work, SHELL="/bin/bash",
                          LANG="C.UTF-8", LC_MESSAGES=os.environ.get("TEST_LANGUAGE", "C.UTF-8"),
                          GDK_BACKEND="x11")
        (home / ".bashrc").write_text('PS1="felix@lfs:~\\\\$ "\n')
        if os.environ.get("TEST_GL"):
            (home / "config/ai-terminal-blood/config.toml").write_text("[gpu]\napi='gl'\n")
            os.environ["AIT_RENDER_INFO"] = "1"
        if os.environ.get("TEST_CASE") == "screenshot":
            return screenshot(home)
        for case in (test_keyboard, test_tui, test_protocol, test_scroll, test_shells, test_drag, test_clipboard, test_agent, test_reconnect, test_sets, test_reopen, test_close, test_crash, test_pressure, test_settings, test_renderer, test_images, test_hints, test_ssh, test_transfer):
            if any(s in case.__name__ for s in os.environ.get("TEST_CASE", "").split(",")):
                case(home)


if __name__ == "__main__":
    main()
