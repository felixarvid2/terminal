#!/bin/bash
# Build target/deb/ai-terminal_VERSION_ARCH.deb, for the Debian or Ubuntu this
# runs on and newer ones. Needs cargo, python3 and dpkg-dev.
#   packaging/deb.sh
set -euo pipefail
umask 022
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(dpkg --print-architecture)
cargo build --release --locked

out=target/deb
root=$out/root
rm -rf "$root"
doc=$root/usr/share/doc/ai-terminal
install -Dm755 target/release/ai-terminal "$root/usr/bin/ai-terminal"
# The names of the functions stay: crash reports are of no use without them.
strip --strip-debug "$root/usr/bin/ai-terminal"
install -Dm644 packaging/lfs.ainative.Terminal.desktop -t "$root/usr/share/applications"
install -Dm644 packaging/lfs.ainative.Terminal.svg -t "$root/usr/share/icons/hicolor/scalable/apps"
install -Dm644 README.md packaging/config.toml -t "$doc"
install -Dm644 assets/fonts/UFL.txt "$doc/UBUNTU-FONT-LICENSE"
install -Dm644 assets/fonts/DejaVu-LICENSE.txt "$doc/DEJAVU-FONT-LICENSE"
python3 packaging/licenses.py "$(rustc -vV | sed -n 's/^host: //p')" | gzip -9n > "$doc/THIRD-PARTY-LICENSES.gz"
{
    echo "ai-terminal: https://github.com/felixarvid2/terminal"
    echo
    cat LICENSE
    echo
    echo "src/input.rs is in part reworked from Alacritty's src/input/keyboard.rs,"
    echo "https://github.com/alacritty/alacritty, under the Apache License 2.0:"
    echo "/usr/share/common-licenses/Apache-2.0"
    echo
    echo "The program contains the fonts Ubuntu Sans, Ubuntu Sans Mono and DejaVu Sans"
    echo "Mono, and Rust crates. Their licences are in the other files here."
} > "$doc/copyright"
chmod 644 "$doc"/*

# What it links to, and then what it opens at run time.
mkdir -p "$out/shlibs/debian"
printf 'Source: ai-terminal\n\nPackage: ai-terminal\nArchitecture: any\n' > "$out/shlibs/debian/control"
linked=$(cd "$out/shlibs" && dpkg-shlibdeps -O -e../root/usr/bin/ai-terminal 2>/dev/null | sed -n 's/^shlibs:Depends=//p')
[ -n "$linked" ]
opened="libegl1, libvulkan1, libwayland-client0, libwayland-egl1, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0"

mkdir -p "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<EOF
Package: ai-terminal
Version: $version
Architecture: $arch
Maintainer: felixarvid2 <felixarvid2@users.noreply.github.com>
Installed-Size: $(du -sk --exclude=DEBIAN "$root" | cut -f1)
Depends: $linked, $opened
Recommends: fonts-noto-color-emoji, less, libnotify-bin, mesa-vulkan-drivers | vulkan-icd, xdg-utils
Section: x11
Priority: optional
Homepage: https://github.com/felixarvid2/terminal
Description: terminal drawn by the GPU, with an AI agent
 A terminal built on alacritty_terminal and drawn with Vulkan or OpenGL, with
 tabs, search and an overview.
 .
 With the agent of AI-native LFS (goose serve) on the computer it explains
 commands that fail and suggests new ones. Without it, it is a plain terminal.
EOF
(cd "$root" && find usr -type f -print0 | sort -z | xargs -0 md5sum) > "$root/DEBIAN/md5sums"

deb=$out/ai-terminal_${version}_$arch.deb
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct) dpkg-deb --root-owner-group -Zxz --build "$root" "$deb" > /dev/null
echo "$deb"
