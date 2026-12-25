#!/bin/sh
# Makes the final Windows program in dist/ (run on Windows, in Git Bash). It is a single file: the C runtime is built in.
set -e
cd "$(dirname "$0")/../.."
T=x86_64-pc-windows-msvc
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
RUSTFLAGS="-C target-feature=+crt-static" cargo build --release --locked --target $T
mkdir -p dist
cp "${CARGO_TARGET_DIR:-target}/$T/release/rusty-ssh.exe" "dist/rusty-ssh_${V}_windows-x64.exe"
echo "dist/rusty-ssh_${V}_windows-x64.exe"
