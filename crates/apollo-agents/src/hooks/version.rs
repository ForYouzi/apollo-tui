use crate::agent::Agent;

/// The oldest version of an agent that can run its hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeededVersion {
    label: &'static str,
    /// The command to ask the agent, on the machine that it runs on.
    pub argv: &'static [&'static str],
    pub at_least: &'static str,
}

pub fn needed_version(agent: Agent) -> Option<NeededVersion> {
    (agent == Agent::Kimi).then_some(NeededVersion {
        label: "kimi code",
        argv: &["kimi", "--version"],
        at_least: "0.14.0",
    })
}

fn version_triple(text: &str) -> Option<(u64, u64, u64)> {
    text.split_whitespace().find_map(|token| {
        let mut parts = token.trim_start_matches('v').splitn(3, '.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts
            .next()
            .and_then(|rest| {
                let digits = rest.find(|c: char| !c.is_ascii_digit());
                rest[..digits.unwrap_or(rest.len())].parse().ok()
            })
            .unwrap_or(0);
        Some((major, minor, patch))
    })
}

impl NeededVersion {
    /// Judges what the agent answered, `None` when it could not be asked. An agent that is too old
    /// is an error, one whose version is not clear only gives a warning.
    pub fn check(&self, answer: Option<&str>) -> Result<Option<String>, String> {
        let Self {
            label, at_least, ..
        } = self;
        let command = self.argv.join(" ");
        let Some(answer) = answer else {
            return Ok(Some(format!(
                "warning: could not run `{command}` to verify the installed version; hooks require {label} {at_least} or newer"
            )));
        };
        let Some(found) = version_triple(answer) else {
            return Ok(Some(format!(
                "warning: could not parse the {label} version from `{command}` output; hooks require {label} {at_least} or newer"
            )));
        };
        if Some(found) < version_triple(at_least) {
            return Err(format!(
                "{label} {}.{}.{} is too old: apollo hooks require {label} {at_least} or newer. upgrade {label}, then re-run install",
                found.0, found.1, found.2
            ));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_triple_parses_common_outputs() {
        assert_eq!(version_triple("0.14.0"), Some((0, 14, 0)));
        assert_eq!(version_triple("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(
            version_triple("kimi-code 0.14.0 (linux/x64)"),
            Some((0, 14, 0))
        );
        assert_eq!(version_triple("0.14"), Some((0, 14, 0)));
        assert_eq!(version_triple("0.14.1-beta.2"), Some((0, 14, 1)));
        assert_eq!(version_triple("no version here"), None);
        assert_eq!(version_triple(""), None);
    }

    #[test]
    fn an_agent_that_is_too_old_gets_no_hook() {
        assert_eq!(needed_version(Agent::Claude), None);
        let needed = needed_version(Agent::Kimi).unwrap();
        assert_eq!(needed.check(Some("kimi 0.14.0")), Ok(None));
        assert_eq!(needed.check(Some("0.15.0")), Ok(None));
        let old = needed.check(Some("0.12.1")).unwrap_err();
        assert!(old.contains("0.12.1") && old.contains("0.14.0") && old.contains("upgrade"));
        for answer in [None, Some("what?")] {
            let warning = needed.check(answer).unwrap().unwrap();
            assert!(warning.starts_with("warning:") && warning.contains("0.14.0"));
        }
    }
}
