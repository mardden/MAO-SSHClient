#!/bin/sh
# Makes the installable package for Ubuntu/Debian. Run it on Linux, from the project's folder:
#   sh packaging/linux/build-deb.sh [output folder]      (default: dist)
# It runs on the Ubuntu version it was built on, and on newer ones.
set -e
out=${1:-dist}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(dpkg --print-architecture)
bin=${CARGO_TARGET_DIR:-target}/release/rusty-ssh

cargo build --release --locked

glibc=$(objdump -T "$bin" | grep -oE 'GLIBC_[0-9]+\.[0-9]+' | sort -Vu | tail -1 | cut -d_ -f2)
root=${CARGO_TARGET_DIR:-target}/deb
install -d -m755 "$root"
install -Dm755 "$bin" "$root/usr/bin/rusty-ssh"
install -Dm644 packaging/linux/rusty-ssh.desktop "$root/usr/share/applications/rusty-ssh.desktop"
install -Dm644 packaging/linux/rusty-ssh.svg "$root/usr/share/icons/hicolor/scalable/apps/rusty-ssh.svg"
install -d "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<EOF
Package: rusty-ssh
Version: $version
Architecture: $arch
Maintainer: Rusty SSH <rusty-ssh@localhost>
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: libc6 (>= $glibc), libgcc-s1, libegl1, libgl1, libwayland-client0, libwayland-egl1, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxrender1, libxkbcommon0, libxkbcommon-x11-0, libdbus-1-3
Recommends: xdg-desktop-portal, xdg-utils
Section: net
Priority: optional
Description: SSH client with files, split view and an encrypted vault
 Saved connections, file browser (SFTP), several terminals side by side
 and typing in many of them at once.
EOF
mkdir -p "$out"
dpkg-deb --root-owner-group --build "$root" "$out/rusty-ssh_${version}_${arch}.deb"
