use crate::agent::Os;

pub(super) fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

/// Starts a hook with an interpreter, so that the file needs no mark of a program.
fn with_shell(shell: &str, path: &str, action: Option<&str>) -> String {
    let action = action
        .map(|action| format!(" {action}"))
        .unwrap_or_default();
    format!("{shell} {}{action}", shell_single_quote(path))
}

/// How an agent on this system starts a hook.
pub(super) fn hook_command(os: Os, path: &str, action: Option<&str>) -> String {
    if os != Os::Windows {
        return with_shell("bash", path, action);
    }
    let action = action
        .map(|action| format!(" {action}"))
        .unwrap_or_default();
    format!(
        "powershell -NoProfile -ExecutionPolicy Bypass -File \"{}\"{action}",
        path.replace('"', "\\\"")
    )
}

/// The same for agents that lose the quotes of a command on Windows.
pub(super) fn encoded_hook_command(os: Os, path: &str, action: &str) -> String {
    if os != Os::Windows {
        return hook_command(os, path, Some(action));
    }
    let script = format!("& '{}' {action}", path.replace('\'', "''"));
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    format!(
        "powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand {}",
        base64(&bytes)
    )
}

pub(super) fn plain_shell_command(os: Os, path: &str, action: &str) -> String {
    if os == Os::Windows {
        hook_command(os, path, Some(action))
    } else {
        with_shell("sh", path, Some(action))
    }
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let bits = chunk.iter().enumerate().fold(0, |bits, (at, byte)| {
            bits | u32::from(*byte) << (16 - 8 * at)
        });
        for at in 0..4 {
            text.push(if at <= chunk.len() {
                DIGITS[(bits >> (18 - 6 * at) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_can_be_encoded_for_powershell() {
        let path = r"C:\Users\O'Neil λ\App Data\hooks\apollo-agent-state.ps1";
        let command = encoded_hook_command(Os::Windows, path, "session");
        let encoded = command
            .strip_prefix("powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand ")
            .unwrap();
        // `& 'C:\` in UTF-16.
        assert!(encoded.starts_with("JgAgACcAQwA6AFwA"), "{encoded}");
        for (bytes, text) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(bytes.as_bytes()), text);
        }
    }

    #[test]
    fn a_path_keeps_its_quotes() {
        assert_eq!(
            hook_command(Os::Linux, "/home/o'neil/a b.sh", Some("session")),
            r#"bash '/home/o'"'"'neil/a b.sh' session"#
        );
        assert_eq!(
            hook_command(Os::Windows, r"C:\a b\c.ps1", None),
            r#"powershell -NoProfile -ExecutionPolicy Bypass -File "C:\a b\c.ps1""#
        );
    }
}
