//! The commands as a person and a script use them, on a real core.
#![cfg(unix)]

#[path = "support/own_folders.rs"]
mod own_folders;

#[path = "cli/mod.rs"]
mod cases;
