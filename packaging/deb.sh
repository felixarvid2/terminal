#!/bin/bash
# Run "make deb", or give this script a previously built ELF binary.
set -euo pipefail
umask 022
cd "$(dirname "$0")/.."

name=ai-terminal-blood
app_id=lfs.ainative.Terminal.Blood
version=$(sed -n 's/^ *version: "\(.*\)"/\1/p' package.blood | head -1)
grep -Fqx "pub const VERSION: str = \"$version\"" src/main.blood
bin=${1:-build/$name}
case "$(LC_ALL=C readelf -h "$bin" | awk '/Machine:/{print $2}')" in
    Advanced) arch=amd64 ;;
    AArch64) arch=arm64 ;;
    *) echo "Unsupported ELF architecture" >&2; exit 1 ;;
esac
out=build/deb
mkdir -p "$out"
work=$(mktemp -d "$out/stage.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
root=$work/debian/$name
doc=$root/usr/share/doc/$name
share=$root/usr/share/$name

install -Dm755 "$bin" "$root/usr/bin/$name"
strip=${STRIP:-strip}
if [[ "$arch" != "$(dpkg --print-architecture)" && -z ${STRIP:-} ]]; then
    case "$arch" in
        amd64) strip=x86_64-linux-gnu-strip ;;
        arm64) strip=aarch64-linux-gnu-strip ;;
    esac
fi
"$strip" --strip-debug "$root/usr/bin/$name"
install -Dm644 "packaging/$app_id.desktop" -t "$root/usr/share/applications"
install -Dm644 "packaging/$app_id.svg" -t "$root/usr/share/icons/hicolor/scalable/apps"
for file in config.toml assets/terminal.css assets/fonts/*.ttf lang/*.toml shell/bash.sh shell/fish.fish shell/zsh/.zshenv; do
    install -Dm644 "$file" "$share/$file"
done
install -Dm644 README.md -t "$doc"
install -Dm644 assets/fonts/UFL.txt "$doc/UBUNTU-FONT-LICENSE"
install -Dm644 assets/fonts/DejaVu-LICENSE.txt "$doc/DEJAVU-FONT-LICENSE"
install -Dm644 packaging/licenses/{Blood-MIT,UNICODE-LICENSE.txt} -t "$doc"
gzip -9n < packaging/licenses/THIRD-PARTY-NOTICES.md > "$doc/THIRD-PARTY-NOTICES.md.gz"
{
    echo "$name  https://github.com/felixarvid2/terminal/tree/blood"
    cat LICENSE
    echo
    echo "Blood 0.0.27 and its packages: https://github.com/anomalyco/blood"
    echo "See Blood-MIT, UNICODE-LICENSE.txt and THIRD-PARTY-NOTICES.md.gz."
    echo "The font licenses are in UBUNTU-FONT-LICENSE and DEJAVU-FONT-LICENSE."
} > "$doc/copyright"
install -d "$root/usr/share/man/man1"
gzip -9n < packaging/ai-terminal-blood.1 > "$root/usr/share/man/man1/$name.1.gz"

# For native builds use the distribution's symbol tables. A cross build
# supplies the dependency list from a native build on the same distribution.
depends=${DEB_DEPENDS:-}
if [[ -z "$depends" ]]; then
    mkdir -p "$work/debian"
    printf 'Source: %s\n\nPackage: %s\nArchitecture: any\n' "$name" "$name" > "$work/debian/control"
    depends=$(cd "$work" && dpkg-shlibdeps -O -e"debian/$name/usr/bin/$name" | sed -n 's/^shlibs:Depends=//p')
fi
[[ -n "$depends" && $depends != *$'\n'* ]]
mkdir -p "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<EOF
Package: $name
Version: $version
Architecture: $arch
Maintainer: felixarvid2 <felixarvid2@users.noreply.github.com>
Installed-Size: $(du -sk --exclude=DEBIAN "$root" | cut -f1)
Depends: $depends
Recommends: adwaita-icon-theme, fonts-noto-color-emoji, less, libnotify-bin, xdg-utils
Suggests: openssh-client
Section: x11
Priority: optional
Homepage: https://github.com/felixarvid2/terminal/tree/blood
Description: AI Terminal written in Blood for Wayland and X11
 A terminal emulator with tabs, split panes, persistent sessions and
 an optional local ACP agent for explaining failed commands.
 .
 Can be installed alongside ai-terminal. Uses separate configuration,
 runtime and state directories.
EOF
(cd "$root" && find usr -type f -print0 | LC_ALL=C sort -z | xargs -0 md5sum) > "$root/DEBIAN/md5sums"
if [[ -z ${SOURCE_DATE_EPOCH:-} ]] && git rev-parse --verify HEAD >/dev/null 2>&1; then
    SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
    export SOURCE_DATE_EPOCH
fi
deb=$out/${name}_${version}_$arch.deb
dpkg-deb --root-owner-group -Zxz -z4 --build "$root" "$work/package.deb" >/dev/null
mv "$work/package.deb" "$deb"
echo "$deb"
