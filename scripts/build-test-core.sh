#!/bin/sh
# Builds the apollo-core that CI tests with: scripts/build-test-core.sh <commit> <empty folder> <folder for the program>
# It needs git, rustup and Zig 0.16.0.
set -eu
commit=$1 source=$2 programs=$3

git init -q "$source"
git -C "$source" fetch -q --depth 1 https://github.com/apollo-dev-tools/apollo-core "$commit"
git -C "$source" checkout -q --detach FETCH_HEAD
git -C "$source" submodule update -q --init --depth 1
# The caches of this repository's Zig must not take in files of another one.
unset ZIG_GLOBAL_CACHE_DIR ZIG_LOCAL_CACHE_DIR
# Core names its own Rust version in rust-toolchain.toml.
unset RUSTUP_TOOLCHAIN
(cd "$source" && rustup toolchain install --profile minimal --no-self-update &&
  cargo build --release --locked -p apollo-core)
mkdir -p "$programs"
if [ "${RUNNER_OS:-}" = Windows ]; then
  cp "$source/target/release/apollo-core.exe" "$programs/"
  powershell -NoProfile -ExecutionPolicy Bypass -File "$source/scripts/fetch-conpty.ps1" -Dest "$(cygpath -w "$programs")"
else
  cp "$source/target/release/apollo-core" "$programs/"
  # Its short name, which its installers make too: the hooks of agents call it.
  ln -sf apollo-core "$programs/apc"
fi
"$programs/apollo-core" --version
