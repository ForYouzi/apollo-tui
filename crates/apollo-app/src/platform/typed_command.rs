//! What to type in a shell to start a program. The shell can be on a machine of another system.

/// The line for this shell on the machine that this process works on.
pub(crate) fn interactive_shell_command(argv: &[String], shell_name: &str) -> Option<String> {
    if crate::place::place().facts().is_windows() {
        windows_shell_command(argv, shell_name)
    } else {
        unix_shell_command(argv, shell_name)
    }
}

fn unix_shell_command(argv: &[String], shell_name: &str) -> Option<String> {
    let quote = if super::is_powershell_process_name(shell_name) {
        super::quote_powershell_arg
    } else if super::normalized_process_name(shell_name) == "fish" {
        quote_fish_arg
    } else {
        quote_posix_arg
    };
    let words: Vec<_> = argv.iter().map(|word| quote(word)).collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// Whether no shell of Unix sees more in it than letters.
fn is_plain(value: &str) -> bool {
    let is_letter = |ch: char| {
        ch.is_ascii_alphanumeric()
            || matches!(ch, '@' | '%' | '_' | '+' | '=' | ':' | ',' | '.' | '/' | '-')
    };
    !value.is_empty() && value.chars().all(is_letter)
}

fn quote_posix_arg(value: &str) -> String {
    if is_plain(value) {
        return value.to_string();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Between single quotes, fish knows `\\` and `\'`.
fn quote_fish_arg(value: &str) -> String {
    if is_plain(value) {
        return value.to_string();
    }
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn windows_shell_command(argv: &[String], shell_name: &str) -> Option<String> {
    let shell_name = shell_name.to_ascii_lowercase();
    let powershell = shell_name.contains("powershell") || shell_name.contains("pwsh");
    let script = powershell_agent_script(argv)?;
    if powershell {
        Some(script)
    } else {
        let (name, value) = super::ONLY_IN_PATH;
        let script = format!("$env:{name}='{value}'; {script}");
        Some(encoded_powershell_command(&script, shell_name.contains("cmd")))
    }
}

fn powershell_agent_script(argv: &[String]) -> Option<String> {
    let (program, args) = argv.split_first()?;
    if args.is_empty() {
        return Some(format!("& {}", super::quote_powershell_arg(program)));
    }

    let powershell_args = args
        .iter()
        .map(|arg| super::quote_powershell_arg(arg))
        .collect::<Vec<_>>()
        .join(" ");
    let line_with = |quote: fn(&str) -> String| {
        let words: Vec<_> = args.iter().map(|arg| quote(arg)).collect();
        super::quote_powershell_arg(&words.join(" "))
    };
    let mut line = line_with(quote_windows_command_line_arg);
    // A script like `claude.cmd` has other rules than a program.
    let for_script = line_with(quote_batch_arg);
    if for_script != line {
        line = format!(
            "$(if($found.Source -match '\\.(cmd|bat)$'){{{for_script}}}else{{{line}}})"
        );
    }
    // Start-Process gets the path that PowerShell found: it would take a program of the current
    // folder for a bare name that is not in `PATH`.
    // Windows PowerShell 5.1's Start-Process -Wait can fail if a short-lived
    // shim exits before its process tree is enrolled for waiting. Wait on the
    // launched process instead. Keep variables scoped to the script block and
    // never exit the interactive shell that submitted the command.
    Some(format!(
        "& {{ $found = Get-Command {} -ErrorAction Stop | Select-Object -First 1; if($found.CommandType -ne 'Application'){{& $found {}}}else{{ $child = Start-Process -FilePath $found.Source -ArgumentList {} -NoNewWindow -PassThru -ErrorAction Stop; try {{ $child.WaitForExit() }} finally {{ $child.Dispose() }} }} }}",
        super::quote_powershell_arg(program),
        powershell_args,
        line,
    ))
}

/// `cmd` would take a `powershell.exe` of the current folder.
fn encoded_powershell_command(script: &str, for_cmd: bool) -> String {
    use base64::Engine as _;

    let utf16 = script
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
    let program = match for_cmd {
        true => r"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe",
        false => "powershell.exe",
    };
    format!("{program} -NoLogo -NoProfile -EncodedCommand {encoded}")
}

fn quote_windows_command_line_arg(value: &str) -> String {
    if !value.is_empty()
        && !value
            .chars()
            .any(|ch| matches!(ch, ' ' | '\t' | '\n' | '\x0b' | '"'))
    {
        return value.to_string();
    }

    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for ch in value.chars() {
        if ch == '\\' {
            backslashes += 1;
            continue;
        }
        if ch == '"' {
            quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
        } else {
            quoted.push_str(&"\\".repeat(backslashes));
        }
        backslashes = 0;
        quoted.push(ch);
    }
    quoted.push_str(&"\\".repeat(backslashes * 2));
    quoted.push('"');
    quoted
}

/// An argument for a script of `cmd`, as the standard library of Rust writes it for one: a quote is
/// doubled, and `%%cd:~,%` becomes `%`. It counts on the settings that Windows has for `cmd`: with
/// extensions, and without delayed expansion. Nobody starts an agent with a line break in here.
fn quote_batch_arg(value: &str) -> String {
    let is_letter = |ch: char| {
        ch.is_ascii_alphanumeric()
            || matches!(ch, '#' | '$' | '*' | '+' | '-' | '.' | '/' | ':' | '?' | '@' | '\\' | '_')
    };
    if !value.is_empty() && !value.ends_with('\\') && value.chars().all(is_letter) {
        return value.to_string();
    }
    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for ch in value.chars() {
        match ch {
            '"' => quoted.push_str(&"\\".repeat(backslashes)),
            '%' => quoted.push_str("%%cd:~,"),
            _ => {}
        }
        if ch == '"' {
            quoted.push('"');
        }
        backslashes = if ch == '\\' { backslashes + 1 } else { 0 };
        quoted.push(ch);
    }
    quoted.push_str(&"\\".repeat(backslashes));
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Arguments with the signs that shells know.
    const ARGUMENTS: [&str; 22] = [
        "",
        "two words",
        "fix a & next",
        "a&next",
        "a|next",
        "<in",
        ">out",
        "^&next",
        "%PATH%",
        "100%",
        "say \"hi\" & next",
        "one\" & next",
        "don't; next",
        "don\u{2019}t; next",
        "$(next) `next` $HOME",
        "ends with \\",
        "\\'; next #",
        "\\\" & next",
        "wow! !!",
        "* ~ {a,b} [c]",
        "--%",
        "caf\u{e9}",
    ];

    fn argv() -> Vec<String> {
        ["pi"].iter().chain(&ARGUMENTS).map(|word| (*word).to_owned()).collect()
    }

    /// Every shell that is installed here gets the line and starts a program that writes down its
    /// arguments.
    #[cfg(unix)]
    #[test]
    fn the_shells_here_pass_every_argument_on_as_it_is() {
        use std::os::unix::fs::PermissionsExt as _;

        let folder = std::env::temp_dir().join(format!("apollo-typed-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let program = folder.join("pi");
        std::fs::write(&program, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut path = vec![folder.clone()];
        path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        let path = std::env::join_paths(path).unwrap();
        let mut ran = 0;
        for shell in ["sh", "bash", "zsh", "dash", "fish", "pwsh"] {
            let mut run = std::process::Command::new(shell);
            if shell == "pwsh" {
                run.arg("-NoProfile");
            }
            run.args(["-c", &interactive_shell_command(&argv(), shell).unwrap()]);
            let Ok(ended) = run.env("PATH", &path).current_dir(&folder).output() else {
                continue;
            };
            let said = String::from_utf8(ended.stdout).unwrap();
            // PowerShell keeps this one for itself, in any quotes.
            let its_own = |word: &&&str| shell != "pwsh" || **word != "--%";
            let asked: Vec<_> = ARGUMENTS.iter().filter(its_own).copied().collect();
            assert_eq!(said.lines().collect::<Vec<_>>(), asked, "{shell}");
            ran += 1;
        }
        assert!(ran > 0);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1, "something wrote a file");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn fish_gets_its_own_quotes() {
        let line = unix_shell_command(&argv(), "fish").unwrap();
        for quoted in [r"'fix a & next'", r"'don\'t; next'", r"'ends with \\'", r"'\\\'; next #'"] {
            assert!(line.contains(quoted), "{quoted} is not in {line}");
        }
    }

    /// The line for `cmd` is an encoded script of PowerShell.
    #[test]
    fn the_line_for_cmd_is_encoded() {
        use base64::Engine as _;

        let line = windows_shell_command(&argv(), "cmd.exe").unwrap();
        let (program, script) = line.rsplit_once(' ').unwrap();
        assert_eq!(
            program,
            r"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe -NoLogo -NoProfile -EncodedCommand"
        );
        assert!(script.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)));
        let bytes = base64::engine::general_purpose::STANDARD.decode(script).unwrap();
        let units: Vec<_> = bytes.as_chunks::<2>().0.iter().map(|two| u16::from_le_bytes(*two)).collect();
        let script = String::from_utf16(&units).unwrap();
        let inner = windows_shell_command(&argv(), "powershell.exe").unwrap();
        assert_eq!(script, format!("$env:NoDefaultCurrentDirectoryInExePath='1'; {inner}"));
    }

    /// The parts of a script of PowerShell that are not between quotes.
    fn outside_quotes(script: &str) -> String {
        let is_quote = |c: char| matches!(c, '\'' | '\u{2018}'..='\u{201b}');
        let mut outside = String::new();
        let mut letters = script.chars().peekable();
        let mut inside = false;
        while let Some(letter) = letters.next() {
            if !is_quote(letter) {
                if !inside {
                    outside.push(letter);
                }
            } else if inside && letters.peek().is_some_and(|next| is_quote(*next)) {
                letters.next();
            } else {
                inside = !inside;
            }
        }
        assert!(!inside, "a quote is open at the end of {script}");
        outside
    }

    #[test]
    fn powershell_gets_every_argument_between_quotes() {
        for name in ["powershell.exe", "pwsh.exe"] {
            let script = windows_shell_command(&argv(), name).unwrap();
            let outside = outside_quotes(&script);
            assert!(!outside.contains("next") && !outside.contains("HOME"), "{outside}");
        }
    }

    #[test]
    fn a_script_gets_its_arguments_between_quotes() {
        for (argument, quoted) in [
            ("--model", "--model"),
            ("", r#""""#),
            ("a&next", r#""a&next""#),
            ("^&next", r#""^&next""#),
            ("one\" & next", r#""one"" & next""#),
            ("\\\" & next", r#""\\"" & next""#),
            ("ends with \\", r#""ends with \\""#),
            ("%PATH%", r#""%%cd:~,%PATH%%cd:~,%""#),
        ] {
            assert_eq!(quote_batch_arg(argument), quoted, "{argument}");
        }
        for argument in ARGUMENTS {
            // `cmd` turns its quotes on and off with each one, and never knows a backslash.
            let mut inside = false;
            for letter in quote_batch_arg(argument).chars() {
                inside ^= letter == '"';
                assert!(inside || !"&|<>^".contains(letter), "{argument}");
            }
            assert!(!inside, "{argument}");
        }
    }
}
