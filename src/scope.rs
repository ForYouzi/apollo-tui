//! Apollo v0.1.0 scope cuts. Agent hooks (the `integration` commands and the
//! `integration.install`/`integration.uninstall` API) are not shipped: apollo
//! detects agents without hooks. SSH, remote and machines stay in scope.

/// What every refused hook entry point says.
pub(crate) const HOOKS_CUT: &str = "agent hooks are not part of apollo v0.1.0";

/// Whether agent hooks may be installed or removed. Off in v0.1.0; the code
/// behind it stays compiled so it can return without a rewrite.
pub(crate) const AGENT_HOOKS: bool = false;

pub(crate) fn hooks_refused() -> std::io::Error {
    std::io::Error::other(HOOKS_CUT)
}

/// The message for a command line apollo refuses outright, checked before
/// any CLI dispatch or root preflight. `args[0]` is the binary.
pub(crate) fn refuse_entry(args: &[String]) -> Option<&'static str> {
    match args.get(1).map(String::as_str) {
        Some("integration") if !AGENT_HOOKS => Some(HOOKS_CUT),
        _ => None,
    }
}

/// Whether the command line is `update` or `channel set`, with any args
/// (`--help`, `--session x`, anything), which apollo answers with
/// `brand::NO_SELF_UPDATE_MESSAGE` before parsing or root preflight. A
/// leading `--session <name>` is skipped.
pub(crate) fn refuses_self_update(args: &[String]) -> bool {
    if crate::brand::SELF_UPDATE {
        return false;
    }
    let mut rest = args.get(1..).unwrap_or_default();
    loop {
        match rest {
            [flag, _, tail @ ..] if flag == "--session" => rest = tail,
            [flag, tail @ ..] if flag.starts_with("--session=") => rest = tail,
            _ => break,
        }
    }
    match rest {
        [command, ..] if command == "update" => true,
        [command, sub, ..] => command == "channel" && sub == "set",
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        std::iter::once("apollo")
            .chain(words.iter().copied())
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn refuse_entry_matrix() {
        for refused in [
            &["integration", "install", "claude"][..],
            &["integration", "status"],
        ] {
            assert_eq!(refuse_entry(&args(refused)), Some(HOOKS_CUT), "{refused:?}");
        }
        for allowed in [
            &["pane", "run", "1", "--", "integration"][..],
            &["session", "list"],
            &["--remote", "h"],
            &["machine", "list"],
            &[],
        ] {
            assert_eq!(refuse_entry(&args(allowed)), None, "{allowed:?}");
        }
    }
}
