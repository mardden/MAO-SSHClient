#!/bin/sh
# Makes the application for Macs with an Apple processor (M1 and later). Run it on a Mac or on
# Linux, from the project's folder:   sh packaging/macos/build-app.sh [output folder]
#
# On Linux it needs zig, cargo-zigbuild and rcodesign (cargo install cargo-zigbuild apple-codesign)
# and the Rust target: rustup target add aarch64-apple-darwin
set -e
out=${1:-dist}
target=aarch64-apple-darwin
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
build=${CARGO_TARGET_DIR:-target}
export MACOSX_DEPLOYMENT_TARGET=11.0

if [ "$(uname)" = Darwin ]; then
  cargo build --release --locked --target $target
else
  SDKROOT=$(realpath "$build")/mac-libraries
  export SDKROOT
  python3 packaging/macos/stubs.py "$SDKROOT"
  export CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTFLAGS="-Clink-arg=-undefined -Clink-arg=dynamic_lookup"
  cargo zigbuild --release --locked --target $target
fi

app="$build/mac/MAO-SSHClient.app"
python3 packaging/macos/bundle.py app "$build/$target/release/mao-sshclient" "$version" "$app"
# A signature without an owner: the least a Mac with an Apple processor asks for.
if [ "$(uname)" = Darwin ]; then
  codesign --force --sign - "$app"
else
  rcodesign sign "$app"
fi
mkdir -p "$out"
python3 packaging/macos/bundle.py zip "$app" "$out/MAO-SSHClient_${version}_mac-arm64.zip"
echo "$out/MAO-SSHClient_${version}_mac-arm64.zip"
