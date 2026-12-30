use std::ffi::{CString, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

pub(super) fn temp_root(name: &str) -> PathBuf {
    // Short: macOS caps unix socket paths at 104 bytes.
    let template = super::own_folders::root().join(format!("as-{name}.XXXXXX"));
    let mut bytes = CString::new(template.as_os_str().as_bytes())
        .expect("temp path has no NUL")
        .into_bytes_with_nul();
    let made = unsafe { libc::mkdtemp(bytes.as_mut_ptr().cast()) };
    assert!(
        !made.is_null(),
        "mkdtemp failed: {}",
        std::io::Error::last_os_error()
    );
    bytes.pop();
    PathBuf::from(OsString::from_vec(bytes))
}
