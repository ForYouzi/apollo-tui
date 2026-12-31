//! Build identity helpers.

pub const BASE_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn version() -> String {
    BASE_VERSION.to_string()
}
