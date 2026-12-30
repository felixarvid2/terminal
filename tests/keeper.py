#!/usr/bin/env python3
"""Exercise the keeper with a real PTY and a disposable XDG_RUNTIME_DIR."""
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import time

EXE = Path(sys.argv[1] if len(sys.argv) > 1 else "build/ai-terminal-blood").resolve()


def pair():
    client, server = socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET)
    client.settimeout(4)
    return client, server


def read_until(sock, expected):
    got = bytearray()
    while expected not in got:
        frame = sock.recv(65537)
        assert frame and frame[0] in (1, 2), (frame, got[-200:])
        got.extend(frame[1:])
    return got


def run():
    with tempfile.TemporaryDirectory() as home:
        env = dict(os.environ, XDG_RUNTIME_DIR=home, HOME=home, AI_ACP_SECRET="must-not-leak")
        client, server = pair()
        fd = server.fileno()
        proc = subprocess.Popen([EXE, "--keeper"], pass_fds=(3, fd),
                                preexec_fn=lambda: os.dup2(fd, 3), env=env)
        server.close()
        try:
            cmd = 'test -t 0 && test -z "$AI_ACP_SECRET" && echo ready; while read -r line; do stty size; echo "got $line"; done'
            launch = dict(shell=False, cwd=home, argv=["/bin/sh", "-c", cmd],
                          env=[], rows=24, cols=80, persist=True)
            client.send(b"\x10" + json.dumps(launch).encode())
            first = client.recv(4096)
            assert first[0] == 3, first
            started = json.loads(first[1:])
            assert started["persistent"] and started["id"] == proc.pid
            read_until(client, b"ready")
            client.send(b"\x0b" + struct.pack("<4H", 35, 101, 909, 630))
            client.send(b"\x0aone\n")
            got = read_until(client, b"got one")
            assert b"35 101" in got, got
            runtime = Path(home) / "ai-terminal-blood"
            path = runtime / f"{proc.pid}.sock"
            assert not path.exists()
            client.close()  # a crashed window
            for _ in range(50):
                if path.exists():
                    break
                time.sleep(.02)
            assert path.is_socket() and runtime.stat().st_mode & 0o777 == 0o700
            listing = subprocess.check_output([EXE, "--list"], env=env, text=True)
            assert listing.startswith(f"{proc.pid}\tsh\t{home}"), listing
            client = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
            client.settimeout(4)
            client.connect(str(path))
            client.send(b"\x0e")
            assert client.recv(4096)[0] == 3
            assert b"ready" in read_until(client, b"got one")
            client.send(b"\x0atwo\n")
            read_until(client, b"got two")
            client.send(b"\x0d")  # intentional detach
            client.close()
            subprocess.run([EXE, "--end", str(proc.pid)], env=env, check=True, timeout=6)
            assert proc.wait(5) == 0
            assert not path.exists()
            assert not subprocess.check_output([EXE, "--list"], env=env)
        finally:
            client.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(5)
    print("keeper: ok")


if __name__ == "__main__":
    run()
