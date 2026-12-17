//! OS entropy and private credential-file operations for agent mailboxes.
//!
//! The caller creates the private parent explicitly. These operations never
//! repair existing permissions, follow directory links, or log credential data.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

const MAX_FILE_BYTES: usize = 128;

/// Obtain 256 bits directly from the operating system's cryptographic RNG.
pub fn generate_secret() -> io::Result<[u8; 32]> {
    let mut secret = [0; 32];
    #[cfg(unix)]
    File::open("/dev/urandom")?.read_exact(&mut secret)?;
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Cryptography::{
            BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        };
        // SAFETY: the writable buffer is exactly the supplied size; a null
        // algorithm handle is required for the system-preferred RNG flag.
        native::nt_result(unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                secret.as_mut_ptr(),
                secret.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        })?;
    }
    #[cfg(not(any(unix, windows)))]
    return Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "OS entropy unavailable",
    ));
    #[cfg(any(unix, windows))]
    Ok(secret)
}

/// An exclusively created, empty file. Only a successful `write_sync` commits it.
/// No Debug or Display implementation may expose credential contents.
pub struct PrivateCredentialFile {
    file: File,
    parent: native::Parent,
    committed: bool,
}

/// Reserve a new credential file in an existing, strictly private directory.
pub fn reserve_private(path: &Path) -> io::Result<PrivateCredentialFile> {
    let parent = native::Parent::open(path)?;
    let file = parent.create()?;
    // Arm cleanup before any fallible operation on the newly created file.
    let reserved = PrivateCredentialFile {
        file,
        parent,
        committed: false,
    };
    reserved.parent.prepare_created(&reserved.file)?;
    reserved.parent.validate(&reserved.file)?;
    Ok(reserved)
}

impl PrivateCredentialFile {
    /// Write exactly 64 ASCII hex digits followed by a newline, then sync.
    /// On failure, Drop attempts to remove only this uncommitted reservation.
    pub fn write_sync(mut self, contents: &str) -> io::Result<()> {
        validate_contents(contents.as_bytes())?;
        self.parent.validate(&self.file)?;
        self.file.write_all(contents.as_bytes())?;
        self.file.sync_all()?;
        self.parent.validate(&self.file)?;
        self.parent.sync()?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for PrivateCredentialFile {
    fn drop(&mut self) {
        if !self.committed {
            self.parent.remove_created(&self.file);
        }
    }
}

/// Read one strictly private, regular, single-link credential file.
/// The result includes its newline. Read at most 128 bytes plus an overflow byte.
pub fn read_private(path: &Path) -> io::Result<String> {
    let parent = native::Parent::open(path)?;
    let mut file = parent.read()?;
    parent.validate(&file)?;
    if file.metadata()?.len() > MAX_FILE_BYTES as u64 {
        return Err(invalid_contents());
    }
    let mut bytes = [0; MAX_FILE_BYTES + 1];
    let mut length = 0;
    while length < bytes.len() {
        match file.read(&mut bytes[length..]) {
            Ok(0) => break,
            Ok(count) => length += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    parent.validate(&file)?;
    validate_contents(&bytes[..length])?;
    // Validation guarantees ASCII; the error deliberately carries no contents.
    Ok(std::str::from_utf8(&bytes[..length])
        .map_err(|_| invalid_contents())?
        .to_owned())
}

fn validate_contents(bytes: &[u8]) -> io::Result<()> {
    if bytes.len() != 65 || bytes[64] != b'\n' || !bytes[..64].iter().all(u8::is_ascii_hexdigit) {
        return Err(invalid_contents());
    }
    Ok(())
}

fn invalid_contents() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid credential file format")
}

fn unsafe_path() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "credential path is not private",
    )
}

#[cfg(unix)]
mod native {
    use super::*;
    use std::ffi::{CStr, CString};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::Component;

    pub(super) struct Parent {
        directory: File,
        name: CString,
    }

    impl Parent {
        pub(super) fn open(path: &Path) -> io::Result<Self> {
            let path = if path.is_absolute() {
                path.to_owned()
            } else {
                std::env::current_dir()?.join(path)
            };
            let mut components = path.components();
            let Some(Component::Normal(name)) = components.next_back() else {
                return Err(unsafe_path());
            };
            let name = CString::new(name.as_bytes()).map_err(|_| unsafe_path())?;
            let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_DIRECTORY;
            let mut directory = open_at(libc::AT_FDCWD, c"/", flags)?;
            for component in components {
                let name = match component {
                    Component::RootDir | Component::CurDir => continue,
                    Component::Normal(name) => name.as_bytes(),
                    Component::ParentDir => b"..",
                    Component::Prefix(_) => return Err(unsafe_path()),
                };
                let name = CString::new(name).map_err(|_| unsafe_path())?;
                directory = open_at(directory.as_raw_fd(), &name, flags)?;
            }
            check_parent(&directory)?;
            Ok(Self { directory, name })
        }

        pub(super) fn create(&self) -> io::Result<File> {
            open_at(
                self.directory.as_raw_fd(),
                &self.name,
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        }

        pub(super) fn prepare_created(&self, file: &File) -> io::Result<()> {
            // Correct only the file we just created, on its held descriptor. A
            // restrictive umask must not produce an unusable committed file.
            if unsafe { libc::fchmod(file.as_raw_fd(), 0o600) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub(super) fn read(&self) -> io::Result<File> {
            open_at(
                self.directory.as_raw_fd(),
                &self.name,
                // Reject a FIFO via fstat rather than blocking on its open.
                libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        }

        pub(super) fn validate(&self, file: &File) -> io::Result<()> {
            check_parent(&self.directory)?;
            let metadata = file.metadata()?;
            if !metadata.is_file()
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.mode() & 0o7777 != 0o600
                || metadata.nlink() != 1
                || !self.names_file(file)
            {
                return Err(unsafe_path());
            }
            Ok(())
        }

        fn names_file(&self, file: &File) -> bool {
            let mut owned = std::mem::MaybeUninit::<libc::stat>::uninit();
            // SAFETY: File owns the live descriptor and fstat initializes owned.
            if unsafe { libc::fstat(file.as_raw_fd(), owned.as_mut_ptr()) } != 0 {
                return false;
            }
            let owned = unsafe { owned.assume_init() };
            let mut named = std::mem::MaybeUninit::<libc::stat>::uninit();
            // SAFETY: the held directory and NUL-terminated name stay live;
            // fstatat initializes the stat buffer only on success.
            if unsafe {
                libc::fstatat(
                    self.directory.as_raw_fd(),
                    self.name.as_ptr(),
                    named.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            } != 0
            {
                return false;
            }
            let named = unsafe { named.assume_init() };
            named.st_dev == owned.st_dev && named.st_ino == owned.st_ino
        }

        pub(super) fn sync(&self) -> io::Result<()> {
            self.directory.sync_all()
        }

        pub(super) fn remove_created(&self, file: &File) {
            // Refuse cleanup if another UID could now replace the name. Never
            // traverse the original pathname: its parent may have been renamed.
            let Ok(parent) = self.directory.metadata() else {
                return;
            };
            if parent.uid() != unsafe { libc::geteuid() }
                || parent.mode() & 0o022 != 0
                || !self.names_file(file)
            {
                return;
            }
            // shortcut: POSIX has no atomic unlink-if-inode operation. The
            // private parent excludes other UIDs; a hostile same-UID process
            // could still replace the name between fstatat and unlinkat.
            unsafe {
                libc::unlinkat(self.directory.as_raw_fd(), self.name.as_ptr(), 0);
            }
        }
    }

    fn check_parent(directory: &File) -> io::Result<()> {
        let metadata = directory.metadata()?;
        if !metadata.is_dir()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o7777 != 0o700
        {
            return Err(unsafe_path());
        }
        Ok(())
    }

    fn open_at(directory: libc::c_int, name: &CStr, flags: libc::c_int) -> io::Result<File> {
        // SAFETY: name is NUL-terminated. The mode is used only with O_CREAT;
        // C variadic arguments require integer promotion (mode_t is u16 on macOS).
        let fd = unsafe { libc::openat(directory, name.as_ptr(), flags, 0o600 as libc::c_uint) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a successful openat returns a new descriptor owned here.
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

// Evaluate permissions, not SDDL spelling (Windows can emit PAI and SID aliases).
#[cfg(any(windows, test))]
mod windows_security {
    #[derive(Clone, Copy)]
    pub(super) struct PrivateAcl {
        pub owner_matches: bool,
        pub protected: bool,
        pub present: bool,
        pub ace_count: u16,
        pub allow_full_access: bool,
        pub ace_flags: u8,
        pub trustee_matches: bool,
    }

    impl PrivateAcl {
        pub(super) fn validate(self) -> std::io::Result<()> {
            // Owners can rewrite DACLs; no foreign owner or extra/inherited ACE is private.
            if !(self.owner_matches && self.protected && self.present && self.ace_count == 1
                && self.allow_full_access && self.ace_flags == 0 && self.trustee_matches)
            {
                return Err(super::unsafe_path());
            }
            Ok(())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::PrivateAcl;

        #[test]
        fn private_acl_requires_exact_owner_protection_and_single_explicit_full_access_ace() {
            let private = PrivateAcl { owner_matches: true, protected: true, present: true,
                ace_count: 1, allow_full_access: true, ace_flags: 0, trustee_matches: true };
            assert!(private.validate().is_ok());
            for invalid in [
                PrivateAcl { owner_matches: false, ..private },
                PrivateAcl { protected: false, ..private },
                PrivateAcl { present: false, ..private },
                PrivateAcl { ace_count: 0, ..private },
                PrivateAcl { ace_count: 2, ..private },
                PrivateAcl { allow_full_access: false, ..private },
                PrivateAcl { trustee_matches: false, ..private },
            ] { assert!(invalid.validate().is_err()); }
            for flags in 1..=u8::MAX {
                assert!(PrivateAcl { ace_flags: flags, ..private }.validate().is_err());
            }
        }
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::{Component, Prefix};
    use std::ptr::{null, null_mut};
    use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
    use windows_sys::Wdk::Storage::FileSystem::{
        NtCreateFile, FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN,
        FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT,
    };
    use windows_sys::Win32::Foundation::{
        LocalFree, RtlNtStatusToDosError, HANDLE, INVALID_HANDLE_VALUE, OBJ_CASE_INSENSITIVE,
        OBJ_DONT_REPARSE, UNICODE_STRING,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        GetSecurityInfo, SDDL_REVISION_1,
        SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        GetAce, GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
        GetTokenInformation, IsValidAcl, IsValidSid, TokenUser, ACCESS_ALLOWED_ACE, ACE_HEADER,
        DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSID, SE_DACL_PROTECTED,
        TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FileDispositionInfo, GetFileInformationByHandle, GetFileType,
        SetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ALL_ACCESS, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
        FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
        FILE_TYPE_DISK, OPEN_EXISTING, READ_CONTROL, SYNCHRONIZE,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

    struct LocalAllocation(*mut c_void);

    impl Drop for LocalAllocation {
        fn drop(&mut self) {
            // SAFETY: this wrapper owns only LocalAlloc-backed API results.
            unsafe { LocalFree(self.0) };
        }
    }

    pub(super) struct Parent {
        // Keep every ancestor open without FILE_SHARE_DELETE. Relative NT opens
        // use these handles, never a pathname inspected before a separate open.
        ancestors: Vec<File>,
        name: Vec<u16>,
        current_sid: String,
    }

    impl Parent {
        pub(super) fn open(path: &Path) -> io::Result<Self> {
            let path = if path.is_absolute() {
                path.to_owned()
            } else {
                std::env::current_dir()?.join(path)
            };
            let mut components = path.components();
            let Some(Component::Prefix(prefix)) = components.next() else {
                return Err(unsafe_path());
            };
            let root = match prefix.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                    format!("\\\\?\\{}:\\", char::from(letter))
                        .encode_utf16()
                        .collect::<Vec<_>>()
                }
                Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                    let mut root = "\\\\?\\UNC\\".encode_utf16().collect::<Vec<_>>();
                    root.extend(component_name(server)?);
                    root.push(b'\\' as u16);
                    root.extend(component_name(share)?);
                    root.push(b'\\' as u16);
                    root
                }
                _ => return Err(unsafe_path()),
            };
            if components.next() != Some(Component::RootDir) {
                return Err(unsafe_path());
            }
            let Some(Component::Normal(name)) = components.next_back() else {
                return Err(unsafe_path());
            };
            let name = component_name(name)?;
            let mut root = root;
            root.push(0);
            let access = FILE_TRAVERSE | FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE;
            // SAFETY: root is NUL-terminated; no borrowed buffers escape.
            let handle = unsafe {
                CreateFileW(
                    root.as_ptr(),
                    access,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                    null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            let root = unsafe { File::from_raw_handle(handle) };
            check_kind(&root, true)?;
            let mut parent = Self {
                ancestors: vec![root],
                name,
                current_sid: current_user_sid()?,
            };
            for component in components {
                let name = match component {
                    Component::Normal(name) => component_name(name)?,
                    Component::CurDir => continue,
                    // Do not collapse .. across a possibly reparse component.
                    _ => return Err(unsafe_path()),
                };
                let directory = open_relative(
                    parent.directory()?.as_raw_handle(),
                    &name,
                    access,
                    FILE_OPEN,
                    FILE_DIRECTORY_FILE,
                    null(),
                )?;
                check_kind(&directory, true)?;
                parent.ancestors.push(directory);
            }
            check_security(parent.directory()?, &parent.current_sid)?;
            Ok(parent)
        }

        fn directory(&self) -> io::Result<&File> {
            self.ancestors.last().ok_or_else(unsafe_path)
        }

        pub(super) fn create(&self) -> io::Result<File> {
            // An elevated token can default to an Administrators owner. Set
            // the account owner as well as its private DACL during creation.
            let wide = format!("O:{}D:P(A;;FA;;;{})", self.current_sid, self.current_sid)
                .encode_utf16()
                .chain(Some(0))
                .collect::<Vec<_>>();
            let mut descriptor = null_mut();
            // SAFETY: the conversion allocates a self-contained descriptor.
            if unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            let descriptor = LocalAllocation(descriptor);
            open_relative(
                self.directory()?.as_raw_handle(),
                &self.name,
                // GENERIC_WRITE includes READ_CONTROL but not READ_ATTRIBUTES.
                FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES | DELETE,
                FILE_CREATE,
                FILE_NON_DIRECTORY_FILE,
                descriptor.0.cast(),
            )
        }

        pub(super) fn prepare_created(&self, _file: &File) -> io::Result<()> {
            // The exact protected DACL was supplied atomically at creation.
            Ok(())
        }

        pub(super) fn read(&self) -> io::Result<File> {
            open_relative(
                self.directory()?.as_raw_handle(),
                &self.name,
                FILE_GENERIC_READ,
                FILE_OPEN,
                FILE_NON_DIRECTORY_FILE,
                null(),
            )
        }

        pub(super) fn validate(&self, file: &File) -> io::Result<()> {
            for ancestor in &self.ancestors {
                check_kind(ancestor, true)?;
            }
            check_security(self.directory()?, &self.current_sid)?;
            let information = check_kind(file, false)?;
            if information.nNumberOfLinks != 1 {
                return Err(unsafe_path());
            }
            check_security(file, &self.current_sid)
        }

        pub(super) fn sync(&self) -> io::Result<()> {
            // The file itself was FlushFileBuffers'ed by File::sync_all.
            // Windows does not provide the Unix directory-fsync contract.
            Ok(())
        }

        pub(super) fn remove_created(&self, file: &File) {
            let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
            // SAFETY: mark the actual created handle for deletion, never a name.
            // Drop closes that handle even when another handle delays deletion.
            unsafe {
                SetFileInformationByHandle(
                    file.as_raw_handle(),
                    FileDispositionInfo,
                    (&disposition as *const FILE_DISPOSITION_INFO).cast(),
                    size_of::<FILE_DISPOSITION_INFO>() as u32,
                );
            }
        }
    }

    fn component_name(name: &std::ffi::OsStr) -> io::Result<Vec<u16>> {
        let wide = name.encode_wide().collect::<Vec<_>>();
        if wide.is_empty()
            || wide
                .iter()
                .any(|&ch| ch < 32 || matches!(ch, 34 | 42 | 47 | 58 | 60 | 62 | 63 | 92 | 124))
            || matches!(wide.last(), Some(32 | 46))
        {
            return Err(unsafe_path());
        }
        let text = name.to_string_lossy().to_ascii_uppercase();
        let base = text.split('.').next().ok_or_else(unsafe_path)?;
        if matches!(
            base,
            "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
        ) || ["COM", "LPT"].iter().any(|prefix| {
            base.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        }) {
            return Err(unsafe_path());
        }
        Ok(wide)
    }

    fn open_relative(
        parent: HANDLE,
        name: &[u16],
        access: u32,
        disposition: u32,
        kind: u32,
        descriptor: *const windows_sys::Win32::Security::SECURITY_DESCRIPTOR,
    ) -> io::Result<File> {
        let length = u16::try_from(name.len().checked_mul(2).ok_or_else(unsafe_path)?)
            .map_err(|_| unsafe_path())?;
        let name = UNICODE_STRING {
            Length: length,
            MaximumLength: length,
            Buffer: name.as_ptr().cast_mut(),
        };
        let attributes = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: parent,
            ObjectName: &name,
            Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
            SecurityDescriptor: descriptor,
            SecurityQualityOfService: null(),
        };
        let mut status = IO_STATUS_BLOCK::default();
        let mut handle = null_mut();
        // SAFETY: all buffers and the parent handle remain live during this
        // synchronous call. The single component cannot traverse another path.
        nt_result(unsafe {
            NtCreateFile(
                &mut handle,
                access,
                &attributes,
                &mut status,
                null(),
                FILE_ATTRIBUTE_NORMAL,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                disposition,
                kind | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
                null(),
                0,
            )
        })?;
        Ok(unsafe { File::from_raw_handle(handle) })
    }

    pub(super) fn nt_result(status: i32) -> io::Result<()> {
        if status < 0 {
            // NT APIs return NTSTATUS, not a thread-local GetLastError value.
            return Err(io::Error::from_raw_os_error(
                unsafe { RtlNtStatusToDosError(status) } as i32,
            ));
        }
        Ok(())
    }

    fn check_kind(file: &File, directory: bool) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
        let mut information = BY_HANDLE_FILE_INFORMATION::default();
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK
            || information.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || (information.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
        {
            return Err(unsafe_path());
        }
        Ok(information)
    }

    fn current_user_sid() -> io::Result<String> {
        let mut token = null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut length = 0;
        unsafe {
            GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut length)
        };
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        // Aligned storage contains TOKEN_USER and the SID it points into.
        let mut storage = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                storage.as_mut_ptr().cast(),
                length,
                &mut length,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the successful token query initialized an aligned TOKEN_USER;
        // storage owns its embedded SID throughout the conversion.
        let user = unsafe { &*storage.as_ptr().cast::<TOKEN_USER>() };
        unsafe { sid_string(user.User.Sid) }
    }

    /// The nonnull SID must remain valid for the duration of this call.
    unsafe fn sid_string(sid: PSID) -> io::Result<String> {
        if sid.is_null() {
            return Err(unsafe_path());
        }
        let mut text = null_mut();
        if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let allocation = LocalAllocation(text.cast());
        // SAFETY: the successful conversion returned an owned NUL-terminated
        // UTF-16 string; LocalAllocation releases it after copying.
        unsafe { widestring::U16CStr::from_ptr_str(allocation.0.cast()) }
            .to_string()
            .map_err(|_| unsafe_path())
    }

    #[cfg(test)]
    #[test]
    fn native_private_acl_accepts_equivalent_control_flags_and_sid_aliases() {
        let current = current_user_sid().unwrap();
        for flags in ["P", "PAI", "PARAI"] {
            let sddl = format!("O:{current}D:{flags}(A;;FA;;;{current})")
                .encode_utf16().chain(Some(0)).collect::<Vec<_>>();
            let mut descriptor = null_mut();
            assert_ne!(unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(), SDDL_REVISION_1, &mut descriptor, null_mut(),
                )
            }, 0);
            let descriptor = LocalAllocation(descriptor);
            assert!(validate_descriptor(&descriptor, &current).is_ok(), "flags={flags}");
        }
        for dacl in [
            format!("D:(A;;FA;;;{current})"),
            "D:P".into(), "D:NO_ACCESS_CONTROL".into(),
            format!("D:P(A;;FR;;;{current})"),
            format!("D:P(A;OICI;FA;;;{current})"),
            format!("D:P(A;ID;FA;;;{current})"),
            format!("D:P(A;;FA;;;{current})(A;;FA;;;SY)"),
            format!("D:P(D;;FA;;;{current})"),
            "D:P(A;;FA;;;WD)".into(),
        ] {
            let sddl = format!("O:{current}{dacl}").encode_utf16().chain(Some(0)).collect::<Vec<_>>();
            let mut descriptor = null_mut();
            assert_ne!(unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(), SDDL_REVISION_1, &mut descriptor, null_mut(),
                )
            }, 0);
            let descriptor = LocalAllocation(descriptor);
            assert!(validate_descriptor(&descriptor, &current).is_err(), "accepted {dacl}");
        }
    }

    #[cfg(test)]
    #[test]
    fn native_security_descriptor_rejects_foreign_owner_with_private_dacl() {
        let current = "S-1-5-21-100-200-300-1001";
        for (owner, accepted) in [
            (current, true),
            ("S-1-5-21-100-200-300-1002", false),
            ("S-1-5-18", false),
            ("S-1-5-32-544", false),
        ] {
            // Construct a real native descriptor without assigning a foreign
            // owner to an NTFS object (which would require extra privileges).
            let sddl = format!("O:{owner}D:P(A;;FA;;;{current})")
                .encode_utf16()
                .chain(Some(0))
                .collect::<Vec<_>>();
            let mut descriptor = null_mut();
            assert_ne!(
                unsafe {
                    ConvertStringSecurityDescriptorToSecurityDescriptorW(
                        sddl.as_ptr(),
                        SDDL_REVISION_1,
                        &mut descriptor,
                        null_mut(),
                    )
                },
                0
            );
            let descriptor = LocalAllocation(descriptor);
            assert_eq!(validate_descriptor(&descriptor, current).is_ok(), accepted);
        }
    }

    fn check_security(file: &File, current_sid: &str) -> io::Result<()> {
        let mut descriptor = null_mut();
        // SAFETY: File owns the live handle with READ_CONTROL. The successful
        // query allocates one descriptor containing both owner and DACL data.
        let error = unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor,
            )
        };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        let descriptor = LocalAllocation(descriptor);
        validate_descriptor(&descriptor, current_sid)
    }

    fn validate_descriptor(descriptor: &LocalAllocation, current_sid: &str) -> io::Result<()> {
        let mut owner = null_mut();
        let mut defaulted = 0;
        // SAFETY: the owned descriptor remains live while its borrowed owner SID
        // is extracted and copied. Missing owners are rejected, not defaulted.
        if unsafe { GetSecurityDescriptorOwner(descriptor.0, &mut owner, &mut defaulted) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let owner = unsafe { sid_string(owner) }?;
        let mut control = 0;
        let mut revision = 0;
        let mut present = 0;
        let mut dacl = null_mut();
        if unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) } == 0
            || unsafe { GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut dacl, &mut defaulted) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if present == 0 || dacl.is_null() || unsafe { IsValidAcl(dacl) } == 0 {
            return Err(unsafe_path());
        }
        // SAFETY: the OS-owned valid ACL remains live throughout this function.
        let ace_count = unsafe { (*dacl).AceCount };
        if ace_count != 1 { return Err(unsafe_path()); }
        let mut ace = null_mut();
        if unsafe { GetAce(dacl, 0, &mut ace) } == 0 { return Err(io::Error::last_os_error()); }
        if ace.is_null() { return Err(unsafe_path()); }
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        // ACCESS_ALLOWED_ACE_TYPE is zero. Reject every other layout before casting.
        if header.AceType != 0 || usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>() {
            return Err(unsafe_path());
        }
        let allowed = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
        let sid_offset = std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart);
        let sid_bytes = unsafe { ace.cast::<u8>().add(sid_offset) };
        // SID has an eight-byte header followed by SubAuthorityCount u32 values.
        // Bound its complete representation before calling any SID-reading API.
        if usize::from(header.AceSize) < sid_offset + 8 { return Err(unsafe_path()); }
        let sid_size = 8 + 4 * usize::from(unsafe { *sid_bytes.add(1) });
        if sid_offset + sid_size > usize::from(header.AceSize)
            || unsafe { IsValidSid(sid_bytes.cast()) } == 0
        { return Err(unsafe_path()); }
        // ConvertSidToStringSid emits full numeric SIDs, unlike SDDL's LA/SY aliases.
        let trustee = unsafe { sid_string(sid_bytes.cast()) }?;
        super::windows_security::PrivateAcl {
            owner_matches: owner == current_sid,
            protected: control & SE_DACL_PROTECTED != 0,
            present: true,
            ace_count,
            allow_full_access: allowed.Mask == FILE_ALL_ACCESS,
            ace_flags: header.AceFlags,
            trustee_matches: trustee == current_sid,
        }.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::{generate_secret, read_private, reserve_private, PrivateCredentialFile};
    use std::fs;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    // Public, synthetic test data; never use generated credentials in diagnostics.
    const CONTENTS: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n";
    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

    struct Directory(PathBuf);

    impl Directory {
        fn new() -> Self {
            // Resolve the test runner's temporary root only. Production paths must
            // never be canonicalized: doing so would hide a forbidden symlink.
            let root = std::env::temp_dir().canonicalize().unwrap();
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = root.join(format!(
                "apollo-mailbox-credentials-{}-{stamp}-{}",
                std::process::id(),
                NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            let directory = Self(path);
            make_private_directory(&directory.0);
            directory
        }

        fn file(&self) -> PathBuf {
            self.0.join("credential")
        }

        fn child(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir(&path).unwrap();
            make_private_directory(&path);
            path
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            // This exact scratch tree was created exclusively by this test.
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    fn make_private_directory(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[cfg(windows)]
    fn make_private_directory(path: &Path) {
        windows::set_dacl(path, "D:P(A;;FA;;;{user})");
        windows::assert_exact_private_dacl(path);
    }

    #[test]
    fn generate_secret_returns_distinct_nonzero_256_bit_values() {
        let first: [u8; 32] = generate_secret().expect("OS entropy is available");
        let second: [u8; 32] = generate_secret().expect("OS entropy is available");
        assert!(first.iter().any(|&byte| byte != 0));
        assert!(second.iter().any(|&byte| byte != 0));
        assert!(first != second);
    }

    #[test]
    fn private_file_round_trips_exact_hex_and_newline_after_sync() {
        let directory = Directory::new();
        let path = directory.file();
        let reserved: PrivateCredentialFile = reserve_private(&path).unwrap();
        reserved.write_sync(CONTENTS).unwrap();
        let contents: String = read_private(&path).unwrap();
        assert_eq!(contents, CONTENTS);
        assert_eq!(fs::read(&path).unwrap(), CONTENTS.as_bytes());
    }

    #[test]
    fn exclusive_reservation_never_overwrites_or_removes_an_existing_file() {
        let directory = Directory::new();
        let path = directory.file();
        reserve_private(&path)
            .unwrap()
            .write_sync(CONTENTS)
            .unwrap();
        assert!(matches!(
            reserve_private(&path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists
        ));
        assert_eq!(fs::read_to_string(path).unwrap(), CONTENTS);
    }

    #[test]
    fn uncommitted_drop_removes_only_its_created_file() {
        let directory = Directory::new();
        let unrelated = directory.0.join("unrelated");
        fs::write(&unrelated, b"keep").unwrap();
        let path = directory.file();
        let reserved = reserve_private(&path).unwrap();
        assert!(path.exists());
        drop(reserved);
        assert!(!path.exists());
        assert_eq!(fs::read(unrelated).unwrap(), b"keep");
        assert!(directory.0.is_dir());
    }

    #[test]
    fn invalid_write_cleans_its_reservation_without_disclosing_contents() {
        let directory = Directory::new();
        for invalid in ["not-a-credential".to_owned(), "f".repeat(129)] {
            let path = directory.file();
            let error = reserve_private(&path)
                .unwrap()
                .write_sync(&invalid)
                .unwrap_err();
            assert!(!error.to_string().contains(&invalid));
            assert!(!path.exists());
        }
    }

    #[test]
    fn read_rejects_noncanonical_or_oversized_credential_text() {
        let directory = Directory::new();
        let path = directory.file();
        reserve_private(&path)
            .unwrap()
            .write_sync(CONTENTS)
            .unwrap();
        let malformed = [
            Vec::new(),
            vec![b'a'; 64],
            format!("{}\n", "a".repeat(63)).into_bytes(),
            format!("{}\n", "g".repeat(64)).into_bytes(),
            format!("{}\r\n", "a".repeat(64)).into_bytes(),
            format!("{CONTENTS}\n").into_bytes(),
            vec![0xff; 65],
            vec![b'a'; 128],
            vec![b'a'; 129],
            vec![b'a'; 4096],
        ];
        for bytes in malformed {
            fs::write(&path, bytes).unwrap();
            assert!(read_private(&path).is_err());
        }
    }

    #[test]
    fn read_rejects_multiple_hard_links_and_directories() {
        let directory = Directory::new();
        let path = directory.file();
        reserve_private(&path)
            .unwrap()
            .write_sync(CONTENTS)
            .unwrap();
        let alias = directory.0.join("hard-link");
        fs::hard_link(&path, &alias).unwrap();
        assert!(read_private(&path).is_err());
        assert!(read_private(&alias).is_err());
        fs::remove_file(alias).unwrap();
        assert_eq!(read_private(&path).unwrap(), CONTENTS);
        assert!(read_private(&directory.child("not-a-file")).is_err());
    }

    #[test]
    fn missing_parent_is_not_created_or_repaired() {
        let directory = Directory::new();
        let parent = directory.0.join("missing");
        assert!(reserve_private(&parent.join("credential")).is_err());
        assert!(read_private(&parent.join("credential")).is_err());
        assert!(!parent.exists());
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

        #[test]
        fn created_file_is_current_uid_regular_single_link_and_exactly_0600() {
            let directory = Directory::new();
            let path = directory.file();
            let reserved = reserve_private(&path).unwrap();
            let metadata = fs::symlink_metadata(&path).unwrap();
            assert!(metadata.is_file());
            assert_eq!(metadata.uid(), unsafe { libc::geteuid() });
            assert_eq!(metadata.mode() & 0o7777, 0o600);
            assert_eq!(metadata.nlink(), 1);
            reserved.write_sync(CONTENTS).unwrap();
            assert_eq!(fs::metadata(path).unwrap().mode() & 0o7777, 0o600);
        }

        #[test]
        fn read_rejects_any_file_mode_other_than_0600_without_chmod() {
            let directory = Directory::new();
            let path = directory.file();
            reserve_private(&path)
                .unwrap()
                .write_sync(CONTENTS)
                .unwrap();
            for mode in [0o400, 0o640, 0o644, 0o660, 0o700, 0o1600, 0o4600] {
                fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
                assert!(read_private(&path).is_err(), "accepted mode {mode:o}");
                assert_eq!(fs::metadata(&path).unwrap().mode() & 0o7777, mode);
            }
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(read_private(&path).unwrap(), CONTENTS);
        }

        #[test]
        fn unsafe_immediate_parent_is_rejected_without_chmod() {
            let directory = Directory::new();
            let parent = directory.child("parent");
            let path = parent.join("credential");
            reserve_private(&path)
                .unwrap()
                .write_sync(CONTENTS)
                .unwrap();
            for mode in [0o500, 0o750, 0o755, 0o770, 0o777, 0o1700, 0o2700] {
                fs::set_permissions(&parent, fs::Permissions::from_mode(mode)).unwrap();
                assert!(reserve_private(&parent.join("new")).is_err());
                assert!(read_private(&path).is_err());
                assert_eq!(fs::metadata(&parent).unwrap().mode() & 0o7777, mode);
                assert!(!parent.join("new").exists());
            }
            fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(read_private(&path).unwrap(), CONTENTS);
        }

        #[test]
        fn symlinks_in_any_directory_component_and_final_name_are_rejected() {
            let directory = Directory::new();
            let actual = directory.child("actual");
            let private = actual.join("private");
            fs::create_dir(&private).unwrap();
            make_private_directory(&private);
            let credential = private.join("credential");
            reserve_private(&credential)
                .unwrap()
                .write_sync(CONTENTS)
                .unwrap();
            let ancestor_link = directory.0.join("ancestor-link");
            let parent_link = directory.0.join("parent-link");
            symlink(&actual, &ancestor_link).unwrap();
            symlink(&private, &parent_link).unwrap();
            for parent in [ancestor_link.join("private"), parent_link] {
                assert!(read_private(&parent.join("credential")).is_err());
                assert!(reserve_private(&parent.join("new")).is_err());
            }
            let final_link = private.join("final-link");
            symlink(&credential, &final_link).unwrap();
            assert!(read_private(&final_link).is_err());
            assert!(reserve_private(&final_link).is_err());
            let dangling = private.join("dangling");
            symlink(private.join("absent"), &dangling).unwrap();
            assert!(read_private(&dangling).is_err());
            assert!(reserve_private(&dangling).is_err());
            assert!(!private.join("absent").exists());
            assert!(!private.join("new").exists());
            assert_eq!(fs::read_to_string(credential).unwrap(), CONTENTS);
        }

        #[test]
        fn replacing_reserved_name_with_symlink_never_writes_or_deletes_replacement() {
            let directory = Directory::new();
            let outside = directory.0.join("outside");
            fs::write(&outside, b"unrelated").unwrap();
            for attempt_write in [false, true] {
                let path = directory.file();
                let reserved = reserve_private(&path).unwrap();
                let moved = directory.0.join("moved");
                fs::rename(&path, &moved).unwrap();
                symlink(&outside, &path).unwrap();
                if attempt_write {
                    assert!(reserved.write_sync(CONTENTS).is_err());
                } else {
                    drop(reserved);
                }
                assert!(fs::symlink_metadata(&path)
                    .unwrap()
                    .file_type()
                    .is_symlink());
                assert_eq!(fs::read(&outside).unwrap(), b"unrelated");
                fs::remove_file(path).unwrap();
                fs::remove_file(moved).unwrap();
            }
        }

        #[test]
        fn replacing_reserved_name_with_regular_file_never_deletes_replacement() {
            let directory = Directory::new();
            let path = directory.file();
            let reserved = reserve_private(&path).unwrap();
            fs::rename(&path, directory.0.join("moved")).unwrap();
            fs::write(&path, b"replacement").unwrap();
            drop(reserved);
            assert_eq!(fs::read(path).unwrap(), b"replacement");
        }

        #[test]
        fn drop_uses_held_parent_not_a_substituted_directory_symlink() {
            let directory = Directory::new();
            let parent = directory.child("parent");
            let outside = directory.child("outside");
            fs::write(outside.join("credential"), b"unrelated").unwrap();
            let reserved = reserve_private(&parent.join("credential")).unwrap();
            let moved = directory.0.join("moved");
            fs::rename(&parent, &moved).unwrap();
            symlink(&outside, &parent).unwrap();
            drop(reserved);
            assert!(!moved.join("credential").exists());
            assert_eq!(fs::read(outside.join("credential")).unwrap(), b"unrelated");
            assert!(fs::symlink_metadata(parent)
                .unwrap()
                .file_type()
                .is_symlink());
        }

        #[test]
        fn write_rechecks_file_and_parent_permissions_before_persisting() {
            let directory = Directory::new();
            let path = directory.file();
            let reserved = reserve_private(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(reserved.write_sync(CONTENTS).is_err());
            assert!(!path.exists());
            let reserved = reserve_private(&path).unwrap();
            fs::set_permissions(&directory.0, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(reserved.write_sync(CONTENTS).is_err());
            assert!(!path.exists());
            fs::set_permissions(&directory.0, fs::Permissions::from_mode(0o700)).unwrap();
        }

        #[test]
        fn fifo_reads_are_rejected_without_waiting_for_a_writer() {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt;

            let directory = Directory::new();
            let path = directory.file();
            let name = CString::new(path.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            assert!(read_private(&path).is_err());
            assert!(reserve_private(&path).is_err());
            assert!(!fs::symlink_metadata(path).unwrap().is_file());
        }

        #[test]
        fn additional_hard_link_before_write_is_rejected_without_removing_the_alias() {
            let directory = Directory::new();
            let path = directory.file();
            let reserved = reserve_private(&path).unwrap();
            let alias = directory.0.join("alias");
            fs::hard_link(&path, &alias).unwrap();
            assert!(reserved.write_sync(CONTENTS).is_err());
            assert!(!path.exists());
            assert!(fs::read(alias).unwrap().is_empty());
        }

        #[test]
        fn write_failure_removes_only_the_file_this_reservation_created() {
            const CHILD: &str = "APOLLO_MAILBOX_FILESIZE_TEST_ROOT";
            if let Some(root) = std::env::var_os(CHILD) {
                let root = PathBuf::from(root);
                let path = root.join("credential");
                let reserved = reserve_private(&path).unwrap();
                // The limit and ignored signal affect only this disposable child.
                let limit = libc::rlimit {
                    rlim_cur: 1,
                    rlim_max: 1,
                };
                unsafe {
                    assert_ne!(libc::signal(libc::SIGXFSZ, libc::SIG_IGN), libc::SIG_ERR);
                    assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
                }
                assert!(reserved.write_sync(CONTENTS).is_err());
                assert!(!path.exists());
                assert_eq!(fs::read(root.join("unrelated")).unwrap(), b"keep");
                return;
            }
            let directory = Directory::new();
            fs::write(directory.0.join("unrelated"), b"keep").unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "platform::mailbox_credentials::tests::unix::write_failure_removes_only_the_file_this_reservation_created",
                    "--nocapture",
                ])
                .env(CHILD, &directory.0)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(!directory.file().exists());
            assert_eq!(fs::read(directory.0.join("unrelated")).unwrap(), b"keep");
        }
    }

    #[cfg(windows)]
    mod windows {
        use super::*;
        use std::process::Command;

        fn powershell(path: &Path, template: &str, script: &str) -> String {
            let output = Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", script])
                .env("APOLLO_MAILBOX_TEST_PATH", path)
                .env("APOLLO_MAILBOX_TEST_DACL", template)
                .output()
                .unwrap();
            assert!(
                output.status.success() && output.stderr.is_empty(),
                "{output:?}"
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        }

        pub(super) fn set_dacl(path: &Path, template: &str) {
            powershell(
                path,
                template,
                r#"
$ErrorActionPreference = 'Stop'
$sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User
$sddl = $env:APOLLO_MAILBOX_TEST_DACL.Replace('{user}', $sid.Value)
# The fixture sets only the DACL and owner. Writing audit rules would require SeSecurityPrivilege.
$access = [System.Security.AccessControl.AccessControlSections]::Access
if ([System.IO.Directory]::Exists($env:APOLLO_MAILBOX_TEST_PATH)) {
    $acl = [System.Security.AccessControl.DirectorySecurity]::new()
    $acl.SetSecurityDescriptorSddlForm($sddl, $access)
    $acl.SetOwner($sid)
    [System.IO.Directory]::SetAccessControl($env:APOLLO_MAILBOX_TEST_PATH, $acl)
} else {
    $acl = [System.Security.AccessControl.FileSecurity]::new()
    $acl.SetSecurityDescriptorSddlForm($sddl, $access)
    $acl.SetOwner($sid)
    [System.IO.File]::SetAccessControl($env:APOLLO_MAILBOX_TEST_PATH, $acl)
}
"#,
            );
        }

        pub(super) fn assert_exact_private_dacl(path: &Path) {
            assert_eq!(
                powershell(
                    path,
                    "",
                    r#"
$ErrorActionPreference = 'Stop'
$sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$acl = if ([System.IO.Directory]::Exists($env:APOLLO_MAILBOX_TEST_PATH)) {
    [System.IO.Directory]::GetAccessControl($env:APOLLO_MAILBOX_TEST_PATH)
} else {
    [System.IO.File]::GetAccessControl($env:APOLLO_MAILBOX_TEST_PATH)
}
$owner = $acl.GetOwner([System.Security.Principal.SecurityIdentifier]).Value
if ($owner -cne $sid) { throw ('unexpected owner: ' + $owner) }
$descriptor = [System.Security.AccessControl.RawSecurityDescriptor]::new($acl.GetSecurityDescriptorBinaryForm(), 0)
if (-not $acl.AreAccessRulesProtected -or $null -eq $descriptor.DiscretionaryAcl -or $descriptor.DiscretionaryAcl.Count -ne 1) { throw 'DACL must be protected with exactly one ACE' }
$ace = $descriptor.DiscretionaryAcl[0]
if ($ace.AceType -ne [System.Security.AccessControl.AceType]::AccessAllowed -or $ace.AceFlags -ne [System.Security.AccessControl.AceFlags]::None -or $ace.AccessMask -ne 2032127 -or $ace.SecurityIdentifier.Value -cne $sid) { throw 'ACE must grant explicit full access only to the current user' }
Write-Output 'exact-private-dacl'
"#
                ),
                "exact-private-dacl"
            );
        }

        fn junction(link: &Path, destination: &Path) {
            let output = Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/j"])
                .arg(link)
                .arg(destination)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }

        #[test]
        fn committed_file_and_parent_have_only_the_current_sid_protected_full_access() {
            let directory = Directory::new();
            let path = directory.file();
            reserve_private(&path)
                .unwrap()
                .write_sync(CONTENTS)
                .unwrap();
            assert_exact_private_dacl(&directory.0);
            assert_exact_private_dacl(&path);
        }

        #[test]
        fn nonexact_file_and_parent_dacls_are_rejected_without_repair() {
            let directory = Directory::new();
            let parent = directory.child("parent");
            let path = parent.join("credential");
            reserve_private(&path)
                .unwrap()
                .write_sync(CONTENTS)
                .unwrap();
            for dacl in [
                "D:P(A;;FA;;;{user})(A;;FA;;;SY)",
                "D:P(A;;FA;;;{user})(A;;FA;;;BA)",
                "D:P(A;;FA;;;{user})(A;;FR;;;WD)",
                "D:P(A;OICI;FA;;;{user})",
                "D:(A;;FA;;;{user})",
            ] {
                set_dacl(&path, dacl);
                if dacl == "D:P(A;OICI;FA;;;{user})" {
                    // NTFS removes propagation flags from a non-container file.
                    // Verify the stored ACL really is private before accepting it;
                    // native descriptor tests still reject these flags when present.
                    assert_exact_private_dacl(&path);
                    assert_eq!(read_private(&path).unwrap(), CONTENTS);
                } else {
                    assert!(read_private(&path).is_err(), "accepted file DACL {dacl}");
                }
                set_dacl(&path, "D:P(A;;FA;;;{user})");
                set_dacl(&parent, dacl);
                assert!(read_private(&path).is_err(), "accepted parent DACL {dacl}");
                assert!(reserve_private(&parent.join("new")).is_err());
                assert!(!parent.join("new").exists());
                set_dacl(&parent, "D:P(A;;FA;;;{user})");
            }
            assert_eq!(read_private(&path).unwrap(), CONTENTS);
        }

        #[test]
        fn junctions_in_any_parent_component_and_final_symlinks_are_rejected() {
            let directory = Directory::new();
            let actual = directory.child("actual");
            let private = actual.join("private");
            fs::create_dir(&private).unwrap();
            make_private_directory(&private);
            let credential = private.join("credential");
            reserve_private(&credential)
                .unwrap()
                .write_sync(CONTENTS)
                .unwrap();
            let ancestor_link = directory.0.join("ancestor-link");
            let parent_link = directory.0.join("parent-link");
            junction(&ancestor_link, &actual);
            junction(&parent_link, &private);
            for parent in [ancestor_link.join("private"), parent_link.clone()] {
                assert!(read_private(&parent.join("credential")).is_err());
                assert!(reserve_private(&parent.join("new")).is_err());
            }
            let final_link = private.join("final-link");
            std::os::windows::fs::symlink_file(&credential, &final_link)
                .expect("native Windows qualification requires file-symlink privilege");
            assert!(read_private(&final_link).is_err());
            assert!(reserve_private(&final_link).is_err());
            assert!(!private.join("new").exists());
            assert_eq!(fs::read_to_string(&credential).unwrap(), CONTENTS);
            fs::remove_file(final_link).unwrap();
            fs::remove_dir(parent_link).unwrap();
            fs::remove_dir(ancestor_link).unwrap();
        }

        #[test]
        fn reservation_guards_native_file_and_parent_handles_against_substitution() {
            let directory = Directory::new();
            let parent = directory.child("parent");
            let path = parent.join("credential");
            let reserved = reserve_private(&path).unwrap();
            assert!(fs::rename(&path, parent.join("moved-file")).is_err());
            assert!(fs::remove_file(&path).is_err());
            assert!(fs::rename(&parent, directory.0.join("moved-parent")).is_err());
            drop(reserved);
            assert!(!path.exists());
            assert!(parent.is_dir());
        }

        #[test]
        fn native_write_failure_cleans_only_the_created_file() {
            use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
            use windows_sys::Win32::Storage::FileSystem::{
                LockFileEx, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
                LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
            };
            use windows_sys::Win32::System::IO::OVERLAPPED;

            let directory = Directory::new();
            let path = directory.file();
            let unrelated = directory.0.join("unrelated");
            fs::write(&unrelated, b"keep").unwrap();
            let reserved = reserve_private(&path).unwrap();
            let locked = fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                .open(&path)
                .unwrap();
            let mut overlapped = OVERLAPPED::default();
            assert_ne!(
                unsafe {
                    LockFileEx(
                        locked.as_raw_handle(),
                        LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                        0,
                        65,
                        0,
                        &mut overlapped,
                    )
                },
                0
            );
            assert!(reserved.write_sync(CONTENTS).is_err());
            drop(locked);
            assert!(!path.exists());
            assert_eq!(fs::read(unrelated).unwrap(), b"keep");
        }

        #[test]
        fn windows_alternate_stream_and_device_paths_are_rejected() {
            let directory = Directory::new();
            let path = directory.file();
            reserve_private(&path)
                .unwrap()
                .write_sync(CONTENTS)
                .unwrap();
            let stream = directory.0.join("credential:secret");
            assert!(reserve_private(&stream).is_err());
            assert!(read_private(&stream).is_err());
            assert!(reserve_private(&directory.0.join("NUL")).is_err());
            assert_eq!(read_private(&path).unwrap(), CONTENTS);
        }
    }
}
