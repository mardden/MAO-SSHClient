#!/bin/sh
# Makes the installable package for Ubuntu/Debian. Run it on Linux, from the project's folder:
#   sh packaging/linux/build-deb.sh [output folder]      (default: dist)
# The program is built against an old C library (glibc 2.28), so the package runs on Ubuntu 20.04,
# Debian 10 and newer, whatever system builds it. Needs zig and cargo-zigbuild (see build-program.sh).
set -e
out=${1:-dist}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
bin=$(sh packaging/linux/build-program.sh)

root=${CARGO_TARGET_DIR:-target}/deb
rm -rf "$root"
install -d -m755 "$root"
install -Dm755 "$bin" "$root/usr/bin/mao-sshclient"
install -Dm644 packaging/linux/mao-sshclient.desktop "$root/usr/share/applications/mao-sshclient.desktop"
install -Dm644 packaging/linux/mao-sshclient.svg "$root/usr/share/icons/hicolor/scalable/apps/mao-sshclient.svg"
# The program's license and those of the libraries in it travel with every copy.
install -Dm644 LICENSE "$root/usr/share/doc/mao-sshclient/copyright"
install -Dm644 THIRD-PARTY-LICENSES.txt "$root/usr/share/doc/mao-sshclient/THIRD-PARTY-LICENSES.txt"
install -d "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<EOF
Package: mao-sshclient
Version: $version
Architecture: amd64
Maintainer: MAO-SSHClient <mao-sshclient@localhost>
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: libc6 (>= 2.28), libgcc-s1 | libgcc1, libegl1, libgl1, libwayland-client0, libwayland-egl1, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxrender1, libxkbcommon0, libxkbcommon-x11-0, libdbus-1-3
Recommends: xdg-desktop-portal, xdg-utils
Section: net
Priority: optional
Description: SSH client with files, split view and an encrypted vault
 Saved connections, file browser (SFTP), several terminals side by side
 and typing in many of them at once.
EOF
mkdir -p "$out"
dpkg-deb --root-owner-group --build "$root" "$out/mao-sshclient_${version}_amd64.deb" > /dev/null
echo "$out/mao-sshclient_${version}_amd64.deb"
