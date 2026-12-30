#!/usr/bin/env python3
"""Resume a real, already-detached keeper in the GTK window.

Can run an arm64 package using qemu-aarch64 for both processes, with no
system-wide binfmt registration. Pass an executable or a wrapper that
execs the emulator and forwards the program arguments.
"""
import json
import os
from pathlib import Path
import subprocess as sp
import tempfile
import time

from keeper import EXE, pair, read_until
from window import capture, key, wait, windows, x


def run(home):
    env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home), XDG_STATE_HOME=str(home),
               XDG_CACHE_HOME=str(home), XDG_RUNTIME_DIR=str(home), NO_AT_BRIDGE="1",
               GDK_BACKEND="x11", SHELL="/bin/bash", LC_ALL="C.UTF-8")
    client, server = pair()
    fd = server.fileno()
    proc = sp.Popen([EXE, "--keeper"], pass_fds=(3, fd),
                    preexec_fn=lambda: os.dup2(fd, 3), env=env)
    server.close()
    try:
        cmd = 'echo $$ > initial; echo Ready; exec /bin/bash --noprofile --norc -i'
        launch = dict(shell=True, cwd=str(home), argv=["/bin/sh", "-c", cmd],
                      env=[], rows=24, cols=80, persist=True)
        client.settimeout(12)
        client.send(b"\x10" + json.dumps(launch).encode())
        first = client.recv(4096)
        assert first[0] == 3 and json.loads(first[1:])["id"] == proc.pid
        read_until(client, b"Ready")
        client.send(b"\x0d")
        client.close()
        sock = home / "ai-terminal-blood" / f"{proc.pid}.sock"
        wait(sock.is_socket)
        with sp.Popen([EXE, "--resume", str(proc.pid)], env=env) as app:
            try:
                win = wait(windows, 20)[-1]
                x("windowmove", win, 0, 0)
                x("windowfocus", "--sync", win)
                time.sleep(1)
                x("type", "--delay", "45", "--", "echo $$ > resumed; stty size > size")
                key("Return")
                wait(lambda: (home / "size").exists() and (home / "size").stat().st_size, 12)
                assert (home / "initial").read_text() == (home / "resumed").read_text()
                rows, cols = map(int, (home / "size").read_text().split())
                assert rows > 10 and cols > 40 and (rows, cols) != (24, 80)
                assert not sock.exists()
                capture("reattached")
                key("ctrl+shift+q")
                assert app.wait(timeout=10) == 0
            finally:
                if app.poll() is None:
                    app.terminate()
        assert proc.wait(10) == 0
        assert not sp.check_output([EXE, "--list"], env=env, timeout=12)
        print(f"GTK resume, input, same shell, {cols}×{rows} on a real PTY and clean exit: ok")
    finally:
        client.close()
        if proc.poll() is None:
            proc.terminate()
            proc.wait(5)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        run(Path(work))
