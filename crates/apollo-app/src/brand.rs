//! Apollo brand identity: the name and version shown by `apollo --version`.

pub const IS_APOLLO: bool = str_eq(env!("CARGO_BIN_NAME"), "apollo");

pub const IS_APOLLO_SERVER: bool = true;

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

/// Apollo's version, from Cargo.toml.
pub const APOLLO_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The exact `--version` line as one literal in the binary, framed as
/// `\0APOLLO_IDENTITY=<line>\0`, so a release check can read the identity of
/// a build it cannot run (a cross-built arm64 binary) and compare it whole.
#[used]
static APOLLO_IDENTITY: &str = concat!(
    "\0APOLLO_IDENTITY=",
    env!("CARGO_BIN_NAME"),
    " ",
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("APOLLO_BUILD_COMMIT"),
    ")\0"
);

/// `apollo <version> (<build commit>)`.
pub fn version_line() -> String {
    // A live reference keeps the identity through dead-stripping.
    std::hint::black_box(&APOLLO_IDENTITY);
    format!(
        "{} {APOLLO_VERSION} ({})",
        env!("CARGO_BIN_NAME"),
        env!("APOLLO_BUILD_COMMIT")
    )
}

/// This computer's one-line installer, shown wherever Apollo tells a user to
/// install it.
pub const INSTALL_COMMAND: &str = if cfg!(windows) {
    "powershell -ExecutionPolicy Bypass -c \"irm https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.ps1 | iex\""
} else {
    "curl -fsSL https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.sh | sh"
};

/// For an Intel Mac, instead of an installer. `install.sh` says the same there.
pub const LAST_FOR_INTEL_MACS: &str =
    "Apollo 0.5.8 is the last version for Intel Macs; there is no newer build for them.";

/// How to get a newer Apollo on a computer like this one.
pub const fn update_advice(os: &str, arch: &str) -> &'static str {
    if str_eq(os, "macos") && str_eq(arch, "x86_64") {
        LAST_FOR_INTEL_MACS
    } else {
        INSTALL_COMMAND
    }
}

/// apollo never updates itself; `update` and `channel set` print the installer,
/// or that this computer gets no newer version.
pub fn update_notice(args: &[String]) -> Option<&'static str> {
    match (
        args.first().map(String::as_str),
        args.get(1).map(String::as_str),
    ) {
        (Some("update"), _) | (Some("channel"), Some("set")) => {
            Some(update_advice(std::env::consts::OS, std::env::consts::ARCH))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    /// The embedded identity is exactly the stable `--version` line, so a
    /// cross-built binary's identity can be checked without running it; and
    /// its version literal must follow APOLLO_VERSION.
    #[test]
    fn embedded_identity_is_the_version_line() {
        let identity = super::APOLLO_IDENTITY;
        let line = identity
            .strip_prefix("\0APOLLO_IDENTITY=")
            .and_then(|rest| rest.strip_suffix('\0'))
            .expect("framed identity");
        // Every channel: the identity is the line `--version` prints.
        assert_eq!(line, super::version_line());
        assert_eq!(
            line,
            format!(
                "{} {} ({})",
                env!("CARGO_BIN_NAME"),
                super::APOLLO_VERSION,
                env!("APOLLO_BUILD_COMMIT")
            )
        );
        assert_eq!(super::APOLLO_VERSION, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn an_intel_mac_hears_that_there_is_no_newer_version() {
        assert_eq!(super::update_advice("macos", "x86_64"), super::LAST_FOR_INTEL_MACS);
        for (os, arch) in [("macos", "aarch64"), ("linux", "x86_64"), ("windows", "x86_64")] {
            assert_eq!(super::update_advice(os, arch), super::INSTALL_COMMAND, "{os} {arch}");
        }
        // The installer runs without Apollo, so it has the sentence of its own.
        let installer = include_str!("../../../install.sh").replace("{last}", "0.5.8");
        assert!(installer.contains(super::LAST_FOR_INTEL_MACS));
    }
}
