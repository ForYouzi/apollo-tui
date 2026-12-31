//! What a terminal starts: a program with its arguments, its folder and its variables.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};

#[derive(Clone, Debug, PartialEq)]
struct Variable {
    name: OsString,
    value: OsString,
    /// Set for this program; the others are those that a person has.
    own: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LaunchCommand {
    argv: Vec<OsString>,
    cwd: Option<OsString>,
    variables: BTreeMap<OsString, Variable>,
}

/// Windows knows a variable by any case of its name.
fn key(name: &OsStr) -> OsString {
    match name.to_str() {
        Some(name) if cfg!(windows) => name.to_lowercase().into(),
        _ => name.to_owned(),
    }
}

fn of_a_person((name, value): (OsString, OsString)) -> (OsString, Variable) {
    let own = false;
    (key(&name), Variable { name, value, own })
}

/// Puts the variables of the registry in place of older ones, those of the computer first. `PATH` of
/// the person stands behind that of the computer.
#[cfg(any(windows, test))]
fn take_over(
    variables: &mut BTreeMap<OsString, Variable>,
    [computer, person]: [Vec<(String, String)>; 2],
) {
    // The computer has the name of its own account there.
    let is_other_name = |name: &str| name.eq_ignore_ascii_case("username");
    let computer = computer.into_iter().filter(|(name, _)| !is_other_name(name));
    variables.extend(computer.map(|(name, value)| of_a_person((name.into(), value.into()))));
    for (name, value) in person {
        let mut value = OsString::from(value);
        if name.eq_ignore_ascii_case("path") {
            if let Some(before) = variables.get(&key(OsStr::new(&name))) {
                let mut both = before.value.clone();
                both.push(";");
                both.push(&value);
                value = both;
            }
        }
        variables.extend([of_a_person((name.into(), value))]);
    }
}

impl LaunchCommand {
    pub(crate) fn new(program: impl AsRef<OsStr>) -> Self {
        Self::from_argv(vec![program.as_ref().to_owned()])
    }

    /// The login shell of this person, which core starts by itself.
    pub(crate) fn login_shell() -> Self {
        Self::from_argv(Vec::new())
    }

    pub(crate) fn from_argv(argv: Vec<OsString>) -> Self {
        #[cfg_attr(not(windows), expect(unused_mut, reason = "only Windows has more"))]
        let mut variables = std::env::vars_os().map(of_a_person).collect();
        #[cfg(windows)]
        take_over(&mut variables, crate::platform::registry_variables());
        Self {
            argv,
            cwd: None,
            variables,
        }
    }

    pub(crate) fn is_login_shell(&self) -> bool {
        self.argv.is_empty()
    }

    pub(crate) fn args<S: AsRef<OsStr>>(&mut self, args: impl IntoIterator<Item = S>) {
        self.argv
            .extend(args.into_iter().map(|arg| arg.as_ref().to_owned()));
    }

    pub(crate) fn get_argv(&self) -> &[OsString] {
        &self.argv
    }

    pub(crate) fn env(&mut self, name: impl AsRef<OsStr>, value: impl AsRef<OsStr>) {
        let name = name.as_ref().to_owned();
        let value = value.as_ref().to_owned();
        let own = true;
        self.variables.insert(key(&name), Variable { name, value, own });
    }

    pub(crate) fn env_remove(&mut self, name: impl AsRef<OsStr>) {
        self.variables.remove(&key(name.as_ref()));
    }

    pub(crate) fn get_env(&self, name: impl AsRef<OsStr>) -> Option<&OsStr> {
        self.variables
            .get(&key(name.as_ref()))
            .map(|variable| variable.value.as_os_str())
    }

    pub(crate) fn cwd(&mut self, folder: impl AsRef<OsStr>) {
        self.cwd = Some(folder.as_ref().to_owned());
    }

    pub(crate) fn get_cwd(&self) -> Option<&OsStr> {
        self.cwd.as_deref()
    }

    /// The variables that were set for this program.
    pub(crate) fn own_env(&self) -> impl Iterator<Item = (&str, &str)> {
        self.variables
            .values()
            .filter(|variable| variable.own)
            .filter_map(|variable| Some((variable.name.to_str()?, variable.value.to_str()?)))
    }

    pub(crate) fn full_env(&self) -> impl Iterator<Item = (&str, &str)> {
        self.variables
            .values()
            .filter_map(|variable| Some((variable.name.to_str()?, variable.value.to_str()?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_variable_of_the_registry_counts_and_is_not_the_programs_own() {
        let mut command = LaunchCommand::new("shell");
        command.variables = [("PATH", "old"), ("KEPT", "1"), ("USERNAME", "me")]
            .map(|(name, value)| of_a_person((name.into(), value.into())))
            .into();
        let pairs = |list: &[(&str, &str)]| {
            let pair = |(name, value): &(&str, &str)| (name.to_string(), value.to_string());
            list.iter().map(pair).collect::<Vec<_>>()
        };
        let computer = pairs(&[("PATH", "C:\\Windows"), ("USERNAME", "SYSTEM"), ("BOTH", "computer")]);
        let person = pairs(&[("PATH", "C:\\git"), ("BOTH", "person"), ("PI_IMAGE_PROTOCOL", "none")]);
        take_over(&mut command.variables, [computer, person]);
        for (name, value) in [
            ("PATH", "C:\\Windows;C:\\git"),
            ("KEPT", "1"),
            ("USERNAME", "me"),
            ("BOTH", "person"),
            ("PI_IMAGE_PROTOCOL", "none"),
        ] {
            assert_eq!(command.get_env(name), Some(OsStr::new(value)), "{name}");
        }
        assert_eq!(command.own_env().count(), 0);
    }

    #[test]
    fn only_what_was_set_is_the_programs_own() {
        let mut command = LaunchCommand::new("shell");
        assert_eq!(command.own_env().count(), 0);
        assert!(command.get_env("PATH").is_some(), "the variables of this process count too");
        command.env("PATH", "/own");
        command.env("GONE", "1");
        command.env_remove("GONE");
        assert_eq!(command.own_env().collect::<Vec<_>>(), [("PATH", "/own")]);
        assert_eq!(command.full_env().filter(|(name, _)| *name == "PATH").count(), 1);
        command.env_remove("PATH");
        assert_eq!(command.get_env("PATH"), None);
        assert_eq!(command.own_env().count(), 0);
    }

    #[test]
    fn windows_knows_a_name_in_any_case() {
        let mut command = LaunchCommand::new("shell");
        command.env("Apollo_Case", "1");
        let found = command.get_env("APOLLO_CASE").is_some();
        assert_eq!(found, cfg!(windows));
        command.env("APOLLO_CASE", "2");
        let own: Vec<_> = command.own_env().collect();
        // The name stays as it was written last.
        assert!(own.contains(&("APOLLO_CASE", "2")));
        assert_eq!(own.len(), if cfg!(windows) { 1 } else { 2 });
    }

    #[test]
    fn the_login_shell_has_no_words() {
        assert!(LaunchCommand::login_shell().is_login_shell());
        let mut command = LaunchCommand::new("sh");
        command.args(["-c", "true"]);
        assert!(!command.is_login_shell());
        assert_eq!(command.get_argv(), ["sh", "-c", "true"]);
    }
}
