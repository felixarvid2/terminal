#!/usr/bin/env python3
"""Check GTK's native Wayland path in a nested Weston with an Xvfb input seat."""
from pathlib import Path
import os
import subprocess
import sys
import tempfile
import time

exe = Path(sys.argv[1] if len(sys.argv) > 1 else "build/ai-terminal-blood").resolve()
with tempfile.TemporaryDirectory() as home:
    env = dict(os.environ, XDG_RUNTIME_DIR=home, HOME=home, XDG_CONFIG_HOME=home,
               XDG_CACHE_HOME=home, XDG_STATE_HOME=home, NO_AT_BRIDGE="1")
    env.pop("WAYLAND_DISPLAY", None)
    display = "wayland-test"
    log = Path(home, "weston.log")
    with subprocess.Popen(["weston", "--backend=x11-backend.so", "--renderer=pixman",
                           "--shell=kiosk-shell.so", "--idle-time=0", "--socket=" + display,
                           "--no-config", "--log=" + str(log)], env=env) as weston:
        try:
            for _ in range(100):
                if Path(home, display).is_socket() or weston.poll() is not None:
                    break
                time.sleep(.02)
            assert Path(home, display).is_socket() and weston.poll() is None, log.read_text()
            env.pop("DISPLAY", None)
            env.update(GDK_BACKEND="wayland", WAYLAND_DISPLAY=display, G_DEBUG="fatal-warnings")
            cmd = ('set -e; test -t 0; test "$TERM_PROGRAM" = ai-terminal-blood; '
                   'printf "\\033[1;32mWayland ✓\\033[m\\r\\n"; sleep .5; stty size > "$HOME/size"')
            subprocess.run([exe, "-e", "/bin/sh", "-c", cmd], check=True, timeout=12, env=env)
            rows, cols = map(int, Path(home, "size").read_text().split())
            assert rows >= 5 and cols >= 20, (rows, cols)
            assert not subprocess.check_output([exe, "--list"], env=env, timeout=4)
            # Deliver input to Weston's X11 seat. GTK has no X11 display
            # here and can only receive the corresponding Wayland events.
            env["SHELL"] = "/bin/bash"
            env["AIT_RENDER_INFO"] = "1"
            config = Path(home, "ai-terminal-blood/config.toml")
            config.parent.mkdir(exist_ok=True)
            config.write_text("[gpu]\napi='gl'\n")
            renderer = Path(home, "renderer.log")
            with renderer.open("wb") as out, subprocess.Popen([exe, "--working-directory", home], env=env, stderr=out) as app:
                try:
                    time.sleep(.8)
                    def x(*args):
                        return subprocess.check_output(["xdotool", *args], text=True, timeout=5).strip()
                    x("mousemove", "180", "180")
                    window = dict(line.split("=", 1) for line in x("getmouselocation", "--shell").splitlines())["WINDOW"]
                    x("windowfocus", "--sync", window)
                    x("mousemove", "--window", window, "180", "180", "click", "1")
                    for i in range(2):
                        if i:
                            x("key", "ctrl+shift+d")
                            time.sleep(.55)
                        x("type", "--delay", "12", f"echo $$ > pane{i}")
                        x("key", "Return")
                        for _ in range(80):
                            if Path(home, f"pane{i}").exists():
                                break
                            time.sleep(.04)
                        assert Path(home, f"pane{i}").exists(), (log.read_text(), app.poll())
                    assert Path(home,"pane0").read_text() != Path(home,"pane1").read_text()
                    x("key", "ctrl+shift+q")
                    assert app.wait(timeout=5) == 0
                finally:
                    if app.poll() is None:
                        app.terminate()
            assert not subprocess.check_output([exe, "--list"], env=env, timeout=4)
            status = renderer.read_text()
            assert "OpenGL " in status, status
            print(status.strip())
            print(f"Wayland: {cols}×{rows} on a real PTY, input, split panes and clean exit")
        finally:
            weston.terminate()
