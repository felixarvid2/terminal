#!/bin/bash
# Make a repository for apt in DIRECTORY of the packages given, signed with the
# key whose secret part is in $APT_KEY (gpg --armor --export-secret-keys).
#   packaging/apt.sh DIRECTORY FILE.deb...
# Needs apt-utils and gpg. docs/apt.md tells the rest.
set -euo pipefail
umask 022
[ $# -ge 2 ] && [ -n "${APT_KEY:-}" ] || { sed -n '2,5s/^# //p' "$0" >&2; exit 2; }
out=$1
shift

GNUPGHOME=$(mktemp -d)
export GNUPGHOME
trap 'gpgconf --kill all; rm -rf "$GNUPGHOME"' EXIT
gpg --batch --quiet --import <<< "$APT_KEY"

mkdir -p "$out/pool"
cp -- "$@" "$out/pool/"
cd "$out"
gpg --batch --export > ai-terminal.gpg
for arch in amd64 arm64; do
    dir=dists/stable/main/binary-$arch
    mkdir -p "$dir"
    apt-ftparchive --arch "$arch" packages pool > "$dir/Packages"
    gzip -9nk "$dir/Packages"
done
apt-ftparchive -o APT::FTPArchive::Release::Origin=ai-terminal \
    -o APT::FTPArchive::Release::Label=ai-terminal \
    -o APT::FTPArchive::Release::Suite=stable \
    -o APT::FTPArchive::Release::Codename=stable \
    -o APT::FTPArchive::Release::Architectures="amd64 arm64" \
    -o APT::FTPArchive::Release::Components=main \
    release dists/stable > Release
mv Release dists/stable/
gpg --batch --yes --clearsign -o dists/stable/InRelease dists/stable/Release
gpg --batch --yes --armor --detach-sign -o dists/stable/Release.gpg dists/stable/Release
