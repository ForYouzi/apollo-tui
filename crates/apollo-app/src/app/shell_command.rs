//! A command line in the words of the shell that reads it.

/// The command that runs `argv` in this shell and leaves the shell when that ends, also by Ctrl+C.
/// Not every shell reads the language of `sh`.
pub(super) fn before_a_shell(argv: &[String], shell: &[String]) -> Vec<String> {
    let line = |quote: fn(&str) -> String| -> String {
        let words: Vec<_> = argv.iter().map(|word| quoted(word, quote)).collect();
        words.join(" ")
    };
    let with = |program: &[String], more: &[&str]| -> Vec<String> {
        let more = more.iter().map(|word| (*word).to_owned());
        program.iter().cloned().chain(more).collect()
    };
    let path = shell.first().map_or("", String::as_str);
    // Without the trap, zsh and newer bash give up the whole line when Ctrl+C ends the agent. A
    // program that they start doesn't inherit it.
    let in_sh = |agent: &str| {
        let shell = shell_command_from_argv(shell).unwrap_or_default();
        format!("trap : INT; {agent}; exec {shell}")
    };
    let sh = ["/bin/sh".to_owned()];
    match path.rsplit('/').next().unwrap_or(path) {
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "mksh" | "ash" => {
            with(shell, &["-i", "-c", &in_sh(&line(in_single_quotes))])
        }
        // These two run it after their config, and go on.
        "fish" => with(shell, &["-C", &line(in_quotes_of_fish)]),
        "nu" => with(shell, &["-e", &format!("^{}", line(in_a_raw_string))]),
        // Its config can have the `PATH` of the agent. It has no way to go on by itself.
        "csh" | "tcsh" => {
            let agent = [path.to_owned(), "-c".to_owned(), line(in_quotes_of_csh)];
            let agent = shell_command_from_argv(&agent).unwrap_or_default();
            with(&sh, &["-c", &in_sh(&agent)])
        }
        _ => with(&sh, &["-c", &in_sh(&line(in_single_quotes))]),
    }
}

fn in_single_quotes(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

fn in_quotes_of_fish(word: &str) -> String {
    format!("'{}'", word.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// It looks for its history in quotes too.
fn in_quotes_of_csh(word: &str) -> String {
    in_single_quotes(word).replace('!', "\\!")
}

/// Text of nu in which nothing counts: `r#'text'#`.
fn in_a_raw_string(word: &str) -> String {
    let mut fence = "#".to_owned();
    while word.contains(&format!("'{fence}")) {
        fence.push('#');
    }
    format!("r{fence}'{word}'{fence}")
}

fn shell_command_from_argv(argv: &[String]) -> Option<String> {
    let mut parts = argv.iter();
    let first = shell_quote(parts.next()?);
    let mut command = first;
    for part in parts {
        command.push(' ');
        command.push_str(&shell_quote(part));
    }
    Some(command)
}

fn shell_quote(value: &str) -> String {
    quoted(value, in_single_quotes)
}

/// The word, in quotes if a shell could read something else in it.
fn quoted(value: &str, quote: fn(&str) -> String) -> String {
    if value.is_empty() {
        return "''".to_string();
    }
    if value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'_' | b'-' | b'.' | b'/' | b':' | b'@' | b'%' | b'+' | b'='
            )
    }) {
        return value.to_string();
    }
    quote(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each of these was tried in the real shell, but for the last one.
    #[test]
    fn each_shell_gets_the_agent_in_its_own_language() {
        let strings = |words: &[&str]| -> Vec<String> {
            words.iter().map(|word| (*word).to_owned()).collect()
        };
        let agent = strings(&["claude", "--resume", r"it's $HOME \ !"]);
        let in_sh = r"claude --resume 'it'\''s $HOME \ !'";
        let zsh = format!("trap : INT; {in_sh}; exec /bin/zsh -l");
        let other = format!("trap : INT; {in_sh}; exec /opt/elvish 'x y'");
        let in_csh = r"'claude --resume '\''it'\''\'\'''\''s $HOME \ \!'\'''";
        let csh = format!("trap : INT; /bin/tcsh -c {in_csh}; exec /bin/tcsh");
        let fish = r"claude --resume 'it\'s $HOME \\ !'";
        let nu = r"^claude --resume r#'it's $HOME \ !'#";
        for (shell, command) in [
            (&["/bin/zsh", "-l"][..], &["/bin/zsh", "-l", "-i", "-c", &zsh][..]),
            (&["/usr/bin/fish", "-l"], &["/usr/bin/fish", "-l", "-C", fish]),
            (&["/opt/nu"], &["/opt/nu", "-e", nu]),
            (&["/bin/tcsh"], &["/bin/sh", "-c", &csh]),
            (&["/opt/elvish", "x y"], &["/bin/sh", "-c", &other]),
        ] {
            assert_eq!(before_a_shell(&agent, &strings(shell)), strings(command));
        }
        assert_eq!(in_a_raw_string("a'#b"), "r##'a'#b'##");
    }

    #[test]
    fn shell_command_from_argv_quotes_resume_arguments() {
        let argv = vec![
            "claude".to_string(),
            "--resume".to_string(),
            "session with ' quote".to_string(),
        ];

        assert_eq!(
            shell_command_from_argv(&argv).as_deref(),
            Some("claude --resume 'session with '\\'' quote'")
        );
        assert_eq!(shell_command_from_argv(&[]), None);
    }
}
