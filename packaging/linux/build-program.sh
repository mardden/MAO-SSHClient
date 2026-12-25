#!/bin/sh
# Builds the Linux program used by both packages (.deb and .rpm) and prints where it is.
# It is linked against glibc 2.28, so it runs on Ubuntu 20.04, Debian 10, Red Hat/Rocky/Alma 8,
# Fedora and newer, whatever system builds it.
#
# Needs zig (https://ziglang.org) and cargo-zigbuild:   cargo install --locked cargo-zigbuild
set -e
target=x86_64-unknown-linux-gnu
cargo zigbuild --release --locked --target $target.2.28 >&2
bin=${CARGO_TARGET_DIR:-target}/$target/release/mao-sshclient
newest=$(objdump -T "$bin" | grep -oE 'GLIBC_[0-9]+\.[0-9]+' | sort -Vu | tail -1 | cut -d_ -f2)
if [ "$(printf '%s\n2.28\n' "$newest" | sort -V | tail -1)" != 2.28 ]; then
  echo "the program asks for glibc $newest, newer than 2.28" >&2
  exit 1
fi
echo "$bin"
