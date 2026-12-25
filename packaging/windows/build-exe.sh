#!/bin/sh
# Makes the final Windows program in dist/. It is a single file: the C runtime is built in.
#   On Windows (Git Bash): Microsoft's own tools, the usual way.
#   On Linux: built for Windows with zig and cargo-zigbuild (cargo install --locked cargo-zigbuild)
#   and the Rust target: rustup target add x86_64-pc-windows-gnu
set -e
cd "$(dirname "$0")/../.."
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
case "$(uname)" in
  MINGW* | MSYS* | CYGWIN*)
    T=x86_64-pc-windows-msvc
    RUSTFLAGS="-C target-feature=+crt-static" cargo build --release --locked --target $T
    ;;
  *)
    T=x86_64-pc-windows-gnu
    cargo zigbuild --release --locked --target $T
    ;;
esac
mkdir -p dist
cp "${CARGO_TARGET_DIR:-target}/$T/release/mao-sshclient.exe" "dist/MAO-SSHClient_${V}_windows-x64.exe"
echo "dist/MAO-SSHClient_${V}_windows-x64.exe"
