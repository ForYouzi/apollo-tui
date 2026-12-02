//! Apollo brand identity: binary name, product name and version line.

/// The binary name as a literal, for `concat!` in `&'static str` commands.
macro_rules! bin_name {
    () => {
        "apollo"
    };
}
pub(crate) use bin_name;

pub const BIN_NAME: &str = bin_name!();
pub const APOLLO_VERSION: &str = "0.1.0";

/// The product name as a literal, for `concat!` in `&'static str` labels.
macro_rules! product {
    () => {
        "Apollo"
    };
}
pub(crate) use product;

pub const PRODUCT: &str = product!();

pub fn version_line() -> String {
    format!(
        "{BIN_NAME} {APOLLO_VERSION} (herdr {} {})",
        crate::build_info::BASE_VERSION,
        env!("APOLLO_BUILD_COMMIT")
    )
}

/// Apollo never updates its own binary: releases come from GitHub. The
/// agent-detection catalog check is separate and stays on.
pub const SELF_UPDATE: bool = false;

/// What `apollo update` and `apollo channel set` print instead of updating.
pub const NO_SELF_UPDATE_MESSAGE: &str = concat!(bin_name!(), " updates come from GitHub Releases");

/// Set to `1` in every pane, plugin command and custom command apollo starts.
pub const ENV: &str = "APOLLO_ENV";
pub const SESSION_ENV: &str = "APOLLO_SESSION";
pub const BIN_PATH_ENV: &str = "APOLLO_BIN_PATH";
pub const PANE_ID_ENV: &str = "APOLLO_PANE_ID";
pub const TAB_ID_ENV: &str = "APOLLO_TAB_ID";
pub const WORKSPACE_ID_ENV: &str = "APOLLO_WORKSPACE_ID";
pub const CONFIG_PATH_ENV: &str = "APOLLO_CONFIG_PATH";

#[cfg(test)]
mod tests {
    /// Production text of a source file: everything before its test module.
    fn production_text(source: &str) -> &str {
        let mut offset = 0;
        let mut lines = source.split_inclusive('\n').peekable();
        while let Some(line) = lines.next() {
            if line.trim_end() == "#[cfg(test)]" {
                if let Some(next) = lines.peek() {
                    let next = next.trim_end();
                    if next.starts_with("mod ") && next.ends_with('{') {
                        return &source[..offset];
                    }
                }
            }
            offset += line.len();
        }
        source
    }

    /// String literal contents in Rust source, skipping comments and chars.
    fn string_literals(source: &str) -> Vec<String> {
        let chars: Vec<char> = source.chars().collect();
        let mut literals = Vec::new();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            let next = chars.get(i + 1).copied();
            if c == '/' && next == Some('/') {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            } else if c == '/' && next == Some('*') {
                i += 2;
                while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                    i += 1;
                }
                i += 2;
            } else if c == '\'' {
                // Char literal ('x', '\n', '"') or a lifetime ('a).
                if next == Some('\\') {
                    i += 3;
                    while i < chars.len() && chars[i] != '\'' {
                        i += 1;
                    }
                    i += 1;
                } else if chars.get(i + 2) == Some(&'\'') {
                    i += 3;
                } else {
                    i += 1;
                }
            } else if c == 'r'
                && matches!(next, Some('"') | Some('#'))
                && (i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_'))
            {
                let mut j = i + 1;
                let mut hashes = 0;
                while chars.get(j) == Some(&'#') {
                    hashes += 1;
                    j += 1;
                }
                if chars.get(j) != Some(&'"') {
                    i += 1;
                    continue;
                }
                j += 1;
                let start = j;
                loop {
                    if j >= chars.len() {
                        break;
                    }
                    if chars[j] == '"' && (1..=hashes).all(|k| chars.get(j + k) == Some(&'#')) {
                        break;
                    }
                    j += 1;
                }
                literals.push(chars[start..j.min(chars.len())].iter().collect());
                i = j + 1 + hashes;
            } else if c == '"' {
                let mut j = i + 1;
                let mut literal = String::new();
                while j < chars.len() && chars[j] != '"' {
                    if chars[j] == '\\' {
                        literal.push(chars[j]);
                        j += 1;
                    }
                    if j < chars.len() {
                        literal.push(chars[j]);
                    }
                    j += 1;
                }
                literals.push(literal);
                i = j + 1;
            } else {
                i += 1;
            }
        }
        literals
    }

    /// A visible literal that names upstream Herdr instead of the brand.
    fn names_herdr(literal: &str) -> bool {
        literal.contains("Herdr") || literal.contains("herdr ") || literal.contains("`herdr")
    }

    /// A visible literal that spells the product instead of deriving it.
    fn hardcodes_product(literal: &str) -> bool {
        literal.contains(super::PRODUCT)
    }

    #[test]
    fn visible_strings_have_no_herdr() {
        let files = [
            (
                "client/shell/context_menu.rs",
                include_str!("client/shell/context_menu.rs"),
            ),
            (
                "client/shell/worktree_overlays.rs",
                include_str!("client/shell/worktree_overlays.rs"),
            ),
            (
                "client/shell/worktrees.rs",
                include_str!("client/shell/worktrees.rs"),
            ),
            ("client/errors.rs", include_str!("client/errors.rs")),
            ("client/handshake.rs", include_str!("client/handshake.rs")),
            (
                "client/shell/machine_diagnostics.rs",
                include_str!("client/shell/machine_diagnostics.rs"),
            ),
            ("app/mod.rs", include_str!("app/mod.rs")),
            (
                "cli/notification_bindings.rs",
                include_str!("cli/notification_bindings.rs"),
            ),
            ("cli/pane/bindings.rs", include_str!("cli/pane/bindings.rs")),
        ];
        let mut offenders = Vec::new();
        for (name, source) in files {
            for literal in string_literals(production_text(source)) {
                if names_herdr(&literal) || hardcodes_product(&literal) {
                    offenders.push(format!("{name}: {literal:?}"));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "visible strings still name Herdr:\n{}",
            offenders.join("\n")
        );
    }

    #[test]
    fn herdr_predicate_catches_backticked_bare_command() {
        assert!(names_herdr("Run `herdr` to reattach"));
        assert!(names_herdr("run herdr server"));
        assert!(!names_herdr("herdr.sock"));
        assert!(hardcodes_product("Use Apollo right-click menu"));
    }

    #[test]
    fn literal_scanner_skips_comments_and_chars() {
        let source = "// \"Herdr\"\nlet q = '\"'; let a: &'a str = \"x\"; /* \"y\" */ r#\"z\"#";
        assert_eq!(string_literals(source), vec!["x", "z"]);
    }

    #[test]
    fn production_text_stops_at_test_module_only() {
        let source = "a\n#[cfg(test)]\nmod helpers;\nb\n#[cfg(test)]\nmod tests {\nc\n}\n";
        assert_eq!(
            production_text(source),
            "a\n#[cfg(test)]\nmod helpers;\nb\n"
        );
    }
}
