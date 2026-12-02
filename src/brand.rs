//! Apollo brand identity: the name and version shown by `apollo --version`.

/// True in the `apollo` build (`--features apollo`).
pub const IS_APOLLO: bool = cfg!(feature = "apollo");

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
