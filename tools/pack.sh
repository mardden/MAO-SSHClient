#!/bin/sh
# Linux: runs every test and makes the Ubuntu/Debian, Red Hat/Fedora, Windows and Mac packages in dist/.
# Works from any folder:
#   sh tools/pack.sh
#
# Needs cargo, gcc, zig, cargo-zigbuild and cargo-generate-rpm on the PATH (see packaging/linux/build-program.sh
# and build-rpm.sh). The Mac package also needs what packaging/macos/build-app.sh lists; without it, that part
# is skipped. The build happens on a fresh copy in a temporary folder,
# so it is quick from a Windows folder too and shows at once when a file is missing.
#   PACK_WORK=<folder>   keeps the compiled parts there for the next time (default: /var/tmp/mao-sshclient-pack)
A=$(cd "$(dirname "$0")/.." && pwd)
W=${PACK_WORK:-/var/tmp/mao-sshclient-pack}
command -v cargo > /dev/null || { echo "cargo was not found: install Rust from https://rustup.rs"; exit 1; }
mkdir -p "$W" "$A/dist"
copy=$(mktemp -d "$W/copy-XXXXXX")
trap 'rm -rf "$copy"' EXIT
# The license list follows Cargo.lock: written again first, when cargo-about is installed.
if command -v cargo-about > /dev/null; then
  sh "$A/packaging/licenses/make.sh" || { echo "THIRD-PARTY-LICENSES.txt could not be written"; exit 1; }
else
  echo "cargo-about was not found: THIRD-PARTY-LICENSES.txt was not checked"
fi
cp -r "$A/Cargo.toml" "$A/Cargo.lock" "$A/build.rs" "$A/LICENSE" "$A/THIRD-PARTY-LICENSES.txt" "$A/src" "$A/tests" "$A/tools" \
  "$A/packaging" "$copy/"
cd "$copy" || exit 1
export CARGO_TARGET_DIR="$W/target"

(cargo test --locked -j 8 > "$W/test.log" 2>&1; echo $? > "$W/test.status") &
(sh packaging/linux/build-deb.sh "$A/dist" > "$W/deb.log" 2>&1; echo $? > "$W/deb.status"
 sh packaging/linux/build-rpm.sh "$A/dist" > "$W/rpm.log" 2>&1; echo $? > "$W/rpm.status") &
(sh packaging/windows/build-exe.sh > "$W/exe.log" 2>&1; echo $? > "$W/exe.status"; cp dist/*.exe "$A/dist/" 2>/dev/null) &
if command -v zig > /dev/null && command -v cargo-zigbuild > /dev/null && command -v rcodesign > /dev/null; then
  (sh packaging/macos/build-app.sh "$A/dist" > "$W/mac.log" 2>&1; echo $? > "$W/mac.status") &
else
  echo "Mac package skipped: zig, cargo-zigbuild or rcodesign is missing" > "$W/mac.log"
  echo 0 > "$W/mac.status"
fi
wait

grep -E "test result|FAILED|panicked|^error" "$W/test.log"
for part in deb rpm exe mac; do tail -1 "$W/$part.log"; done
bad=0
for part in test deb rpm exe mac; do
  status=$(cat "$W/$part.status")
  [ "$status" = 0 ] || { echo "$part FAILED ($status): see $W/$part.log"; bad=1; }
done
exit $bad
