# License texts of what is built into apollo

`just notices` writes [THIRD-PARTY-NOTICES](../../THIRD-PARTY-NOTICES), which is in every release archive. CI fails when it is not current.

The crates come from `Cargo.lock`: all that `apollo` needs on a target that a release has, with macro crates and without crates that only a build or a test needs. Their texts are read from the sources that Cargo downloaded. A crate without one needs `crates/<name>.txt` here. Its first line is `License: ` and what the crate itself says, so a new license is not missed.

The other files here are for what is not in `Cargo.lock`:

- `simdutf.txt`, `highway.txt`, `wuffs.txt`, `uucode*.txt`: built into libghostty-vt, at the versions that Ghostty pins. Ghostty's own license is read from `vendor/`.
- `zig.txt`: Zig's compiler_rt, in libghostty-vt.
- `libunwind.txt`: `cargo zigbuild` links the libunwind of Zig into the Linux files, in the place of libgcc_s. From `lib/libunwind/LICENSE.TXT` of Zig.
- `glibc.txt`: the start files of the GNU C Library, in the Linux files. From `lib/libc/glibc/sysdeps/x86_64/start.S` of Zig.
- `rust.txt`: the standard library of Rust: `share/doc/rust/COPYRIGHT-library.html` of the toolchain as plain text, then the license of compiler-builtins.

`scripts/third_party_notices.py` names the versions of Ghostty, Zig, cargo-zigbuild and Rust that these texts belong to, and fails when the repository uses others. Then look at what changed, refresh the texts, and change the versions there. It can't find a native library that somebody links without a word here.

The texts were first collected for [apollo-core](https://github.com/apollo-dev-tools/apollo-core).
