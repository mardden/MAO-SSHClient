#!/bin/sh
# Writes THIRD-PARTY-LICENSES.txt at the project root: the license of every library built into
# the program, which the packages must carry. Needs `cargo install --locked cargo-about`.
set -eu
cd "$(dirname "$0")/../.."
cargo about generate --locked --fail -c packaging/licenses/about.toml packaging/licenses/about.hbs \
    -o THIRD-PARTY-LICENSES.txt
# The icon font isn't a library, so its licenses are kept beside it.
cat src/fonts/LICENSES.txt >> THIRD-PARTY-LICENSES.txt
# Some license texts come with Windows line endings: one kind only, so the file compares the same everywhere.
tr -d '\r' < THIRD-PARTY-LICENSES.txt > THIRD-PARTY-LICENSES.tmp && mv THIRD-PARTY-LICENSES.tmp THIRD-PARTY-LICENSES.txt
