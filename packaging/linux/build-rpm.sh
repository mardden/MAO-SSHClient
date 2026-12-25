#!/bin/sh
# Makes the installable package for Red Hat, Rocky, Alma, Fedora and openSUSE. Run it on Linux
# (Ubuntu works too), from the project's folder:
#   sh packaging/linux/build-rpm.sh [output folder]      (default: dist)
# Runs on Red Hat/Rocky/Alma 8, Fedora and newer. What goes in it is in Cargo.toml, under
# package.metadata.generate-rpm. Needs what build-program.sh lists, and cargo-generate-rpm:
#   cargo install --locked cargo-generate-rpm
set -e
out=${1:-dist}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sh packaging/linux/build-program.sh > /dev/null
mkdir -p "$out"
file="$out/mao-sshclient-${version}-1.x86_64.rpm"
# xz: the compression that older Red Hat systems read too.
cargo generate-rpm --target x86_64-unknown-linux-gnu --payload-compress xz -o "$file"
echo "$file"
