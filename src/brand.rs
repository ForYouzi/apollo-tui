//! Apollo brand identity: the name and version shown by `apollo --version`.

/// True only in the `apollo` binary. Cargo features apply to the whole
/// package, so the brand follows the binary being compiled: the `herdr` bin
/// built next to apollo (`--features apollo --bins`) stays stock.
pub const IS_APOLLO: bool = str_eq(env!("CARGO_BIN_NAME"), "apollo");

const fn str_eq(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut index = 0;
    while index < left.len() {
        if left[index] != right[index] {
            return false;
        }
        index += 1;
    }
    true
}

/// Apollo's own version, separate from the herdr base it wraps.
pub const APOLLO_VERSION: &str = "0.1.0";

/// `apollo <version> (herdr <base version> <build commit>)`.
pub fn version_line() -> String {
    format!(
        "apollo {APOLLO_VERSION} (herdr {} {})",
        crate::build_info::version(),
        env!("APOLLO_BUILD_COMMIT")
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn is_apollo_follows_the_binary_name() {
        assert_eq!(super::IS_APOLLO, env!("CARGO_BIN_NAME") == "apollo");
    }

    #[test]
    fn version_line_names_herdr_base() {
        let line = super::version_line();
        let base = format!(
            "apollo {} (herdr {} ",
            super::APOLLO_VERSION,
            crate::build_info::version()
        );
        assert!(line.starts_with(&base), "{line}");
        let commit = line[base.len()..].strip_suffix(')').expect("closing paren");
        assert_eq!(commit, env!("APOLLO_BUILD_COMMIT"));
    }
}
