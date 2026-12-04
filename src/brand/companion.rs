use super::*;

/// Only an absent directory entry allows a PATH fallback. The record establishes
/// build compatibility, not authenticity; the installation directory is trusted.
pub(crate) fn sibling_server(self_exe: &Path) -> io::Result<Option<PathBuf>> {
    let client = self_exe.canonicalize()?;
    let path = client.with_file_name(format!("apollo-server{}", std::env::consts::EXE_SUFFIX));
    let invalid = |reason: &str| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "invalid apollo-server companion at {}: {reason}\nUse apollo and apollo-server from the same release, or place the client alone in a separate directory to use verified stock herdr on PATH.",
                path.display()
            ),
        )
    };
    match std::fs::symlink_metadata(&path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(invalid(&err.to_string())),
        Ok(_) => {}
    }
    let resolved = path
        .canonicalize()
        .map_err(|err| invalid(&err.to_string()))?;
    if !is_executable_file(&resolved) {
        return Err(invalid("not an executable file"));
    }
    if is_same_file(&resolved, &client) {
        return Err(invalid("points to the apollo client itself"));
    }
    if !crate::remote::has_local_executable_header(&resolved) {
        return Err(invalid(
            "not a native executable for this OS and architecture",
        ));
    }
    // Derive the scanner bytes from our own record, so neither the stock
    // binary nor the client acquires a second APOLLO_IDENTITY record.
    let (prefix, suffix) = APOLLO_IDENTITY
        .split_once("apollo ")
        .ok_or_else(|| invalid("missing client build identity"))?;
    let expected = format!("{prefix}apollo-server {suffix}");
    if !scan_binary(&resolved, prefix.as_bytes(), Some(expected.as_bytes()))
        .map_err(|err| invalid(&err.to_string()))?
    {
        return Err(invalid(&format!(
            "expected exactly one build identity matching apollo-server {}",
            suffix.trim_end_matches('\0')
        )));
    }
    Ok(Some(resolved))
}
