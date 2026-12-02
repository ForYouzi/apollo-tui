//! Clears the apollo identity vars a developer's shell may export, so no test
//! child depends on them. Platform-neutral: `support/mod.rs` is unix-only.

/// Apollo vars a parent shell (often itself an apollo pane) may set.
pub const APOLLO_INHERITED_ENV: &[&str] = &[
    "APOLLO_SESSION",
    "APOLLO_ENV",
    "APOLLO_PANE_ID",
    "APOLLO_TAB_ID",
    "APOLLO_WORKSPACE_ID",
    "APOLLO_BIN_PATH",
    "APOLLO_CONFIG_PATH",
    "APOLLO_PANE_RUNTIME_ID",
    // herdr's config path is apollo's read-only base layer; a test sets its
    // own or reads none, never the developer's real one.
    "HERDR_CONFIG_PATH",
];

/// By value, so it chains right after `Command::new(..)` in any form.
pub trait WithoutApolloEnv {
    fn without_apollo_env(self) -> Self;
}

impl WithoutApolloEnv for std::process::Command {
    fn without_apollo_env(mut self) -> Self {
        for key in APOLLO_INHERITED_ENV {
            self.env_remove(key);
        }
        self
    }
}

impl WithoutApolloEnv for portable_pty::CommandBuilder {
    fn without_apollo_env(mut self) -> Self {
        for key in APOLLO_INHERITED_ENV {
            self.env_remove(key);
        }
        self
    }
}
