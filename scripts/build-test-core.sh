#!/bin/sh
# Builds the apollo-core that CI tests with: scripts/build-test-core.sh <commit> <empty folder> <folder for the program>
# It needs git, rustup and Zig 0.16.0.
set -eu
commit=$1 source=$2 programs=$3
rust=1.95.0

git init -q "$source"
git -C "$source" fetch -q --depth 1 https://github.com/ForYouzi/apollo-core "$commit"
git -C "$source" checkout -q --detach FETCH_HEAD
git -C "$source" submodule update -q --init --depth 1
rustup toolchain install "$rust" --profile minimal --no-self-update
# The caches of this repository's Zig must not take in files of another one.
unset ZIG_GLOBAL_CACHE_DIR ZIG_LOCAL_CACHE_DIR
(cd "$source" && cargo "+$rust" build --release --locked -p apollo-core)
mkdir -p "$programs"
cp "$source/target/release/apollo-core" "$programs/"
"$programs/apollo-core" --version
