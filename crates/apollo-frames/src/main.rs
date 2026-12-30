//! Records the everyday screens of an `apollo` build and compares them with a stored reference.
//!
//!     apollo-frames record <apollo> <folder> [scene…]
//!     apollo-frames check <apollo> <folder> [scene…]
//!
//! `<apollo>` is the program to run, with its `apollo-server` beside it. Each scene gets its own
//! home, server and terminal in a temporary folder; `APOLLO_FRAMES_KEEP=1` keeps it for a look.

#[cfg(unix)]
mod allowed;
#[cfg(unix)]
mod frame;
#[cfg(unix)]
mod host;
#[cfg(unix)]
mod play;
#[cfg(unix)]
mod scenes;
#[cfg(unix)]
mod stage;
#[cfg(unix)]
mod world;

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    play::main()
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("apollo-frames needs Linux or macOS");
    std::process::ExitCode::FAILURE
}
