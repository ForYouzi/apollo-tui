//! The processes of a terminal as core lists them, and whether a shell waits there for a command.

use std::time::Duration;

use serde_json::{json, Value};

use crate::core::Core;
use crate::detect::processes::Processes;
use crate::place::{place, Ended, Run};

/// What core says about the processes of a terminal, or none when it can't tell.
pub(super) fn processes(core: &Core, terminal: &str) -> Option<Processes> {
    processes_within(core, terminal, Duration::from_secs(20))
}

/// The same, for somebody who can't wait long.
pub(super) fn processes_within(
    core: &Core,
    terminal: &str,
    patience: Duration,
) -> Option<Processes> {
    list(core, terminal, patience).map(|answer| Processes::read(&answer))
}

fn list(core: &Core, terminal: &str, patience: Duration) -> Option<Value> {
    core.call_for("terminal.processes", json!({"terminal": terminal}), patience)
        .map_err(|error| {
            tracing::debug!(
                "no list of the processes of {}: {}",
                crate::logging::terminal(terminal),
                crate::logging::known(&error)
            );
        })
        .ok()
}

/// The name of the shell in a terminal, when it waits for a command. What is typed into a script
/// that asks something would be its answer.
pub(super) fn idle_shell(core: &Core, terminal: &str, shell: u32) -> Option<String> {
    let answer = list(core, terminal, Duration::from_secs(20))?;
    let name = Processes::read(&answer).idle_shell(shell)?;
    let mut listed = answer["processes"].as_array()?.iter();
    let own = listed.find(|process| process["pid"] == shell)?;
    let argv: Vec<&str> = own["argv"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let kind = kind_of(&name);
    if runs_a_script(kind, &argv) {
        return None;
    }
    if has_line_editor(kind, &argv) && !place().facts().is_windows() && terminal_mode(shell).is_some_and(|mode| !is_at_prompt(&mode)) {
        return None;
    }
    Some(name)
}

/// `-zsh` and `/bin/zsh` are `zsh`.
fn kind_of(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name).trim_start_matches('-')
}

/// The shells whose editor is on only at their prompt. `ksh` reads an answer with it too.
fn has_line_editor(kind: &str, argv: &[&str]) -> bool {
    match kind {
        "zsh" => !argv.iter().any(|option| {
            let option = option.to_ascii_lowercase().replace('_', "");
            option.starts_with('+') && option.contains('z') || option.ends_with("nozle") || option.ends_with("no-zle")
        }),
        "bash" => !argv.contains(&"--noediting"),
        "tcsh" | "csh" => true,
        _ => false,
    }
}

/// Whether the shell of this command line runs a file or a text instead of what a person types.
fn runs_a_script(kind: &str, argv: &[&str]) -> bool {
    match kind {
        "sh" | "ash" | "bash" | "dash" | "zsh" | "ksh" | "mksh" => {}
        "csh" | "tcsh" => {
            let first = argv.iter().skip(1).find(|word| !word.starts_with('-'));
            return first.is_some() || argv.iter().skip(1).any(|word| word.starts_with('-') && word.contains('c'));
        }
        "fish" | "nu" => return runs_a_script_of_fish_or_nu(argv),
        _ => return false,
    }
    let mut reads_what_is_typed = false;
    let mut rest = argv.iter().skip(1);
    while let Some(option) = rest.next() {
        match *option {
            "-" | "--" => return rest.next().is_some() && !reads_what_is_typed,
            "--rcfile" | "--init-file" => _ = rest.next(),
            long if long.starts_with("--") => {}
            short if short.starts_with(['-', '+']) => {
                // What stands behind an `o` is the name of an option, here or in the next word.
                let end = short.find(['o', 'O']);
                let letters = &short[..end.unwrap_or(short.len())];
                if short.starts_with('-') {
                    if letters.contains('c') {
                        return true;
                    }
                    reads_what_is_typed |= letters.contains('s');
                }
                if end.is_some_and(|end| end + 1 == short.len()) {
                    rest.next();
                }
            }
            _ => return !reads_what_is_typed,
        }
    }
    false
}

fn runs_a_script_of_fish_or_nu(argv: &[&str]) -> bool {
    let mut rest = argv.iter().skip(1);
    while let Some(option) = rest.next() {
        match *option {
            "-c" | "--command" | "--commands" => return true,
            // These have a value behind them.
            "-C" | "--init-command" | "-d" | "--debug" | "-o" | "--debug-output" | "-f" | "--features" | "-e"
            | "--execute" | "--config" | "--env-config" | "--plugin-config" | "--log-level" => {
                rest.next();
            }
            option if option.starts_with("--command=") => return true,
            option if option.starts_with('-') => {}
            _ => return true,
        }
    }
    false
}

/// What `stty` says about the terminal of a shell on the machine of this process.
fn terminal_mode(shell: u32) -> Option<String> {
    const LOOK: &str = r#"if [ -e "/proc/$1/fd/0" ]; then exec stty -a <"/proc/$1/fd/0"; fi
name=$(ps -o tty= -p "$1") && exec stty -a <"/dev/${name%% *}""#;
    let ended = place().run(&Run {
        argv: &["/bin/sh", "-c", LOOK, "sh", &shell.to_string()],
        limit: Duration::from_secs(2),
        ..Run::default()
    });
    ended.ok().filter(Ended::succeeded).map(|ended| ended.text())
}

/// The editor of a line takes each key itself, without an echo. A command, and a shell that reads an
/// answer, leave at least one of both to the terminal. Only a hidden answer of one key looks the same.
fn is_at_prompt(mode: &str) -> bool {
    let has = |wanted| mode.split([' ', ';', '\n']).any(|word| word == wanted);
    has("-icanon") && has("-echo")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_with_a_script_does_not_wait_for_commands() {
        for (line, runs) in [
            ("zsh", false),
            ("-zsh", false),
            ("bash --norc --noediting", false),
            ("bash --rcfile file -i", false),
            ("bash -O extglob -l", false),
            ("zsh -o vi -i", false),
            ("sh -s one", false),
            ("sh -s -- one", false),
            ("sh +s ask.sh", true),
            ("bash -s -c question", true),
            ("zsh -onoclobber", false),
            ("bash -onocaseglob -i", false),
            ("zsh -oshwordsplit ask.sh", true),
            ("tcsh -l", false),
            ("tcsh -f ask.csh", true),
            ("csh -fc question", true),
            ("fish -l -C greet", false),
            ("fish ask.fish", true),
            ("fish --command=question", true),
            ("nu --config file", false),
            ("nu ask.nu", true),
            ("sh ask.sh", true),
            ("/bin/sh -e ask.sh one", true),
            ("bash -ic question", true),
            ("bash -o posix ask.sh", true),
            ("dash -- ask.sh", true),
            ("pwsh -File ask.ps1", false),
        ] {
            let argv: Vec<_> = line.split(' ').collect();
            assert_eq!(runs_a_script(kind_of(argv[0]), &argv), runs, "{line}");
        }
    }

    #[test]
    fn a_shell_without_its_line_editor_is_not_asked_for_it() {
        for (line, has_one) in [
            ("zsh -f", true),
            ("-zsh", true),
            ("zsh +Z", false),
            ("zsh -o nozle", false),
            ("zsh --no-zle", false),
            ("bash -l", true),
            ("bash --noediting", false),
            ("tcsh", true),
            ("ksh", false),
            ("sh", false),
            ("fish", false),
        ] {
            let argv: Vec<_> = line.split(' ').collect();
            assert_eq!(has_line_editor(kind_of(argv[0]), &argv), has_one, "{line}");
        }
    }

    /// As `stty -a` of macOS and of Linux writes it.
    #[test]
    fn a_line_editor_takes_the_echo_and_the_lines() {
        let macos = "speed 9600 baud; 24 rows; 80 columns;\nlflags: ICANON isig iexten ECHO echoe -echok echoke\n";
        let linux = "speed 38400 baud; rows 24; columns 80; line = 0;\nisig ICANON iexten ECHO echoe echok -echonl\n";
        for text in [macos, linux] {
            for (icanon, echo, at_prompt) in [
                ("-icanon", "-echo", true),
                ("icanon", "echo", false),
                ("-icanon", "echo", false),
                ("icanon", "-echo", false),
            ] {
                let mode = text.replace("ICANON", icanon).replace("ECHO", echo);
                assert_eq!(is_at_prompt(&mode), at_prompt, "{mode}");
            }
        }
    }
}
