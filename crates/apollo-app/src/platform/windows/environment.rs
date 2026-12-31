//! The variables that Windows keeps in the registry. A person can set one while Apollo runs, and an
//! installer adds to `PATH` there. This process has only those from its own start.

use std::ptr::{null, null_mut};

use windows_sys::Win32::System::Registry::*;

const OF_THE_COMPUTER: &str = r"System\CurrentControlSet\Control\Session Manager\Environment";
const OF_THE_PERSON: &str = "Environment";

/// Those of the computer, then those of the person.
pub(crate) fn registry_variables() -> [Vec<(String, String)>; 2] {
    [
        texts(HKEY_LOCAL_MACHINE, OF_THE_COMPUTER),
        texts(HKEY_CURRENT_USER, OF_THE_PERSON),
    ]
}

/// Every text in a key. What it says about other variables is filled in.
fn texts(root: HKEY, path: &str) -> Vec<(String, String)> {
    let mut key = null_mut();
    let path = super::wide_null(path);
    if unsafe { RegOpenKeyExW(root, path.as_ptr(), 0, KEY_QUERY_VALUE, &mut key) } != 0 {
        return Vec::new();
    }
    let mut found = Vec::new();
    // The longest that Windows allows for the name of a value, and for a variable.
    let (mut name, mut text) = (vec![0u16; 16 * 1024], vec![0u16; 32 * 1024]);
    for index in 0.. {
        let mut length = name.len() as u32;
        let status = unsafe {
            RegEnumValueW(
                key,
                index,
                name.as_mut_ptr(),
                &mut length,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if status != 0 {
            break;
        }
        let mut size = (text.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                key,
                null(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                text.as_mut_ptr().cast(),
                &mut size,
            )
        };
        // Something else than a text is no variable.
        if status == 0 {
            let written = &text[..size as usize / 2];
            let end = written.iter().position(|unit| *unit == 0);
            let value = &written[..end.unwrap_or(written.len())];
            found.push((
                String::from_utf16_lossy(&name[..length as usize]),
                String::from_utf16_lossy(value),
            ));
        }
    }
    unsafe { RegCloseKey(key) };
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_variable_is_read_when_it_was_set_a_moment_ago() {
        let path = format!(r"Software\apollo-variables-{}", std::process::id());
        let wide = super::super::wide_null(&path);
        let set = |name: &str, kind: u32, value: &[u16]| {
            let name = super::super::wide_null(name);
            let size = std::mem::size_of_val(value) as u32;
            let value = value.as_ptr().cast();
            let status = unsafe {
                RegSetKeyValueW(HKEY_CURRENT_USER, wide.as_ptr(), name.as_ptr(), kind, value, size)
            };
            assert_eq!(status, 0);
        };
        assert_eq!(texts(HKEY_CURRENT_USER, &path), []);
        set("Plain", REG_SZ, &super::super::wide_null("one two"));
        set("Path", REG_EXPAND_SZ, &super::super::wide_null(r"%SystemRoot%\tools"));
        set("Number", REG_DWORD, &[1, 0]);
        let mut found = texts(HKEY_CURRENT_USER, &path);
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide.as_ptr()) };
        found.sort();
        let tools = format!(r"{}\tools", std::env::var("SystemRoot").unwrap());
        let wanted = [("Path", tools.as_str()), ("Plain", "one two")];
        assert_eq!(found, wanted.map(|(name, value)| (name.to_owned(), value.to_owned())));
    }

    #[test]
    fn the_computer_has_a_path() {
        let [computer, _] = registry_variables();
        assert!(computer.iter().any(|(name, value)| name.eq_ignore_ascii_case("path") && !value.is_empty()));
    }
}
