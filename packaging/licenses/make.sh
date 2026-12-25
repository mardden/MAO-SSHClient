#!/bin/sh
# Writes THIRD-PARTY-LICENSES.txt at the project root: the license of every library built into
# the program, which the packages must carry. Needs `cargo install --locked cargo-about`.
set -eu
cd "$(dirname "$0")/../.."
cargo about generate --locked --fail -c packaging/licenses/about.toml packaging/licenses/about.hbs \
    -o THIRD-PARTY-LICENSES.txt
