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
            print(f"Wayland: {cols}×{rows} on a real PTY, clean exit")
        finally:
            weston.terminate()
