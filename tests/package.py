#!/usr/bin/env python3
"""Check the release files, including the executable in a staged install.

    python3 tests/package.py build/deb/*.deb

On an amd64 builder with an ARM sysroot, set QEMU_LD_PREFIX for arm64
smoke tests. Without emulation, foreign packages are inspected statically.
"""
import gzip
import io
import os
from pathlib import Path
import re
import shutil
import subprocess as sp
import sys
import tarfile
import tempfile

NAME = "ai-terminal-blood"
APP = "lfs.ainative.Terminal.Blood"
ROOT = Path(__file__).resolve().parents[1]
VERSION = re.search(r'version: "([^"]+)"', (ROOT / "package.blood").read_text())[1]


def output(*args, **kw):
    return sp.check_output(args, timeout=30, **kw).decode().strip()


def inspect(deb):
    def field(name):
        return output("dpkg-deb", "-f", deb, name)

    arch = field("Architecture")
    assert arch in {"amd64", "arm64"}
    assert deb.name == f"{NAME}_{VERSION}_{arch}.deb"
    assert field("Package") == NAME and field("Version") == VERSION
    for lib in ("libc6", "libgtk-3-0t64", "libsoup-3.0-0", "libepoxy0", "libfontconfig1"):
        assert lib in field("Depends"), lib
    for incompatible in ("Breaks", "Conflicts", "Replaces", "Provides"):
        assert not field(incompatible)

    data = sp.check_output(["dpkg-deb", "--fsys-tarfile", deb], timeout=30)
    files = set()
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        for member in archive:
            path = Path(member.name)
            assert member.uid == member.gid == 0
            assert not member.mode & 0o7022, member.name
            assert not path.is_absolute() and ".." not in path.parts
            if member.isdir():
                continue
            assert member.isfile() and path not in files
            assert path == Path("usr/bin", NAME) or (NAME in path.parts or path.name.startswith((APP + ".", NAME + ".")))
            assert member.mode == (0o755 if path == Path("usr/bin", NAME) else 0o644)
            files.add(path)
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        sp.run(["dpkg-deb", "-R", deb, root], check=True, timeout=30)
        sp.run(["md5sum", "--quiet", "-c", "DEBIAN/md5sums"], cwd=root, check=True, timeout=10)
        hashes = (root / "DEBIAN/md5sums").read_text().splitlines()
        assert {Path(line.split("  ", 1)[1]) for line in hashes} == files
        exe = root / "usr/bin" / NAME
        share = root / "usr/share"
        desktop = share / "applications" / f"{APP}.desktop"
        assert f"Exec={NAME}\n" in desktop.read_text() and f"Icon={APP}\n" in desktop.read_text()
        if shutil.which("desktop-file-validate"):
            sp.run(["desktop-file-validate", desktop], check=True)
        assert (share / "icons/hicolor/scalable/apps" / f"{APP}.svg").is_file()
        assert gzip.decompress((share / f"man/man1/{NAME}.1.gz").read_bytes()) == (ROOT / f"packaging/{NAME}.1").read_bytes()
        for file in ("config.toml", "assets/terminal.css", "assets/fonts/UbuntuSansMono.ttf",
                     "lang/sv.toml", "shell/bash.sh", "shell/zsh/.zshenv", "shell/fish.fish"):
            assert (share / NAME / file).read_bytes() == (ROOT / file).read_bytes()
        for file in ("copyright", "Blood-MIT", "THIRD-PARTY-NOTICES.md.gz",
                     "UNICODE-LICENSE.txt", "UBUNTU-FONT-LICENSE", "DEJAVU-FONT-LICENSE"):
            assert (share / "doc" / NAME / file).stat().st_size
        assert {"amd64": "X86-64", "arm64": "AArch64"}[arch] in output("readelf", "-h", exe, env=dict(os.environ, LC_ALL="C"))
        dynamic = output("readelf", "-d", exe)
        assert "RPATH" not in dynamic and "RUNPATH" not in dynamic
        assert "libgtk-3.so" in dynamic and "libsoup-3.0.so" in dynamic
        assert "GNU_STACK" in output("readelf", "-Wl", exe)
        assert not re.search(r"GNU_STACK[^\n]*RWE", output("readelf", "-Wl", exe))
        command = [exe]
        if arch == output("dpkg", "--print-architecture"):
            assert "not found" not in output("ldd", exe, env=dict(os.environ, LC_ALL="C"))
        elif arch == "arm64" and os.environ.get("QEMU_LD_PREFIX") and shutil.which("qemu-aarch64"):
            command.insert(0, "qemu-aarch64")
        else:
            print(f"{arch}: static checks passed (no emulator)")
            return
        env = dict(os.environ, HOME=work, XDG_CONFIG_HOME=work, XDG_RUNTIME_DIR=work, LC_ALL="C.UTF-8")
        assert output(*command, "--version", env=env) == f"{NAME} {VERSION}"
        english = output(*command, "--keys", env=env).splitlines()
        assert len(english) >= 70 and "--set NAME" in output(*command, "--help", env=env)
        env["LC_ALL"] = "sv_SE.UTF-8"
        assert "--set NAMN" in output(*command, "--help", env=env)
        swedish = output(*command, "--keys", env=env).splitlines()
        assert "Ny flik" in swedish[0] and len(english) == len(swedish)
        assert [x.split("\t")[:2] for x in english] == [x.split("\t")[:2] for x in swedish]
        print(f"{arch}: {len(files)} files, ownership, checksums, desktop, ELF, CLI and {len(swedish)} shortcuts: ok")


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    for package in sys.argv[1:]:
        inspect(Path(package).resolve())
