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
    } else {
        quote_posix_arg
    };
    let words: Vec<_> = argv.iter().map(|word| quote(word)).collect();
    (!words.is_empty()).then(|| words.join(" "))
}

fn quote_posix_arg(value: &str) -> String {
    let is_plain = |ch: char| {
        ch.is_ascii_alphanumeric()
            || matches!(ch, '@' | '%' | '_' | '+' | '=' | ':' | ',' | '.' | '/' | '-')
    };
    if !value.is_empty() && value.chars().all(is_plain) {
        return value.to_string();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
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
    let command_line = args
        .iter()
        .map(|arg| quote_windows_command_line_arg(arg))
        .collect::<Vec<_>>()
        .join(" ");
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
        super::quote_powershell_arg(&command_line),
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
