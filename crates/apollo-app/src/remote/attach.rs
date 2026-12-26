//! Remote thin-client launcher over SSH command stdio.

#[cfg(unix)]
use super::process::wait_with_output_limit;
use super::{
    args::*,
    process::{wait_with_input_and_limit, wait_with_output_timeout, CancellablePipe, OwnedSshChild, PipeControl},
    restart_policy::*,
    shell_quote,
};
use base64::Engine as _;
use std::fs::{self, File};
use std::io::{self, IsTerminal, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

#[cfg(unix)]
use interprocess::local_socket::traits::Listener as _;
use interprocess::local_socket::traits::Stream as _;
use interprocess::local_socket::ListenerNonblockingMode;
use interprocess::TryClone as _;
use serde::Deserialize;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const BRIDGE_ACCEPT_POLL: Duration = Duration::from_millis(50);
const BRIDGE_IO_POLL: Duration = Duration::from_millis(1);
const BRIDGE_SOCKET_PERMISSION_MODE: u32 = 0o600;
const REMOTE_SERVER_SHUTDOWN_CONFIRM_TIMEOUT: Duration = Duration::from_secs(5);
const NONINTERACTIVE_SSH_COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
#[cfg(unix)]
const SHARED_LOGIN_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const INSTALLER_OUTPUT_LIMIT: usize = 256 * 1024;
/// A download on a slow connection, with the installer's own limits inside it.
const REMOTE_INSTALL_TIMEOUT: Duration = Duration::from_secs(900);
#[cfg(unix)]
const SSH_CONTROL_TIMEOUT: Duration = Duration::from_secs(3);
#[cfg(unix)]
// Diagnostic commands may print remote-controlled banners; drain them with a
// fixed memory budget. An oversized local configuration is never parsed.
pub(super) const SSH_DIAGNOSTIC_OUTPUT_LIMIT: usize = 256 * 1024;
const NONINTERACTIVE_SSH_STDERR_LIMIT: usize = 16 * 1024;
const BRIDGE_FAILURE_REPORT_TIMEOUT: Duration = Duration::from_secs(1);
const REMOTE_SERVER_SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_millis(100);
const REMOTE_BINARY_ENV_VAR: &str = "APOLLO_REMOTE_BINARY";
const REMOTE_OUTPUT_READY_MARKER: &str = "apollo-remote-output-ready:1";
const WINDOWS_REMOTE_PATH_MARKER: &str = "apollo-remote-path:1:";
const SSH_CONTROL_SOCKET_NAME: &str = "ctl";
pub(crate) fn run_remote(remote: RemoteLaunch) -> io::Result<()> {
    if crate::brand::IS_APOLLO {
        // Refuse an apollo override before any SSH command or upload.
        remote_binary_override_path()?;
    }
    let session_name = crate::session::active_name()
        .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_string());
    let local_socket = local_forward_socket_path(&remote.target, &session_name);
    let program = std::env::args()
        .next()
        .unwrap_or_else(|| "apollo".to_string());
    let reattach_command = reattach_command(
        &program,
        &remote.target,
        &session_name,
        remote.keybindings,
        remote.live_handoff,
    );
    let manage_ssh_config = crate::config::Config::load()
        .config
        .remote
        .manage_ssh_config;
    let require_surface_interest = crate::client::endpoint::EndpointCatalog::load()
        .map(|catalog| catalog.contains_enabled_target_session(&remote.target, &session_name))
        .unwrap_or(false);
    let remote_ssh = RemoteSsh::new(
        remote.target.clone(),
        manage_ssh_config,
        session_name.clone(),
    );
    let prepared_remote =
        prepare_remote_apollo(&remote_ssh, remote.live_handoff, require_surface_interest)?;
    ensure_remote_server_ready(
        &remote_ssh,
        &prepared_remote.remote_apollo,
        prepared_remote.stop_after_install_approved,
        remote.live_handoff,
        require_surface_interest,
    )?;

    let _bridge = SshStdioBridge::start(
        remote.target.clone(),
        prepared_remote.remote_apollo,
        local_socket.clone(),
        session_name.clone(),
        remote_ssh.options(),
        false,
        Arc::new(AtomicBool::new(false)),
    )?;

    run_client_process(
        &local_socket,
        &reattach_command,
        remote.keybindings,
        &remote.target,
        &session_name,
    )
}

pub(crate) fn check_saved_ssh(target: &str, session: &str) -> io::Result<()> {
    super::validate_remote_target(target)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    crate::session::validate_name(session)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let mut ssh = RemoteSsh::new_noninteractive(target.to_owned());
    ssh.session_name = session.to_owned();
    let check = || {
        let remote = find_installed_remote_apollo(&ssh)?;
        match remote_server_status(&ssh, &remote, false)? {
            RemoteServerStatus::Running {
                endpoint_protocol_generation,
                surface_interest,
                health_check,
                detached_server_daemon,
                ..
            } if remote_server_restart_reason(
                endpoint_protocol_generation,
                detached_server_daemon,
                true,
                surface_interest,
                health_check,
            )
            .is_none() =>
            {
                Ok(())
            }
            _ => Err(io::Error::other(format!(
                "remote Apollo server is stopped or incompatible; run `{}`",
                super::saved_ssh_bootstrap_command(target, session),
            ))),
        }
    };
    match check() {
        Err(_) if ssh.prepare_shared_transport().unwrap_or(false) => check(),
        result => result,
    }
}

pub(crate) struct SavedSshSetup {
    ssh: RemoteSsh,
    remote_apollo: RemoteApollo,
    candidates: Vec<RemoteApollo>,
}

impl SavedSshSetup {
    pub(crate) fn connect(target: &str) -> io::Result<Self> {
        super::validate_remote_target(target)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        if crate::brand::IS_APOLLO {
            // Refuse an apollo override before any SSH command.
            remote_binary_override_path()?;
        }
        let manage = crate::config::Config::load()
            .config
            .remote
            .manage_ssh_config;
        let ssh = RemoteSsh::new(
            target.to_owned(),
            manage,
            crate::session::DEFAULT_SESSION_NAME.to_owned(),
        );
        let remote_apollo =
            RemoteApollo::for_platform(detect_remote_platform(&ssh)?.into_setup_platform());
        let candidates = remote_binary_candidates(&ssh, &remote_apollo)?;
        Ok(Self {
            ssh,
            remote_apollo,
            candidates,
        })
    }

    /// Like [`Self::connect`], but never asks anything and never writes to the
    /// terminal. The shared login must exist already.
    pub(super) fn connect_quietly(target: &str, cancelled: Arc<AtomicBool>) -> io::Result<Self> {
        remote_binary_override_path()?;
        let mut ssh = RemoteSsh::new_noninteractive(target.to_owned());
        ssh.cancelled = cancelled;
        let remote_apollo = RemoteApollo::for_platform(detect_remote_platform(&ssh)?.platform);
        let candidates = remote_binary_candidates(&ssh, &remote_apollo)?;
        Ok(Self {
            ssh,
            remote_apollo,
            candidates,
        })
    }

    pub(super) fn has_matching_apollo(&self) -> io::Result<bool> {
        for candidate in &self.candidates {
            if remote_binary_supports_endpoint_requirement(&self.ssh, candidate, true)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn install_command(&self) -> String {
        crate::brand::pinned_install_command(self.remote_apollo.platform.is_windows())
    }

    /// Runs [`Self::install_command`] there. Call only after the person agreed to
    /// it. Returns what it complained about, for when Apollo is missing afterwards.
    pub(super) fn install(&self) -> io::Result<String> {
        let mut command = self.ssh.command();
        let script = self.install_command();
        let input = if self.remote_apollo.platform.is_windows() {
            command.arg("-n").arg(&script).stdin(Stdio::null());
            None
        } else {
            // Through stdin, so a login shell that is not POSIX cannot misread it.
            command.arg("/bin/sh -s").stdin(Stdio::piped());
            Some(format!("{script}\n").into_bytes())
        };
        let child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let output = wait_with_input_and_limit(
            child,
            input,
            REMOTE_INSTALL_TIMEOUT,
            Arc::clone(&self.ssh.cancelled),
            INSTALLER_OUTPUT_LIMIT,
        )?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stderr).trim().to_owned())
        } else {
            Err(command_failed("the installer failed", &output))
        }
    }

    pub(crate) fn running_sessions(&self) -> io::Result<Vec<String>> {
        // A fresh host must still reach the normal installation approval.
        if self.candidates.is_empty() {
            return Ok(Vec::new());
        }
        let mut failure = String::new();
        for candidate in &self.candidates {
            let output = self.ssh.shell_output(
                &candidate.platform,
                &candidate.executable.command(&["session", "list", "--json"]),
            )?;
            if output.status.code() == Some(255) {
                return Err(command_failed("remote SSH connection failed", &output));
            }
            if !output.status.success() {
                failure = command_failed("remote session query failed", &output).to_string();
                continue;
            }
            match serde_json::from_slice::<RemoteSessionListJson>(&output.stdout) {
                Ok(list) => {
                    return Ok(list
                        .sessions
                        .into_iter()
                        .filter(|session| {
                            session.running && crate::session::validate_name(&session.name).is_ok()
                        })
                        .map(|session| session.name)
                        .collect())
                }
                Err(error) => failure = format!("invalid remote session list: {error}"),
            }
        }
        Err(io::Error::other(format!(
            "could not discover remote Apollo sessions: {failure}; specify --remote-session to continue"
        )))
    }

    pub(crate) fn prepare(
        mut self,
        session_name: &str,
    ) -> io::Result<Option<crate::client::endpoint::SshMachineMetadata>> {
        crate::session::validate_name(session_name)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        self.ssh.session_name = session_name.to_owned();
        let Self {
            ssh,
            remote_apollo,
            candidates,
        } = self;
        let prepared =
            prepare_discovered_remote_apollo(&ssh, remote_apollo, &candidates, false, true)?;
        ensure_remote_server_ready(
            &ssh,
            &prepared.remote_apollo,
            prepared.stop_after_install_approved,
            false,
            true,
        )?;

        // The bridge already owns daemon startup. EOF closes only this temporary attachment,
        // leaving the named server running even when no local TUI is open yet.
        let command = prepared
            .remote_apollo
            .executable
            .saved_bridge_command(session_name);
        let output = ssh.shell_output(&prepared.remote_apollo.platform, &command)?;
        if !output.status.success() {
            return Err(command_failed("remote server startup failed", &output));
        }
        match remote_server_status(&ssh, &prepared.remote_apollo, true)? {
            RemoteServerStatus::Running {
                endpoint_protocol_generation,
                surface_interest,
                health_check,
                detached_server_daemon,
                ..
            } if remote_server_restart_reason(
                endpoint_protocol_generation,
                detached_server_daemon,
                true,
                surface_interest,
                health_check,
            )
            .is_none() =>
            {
                Ok(prepared.remote_apollo.machine_metadata().or_else(|| {
                    discover_remote_api_metadata(&ssh, session_name)
                        .inspect_err(
                            |error| tracing::debug!(%error, "could not capture SSH setup metadata"),
                        )
                        .ok()
                }))
            }
            _ => Err(io::Error::other(
                "remote server is not ready for saved machines",
            )),
        }
    }
}

#[derive(Deserialize)]
struct RemoteSessionListJson {
    sessions: Vec<RemoteSessionJson>,
}

#[derive(Deserialize)]
struct RemoteSessionJson {
    name: String,
    running: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct DetectedRemotePlatform {
    platform: RemotePlatform,
    setup_note: Option<&'static str>,
}

impl DetectedRemotePlatform {
    fn into_setup_platform(self) -> RemotePlatform {
        if let Some(note) = self.setup_note {
            eprintln!("note: {note}");
        }
        self.platform
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RemotePlatform {
    os: &'static str,
    arch: &'static str,
}

impl RemotePlatform {
    fn from_uname(os: &str, arch: &str) -> Option<Self> {
        let os = match os.trim() {
            "Linux" => "linux",
            "Darwin" => "macos",
            _ => return None,
        };
        let arch = match arch.trim() {
            "x86_64" | "amd64" => "x86_64",
            "aarch64" | "arm64" => "aarch64",
            _ => return None,
        };
        Some(Self { os, arch })
    }

    fn local() -> Self {
        let os = if cfg!(target_os = "linux") {
            "linux"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else if cfg!(target_os = "windows") {
            "windows"
        } else {
            "unknown"
        };

        let arch = if cfg!(target_arch = "x86_64") {
            "x86_64"
        } else if cfg!(target_arch = "aarch64") {
            "aarch64"
        } else {
            "unknown"
        };

        Self { os, arch }
    }

    fn is_windows(&self) -> bool {
        self.os == "windows"
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RemoteExecutable {
    PosixShellPath(String),
    WindowsPath(String),
}

impl RemoteExecutable {
    fn display(&self) -> &str {
        match self {
            Self::PosixShellPath(path) | Self::WindowsPath(path) => path,
        }
    }

    fn command(&self, args: &[&str]) -> String {
        match self {
            Self::PosixShellPath(path) => {
                let mut command = path.clone();
                for arg in args {
                    command.push(' ');
                    command.push_str(&shell_quote(arg));
                }
                command
            }
            Self::WindowsPath(path) => windows_powershell_script_command(
                &windows_powershell_application_script(path, args),
            ),
        }
    }

    fn session_command(&self, session_name: &str, args: &[&str]) -> String {
        self.command(&Self::session_args(session_name, args))
    }

    fn session_args<'a>(session_name: &'a str, args: &[&'a str]) -> Vec<&'a str> {
        let mut session_args = Vec::with_capacity(args.len() + 2);
        if session_name != crate::session::DEFAULT_SESSION_NAME {
            session_args.extend(["--session", session_name]);
        }
        session_args.extend_from_slice(args);
        session_args
    }

    fn status_client_command(&self) -> String {
        match self {
            Self::PosixShellPath(path) => format!(
                "test -x {path} && {}",
                self.command(&["status", "client", "--json"])
            ),
            Self::WindowsPath(_) => self.command(&["status", "client", "--json"]),
        }
    }

    fn bridge_command(&self, session_name: &str) -> String {
        self.bridge_command_with_idle_timeout(session_name, false)
    }

    fn bridge_command_with_idle_timeout(&self, session_name: &str, idle_timeout: bool) -> String {
        let command = if idle_timeout {
            &["remote-client-bridge", "--idle-timeout-v1"][..]
        } else {
            &["remote-client-bridge"][..]
        };
        let args = Self::session_args(session_name, command);
        match self {
            Self::PosixShellPath(_) => {
                posix_remote_output_command(&format!("exec {}", self.command(&args)))
            }
            Self::WindowsPath(path) => {
                windows_powershell_streaming_application_command(path, &args)
            }
        }
    }

    fn saved_bridge_command(&self, session_name: &str) -> String {
        let args = Self::session_args(session_name, &["remote-client-bridge"]);
        match self {
            Self::PosixShellPath(_) => format!("exec {} </dev/null", self.command(&args)),
            Self::WindowsPath(path) => {
                windows_powershell_streaming_application_command(path, &args)
            }
        }
    }

    fn live_handoff_command(&self, session_name: &str, protocol: u32, version: &str) -> String {
        let protocol = protocol.to_string();
        match self {
            Self::PosixShellPath(path) => format!(
                "{} --import-exe {path} --expected-protocol {} --expected-version {}",
                self.session_command(session_name, &["server", "live-handoff"]),
                shell_quote(&protocol),
                shell_quote(version),
            ),
            Self::WindowsPath(path) => self.session_command(
                session_name,
                &[
                    "server",
                    "live-handoff",
                    "--import-exe",
                    path,
                    "--expected-protocol",
                    &protocol,
                    "--expected-version",
                    version,
                ],
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct RemoteApollo {
    executable: RemoteExecutable,
    resolved_executable: Option<String>,
    platform: RemotePlatform,
    bridge_idle_timeout: bool,
}

impl RemoteApollo {
    pub(super) fn machine_metadata(&self) -> Option<crate::client::endpoint::SshMachineMetadata> {
        let executable = self.resolved_executable.clone()?;
        let metadata = crate::client::endpoint::SshMachineMetadata {
            os: self.platform.os.to_owned(),
            executable,
        };
        metadata.is_valid().then_some(metadata)
    }

    fn for_platform(platform: RemotePlatform) -> Self {
        let executable = if platform.is_windows() {
            RemoteExecutable::WindowsPath("apollo.exe".to_string())
        } else {
            RemoteExecutable::PosixShellPath("\"$HOME/.local/bin/apollo\"".to_string())
        };
        Self {
            executable,
            resolved_executable: None,
            platform,
            bridge_idle_timeout: false,
        }
    }

    fn with_posix_path(mut self, path: &str) -> Self {
        self.executable = RemoteExecutable::PosixShellPath(shell_quote(path));
        self.resolved_executable = Some(path.to_owned());
        self
    }

    fn with_windows_path(mut self, path: String) -> Self {
        self.resolved_executable = Some(path.clone());
        self.executable = RemoteExecutable::WindowsPath(path);
        self
    }
}

fn windows_powershell_application_script(path: &str, args: &[&str]) -> String {
    let mut script = format!("& {}", crate::platform::quote_powershell_arg(path));
    for arg in args {
        script.push(' ');
        script.push_str(&crate::platform::quote_powershell_arg(arg));
    }
    script.push_str("; exit $LASTEXITCODE");
    script
}

fn windows_powershell_streaming_application_command(path: &str, args: &[&str]) -> String {
    windows_powershell_script_command(&windows_powershell_streaming_application_script(path, args))
}

fn windows_powershell_streaming_application_script(path: &str, args: &[&str]) -> String {
    let command_line = args
        .iter()
        .map(|arg| crate::platform::quote_windows_command_line_arg(arg))
        .collect::<Vec<_>>()
        .join(" ");
    // Start-Process -Wait waits for descendants, including a cold-started server.
    // Retain the handle so Windows PowerShell 5.1 keeps the application's exit code.
    format!(
        "$process = Start-Process -FilePath {} -ArgumentList {} -NoNewWindow -PassThru -ErrorAction Stop; $null = $process.Handle; $process.WaitForExit(); exit $process.ExitCode",
        crate::platform::quote_powershell_arg(path),
        crate::platform::quote_powershell_arg(&command_line),
    )
}

fn posix_remote_output_command(command: &str) -> String {
    format!("printf '\\n%s\\n' '{REMOTE_OUTPUT_READY_MARKER}'\n{command}")
}

fn posix_base64_command(script: &str) -> String {
    // OpenSSH for Windows hands the SSH command argument to the login shell
    // wrapped in double quotes, which expands `$`, backticks, and `"` inside the
    // command even when it is single-quoted, and does so for any value it embeds
    // (such as a discovered executable path). Base64 keeps the whole script out
    // of the command argument. The decoded script runs from `/bin/sh -s`; its
    // stdin carries the script, so the API payload is preserved on fd 3 and
    // handed to the bridge explicitly. Duplicate fd 0 inside the POSIX body
    // because the SSH login shell is not guaranteed to be POSIX either.
    let encoded = base64::engine::general_purpose::STANDARD.encode(script);
    format!(
        "/bin/sh -c 'exec 3<&0; echo {encoded} | (base64 --decode 2>/dev/null || base64 -d 2>/dev/null || base64 -D 2>/dev/null) | /bin/sh -s'"
    )
}

fn windows_powershell_script_command(script: &str) -> String {
    let encoded = windows_powershell_encoded_script(script);
    format!("powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand {encoded}")
}

fn windows_powershell_encoded_script(script: &str) -> String {
    // `$ProgressPreference = 'SilentlyContinue'` stops PowerShell from
    // serializing progress records (for example module auto-loading's
    // "Preparing modules for first use.") into the stderr CLIXML stream that
    // Apollo forwards to the terminal.
    let script = format!(
        "[Console]::Out.WriteLine(); [Console]::Out.WriteLine('{REMOTE_OUTPUT_READY_MARKER}'); [Console]::Out.Flush(); $ProgressPreference = 'SilentlyContinue'; {script}"
    );
    let utf16 = script
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    base64::engine::general_purpose::STANDARD.encode(utf16)
}



fn current_version() -> String {
    remote_release_version(crate::brand::IS_APOLLO, crate::build_info::version())
}

/// The apollo version a remote runs: the build version in stock apollo, and
/// the apollo base version in apollo, whose build stamp names apollo, not a
/// apollo release.
fn remote_release_version(apollo: bool, build_version: String) -> String {
    if apollo {
        crate::build_info::BASE_VERSION.to_string()
    } else {
        build_version
    }
}

pub(super) struct PreparedRemoteApollo {
    pub(super) remote_apollo: RemoteApollo,
    stop_after_install_approved: bool,
}

#[derive(Clone)]
pub(super) struct ManagedSshOptions {
    config_path: PathBuf,
    control_path: Option<PathBuf>,
    // Bridge workers may launch SSH after the helper that created this config
    // has gone away. The last options owner removes only the temporary config.
    _directory: Arc<ManagedSshConfigDirectory>,
}

struct ManagedSshConfig {
    options: ManagedSshOptions,
}

struct ManagedSshConfigDirectory(PathBuf);

impl Drop for ManagedSshConfigDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Classify only SSH authentication diagnostics, not transport failures or
/// unknown/changed host keys. This does not imply permission to prompt.
pub(crate) fn ssh_error_requires_authentication(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    if message.contains("host key verification failed")
        || message.contains("remote host identification has changed")
    {
        return false;
    }
    (message.contains("permission denied")
        && ["(publickey", "(keyboard-interactive", "(password"]
            .iter()
            .any(|method| message.contains(method)))
        || (message.contains("signing failed")
            && (message.contains("sign_and_send_pubkey") || message.contains("agent")))
}

/// Keep this owner alive until the child has exited: OpenSSH reads its temporary
/// config after spawn. Dropping it never stops the shared authenticated master.
pub(crate) struct SshAuthenticationCommand {
    pub(crate) command: Command,
    _config: ManagedSshConfig,
}

pub(crate) fn ssh_authentication_command(target: &str) -> io::Result<SshAuthenticationCommand> {
    if target.is_empty() || target.starts_with('-') || target.chars().any(char::is_control) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid SSH target",
        ));
    }
    if !crate::platform::remote_ssh_config_paths().multiplexing {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "interactive SSH recovery requires Unix OpenSSH multiplexing; authenticate outside Apollo on this platform"));
    }
    if !crate::config::Config::load()
        .config
        .remote
        .manage_ssh_config
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "interactive SSH recovery requires remote.manage_ssh_config=true",
        ));
    }
    let config = write_managed_ssh_config(target)?;
    Ok(authentication_command_with_config(target, config))
}

/// Whether one login can serve every later command. Without that, only keys work.
pub(super) fn logins_are_shared() -> bool {
    crate::platform::remote_ssh_config_paths().multiplexing
        && crate::config::Config::load()
            .config
            .remote
            .manage_ssh_config
}

/// Closes a shared login that no longer answers, for example after a sleep, so
/// that signing in makes a new one. A working login is kept.
#[cfg(unix)]
pub(super) fn retire_unresponsive_login(target: &str, cancelled: Arc<AtomicBool>) {
    let mut ssh = RemoteSsh::new_noninteractive(target.to_owned());
    ssh.cancelled = cancelled;
    let Some(options) = ssh.options() else {
        return;
    };
    let Some(control_path) = &options.control_path else {
        return;
    };
    let ask_master = |request: &str| {
        let mut command = ssh.shared_control_command(options, control_path);
        command.arg("-O").arg(request).arg(target);
        ssh.bounded_control_output(command, SSH_CONTROL_TIMEOUT)
            .is_ok_and(|output| output.status.success())
    };
    if !ask_master("check") {
        return;
    }
    let mut probe = ssh.shared_control_command(options, control_path);
    // Without the shared login this fails instead of connecting anew.
    probe.args(["-o", "ProxyCommand=false", "-T"]);
    probe.arg(target).arg("exit");
    if !ssh
        .bounded_control_output(probe, SHARED_LOGIN_PROBE_TIMEOUT)
        .is_ok_and(|output| output.status.success())
    {
        ask_master("exit");
    }
}

/// Signs in once, asking through `askpass`. Later commands reuse the login.
#[cfg(unix)]
pub(super) fn guided_sign_in_command(
    target: &str,
    new_machine: bool,
    askpass: &Path,
) -> io::Result<SshAuthenticationCommand> {
    let config = write_managed_ssh_config(target)?;
    let mut command = Command::new("ssh");
    apply_managed_ssh_options(&mut command, Some(&config.options));
    command
        .env("SSH_ASKPASS", askpass)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env_remove("SSH_ASKPASS_PROMPT")
        // `ask` also overrules a personal setting that trusts new keys silently.
        .args(["-o", "BatchMode=no", "-o"])
        .arg(if new_machine {
            "StrictHostKeyChecking=ask"
        } else {
            "StrictHostKeyChecking=yes"
        })
        .args(["-o", "NumberOfPasswordPrompts=3"])
        .args(["-o", "ConnectTimeout=10", "-o", "ConnectionAttempts=1"])
        .arg("-T")
        .arg(target)
        .arg("exit")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(SshAuthenticationCommand {
        command,
        _config: config,
    })
}

fn authentication_command_with_config(
    target: &str,
    config: ManagedSshConfig,
) -> SshAuthenticationCommand {
    let mut command = Command::new("ssh");
    apply_managed_ssh_options(&mut command, Some(&config.options));
    command
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env_remove("SSH_ASKPASS")
        .arg("-o")
        .arg("BatchMode=no")
        .arg("-o")
        .arg("StrictHostKeyChecking=yes")
        .arg("-o")
        .arg("NumberOfPasswordPrompts=3")
        .arg("-T")
        .arg(target)
        .arg("exit");
    SshAuthenticationCommand {
        command,
        _config: config,
    }
}

pub(super) struct RemoteSsh {
    target: String,
    session_name: String,
    managed_config: Option<ManagedSshConfig>,
    noninteractive: bool,
    pub(super) cancelled: Arc<AtomicBool>,
}

impl RemoteSsh {
    fn new(target: String, manage_ssh_config: bool, session_name: String) -> Self {
        let managed_config = if manage_ssh_config {
            write_managed_ssh_config(&target)
                .inspect_err(|err| {
                    tracing::debug!(%err, "could not write managed ssh config; using plain ssh");
                })
                .ok()
        } else {
            None
        };

        Self {
            target,
            session_name,
            managed_config,
            noninteractive: false,
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn new_noninteractive(target: String) -> Self {
        let manage = crate::platform::remote_ssh_config_paths().multiplexing
            && crate::config::Config::load()
                .config
                .remote
                .manage_ssh_config;
        let mut ssh = Self::new(target, manage, crate::session::DEFAULT_SESSION_NAME.into());
        ssh.noninteractive = true;
        ssh
    }

    fn target(&self) -> &str {
        &self.target
    }

    fn destination(&self) -> String {
        format!("{} (session {})", self.target, self.session_name)
    }

    pub(super) fn options(&self) -> Option<&ManagedSshOptions> {
        self.managed_config.as_ref().map(|config| &config.options)
    }

    #[cfg(not(unix))]
    pub(super) fn prepare_shared_transport(&self) -> io::Result<bool> {
        Ok(false)
    }

    #[cfg(unix)]
    // True permits one new connection after retirement, disappearance, or
    // another helper's replacement. It does not prove the old TCP link died.
    pub(super) fn prepare_shared_transport(&self) -> io::Result<bool> {
        let Some(options) = self.options() else {
            return Ok(false);
        };
        let Some(control_path) = &options.control_path else {
            return Ok(false);
        };
        let mut configuration = self.base_command();
        configuration.arg("-G").arg(&self.target);
        let output = self.bounded_control_output(configuration, SSH_CONTROL_TIMEOUT)?;
        if output.stdout.len() > SSH_DIAGNOSTIC_OUTPUT_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "SSH configuration output is too large",
            ));
        }
        if !output.status.success() {
            return Err(command_failed(
                "could not resolve managed SSH configuration",
                &output,
            ));
        }
        let configuration = String::from_utf8_lossy(&output.stdout);
        let Some(path) = configuration
            .lines()
            .find_map(|line| line.strip_prefix("controlpath "))
        else {
            return Ok(false);
        };
        let path = Path::new(path);
        if path.parent() != control_path.parent() {
            return Ok(false);
        }
        let pinned = match crate::platform::PinnedSshControlSocket::new(path) {
            Ok(pinned) => pinned,
            Err(error) => {
                if error.kind() == io::ErrorKind::NotFound {
                    return Ok(true);
                }
                tracing::debug!(%error, "could not pin managed SSH transport; using normal connection");
                return Ok(false);
            }
        };
        let probe = |control: &Path, mux_only: bool| {
            let mut command = self.shared_control_command(options, control);
            if mux_only {
                // A refused mux session otherwise silently falls back to a
                // fresh connection, which cannot prove that reuse worked.
                command.arg("-o").arg("ProxyCommand=false");
            }
            command.arg("-T").arg(&self.target).arg("exit");
            let output =
                self.bounded_control_output(command, NONINTERACTIVE_SSH_COMMAND_TIMEOUT)?;
            if output.status.success() {
                Ok(())
            } else {
                Err(command_failed("remote SSH connection failed", &output))
            }
        };
        if probe(&pinned.alias, true).is_ok() {
            return Ok(false);
        }
        if self.cancelled.load(Ordering::Acquire) {
            return Err(super::process::cancelled());
        }
        if !pinned.is_current()? {
            return Ok(true);
        }
        // Identical allowances keep slow shell startup from proving failed reuse.
        let fresh = probe(Path::new("none"), false);
        if self.cancelled.load(Ordering::Acquire) {
            return Err(super::process::cancelled());
        }
        if !pinned.is_current()? {
            return Ok(true);
        }
        fresh?;
        let mut command = self.shared_control_command(options, &pinned.alias);
        command.arg("-O").arg("stop").arg(&self.target);
        let output = self.bounded_control_output(command, SSH_CONTROL_TIMEOUT);
        if self.cancelled.load(Ordering::Acquire) {
            return Err(super::process::cancelled());
        }
        if !pinned.is_current()? {
            return Ok(true);
        }
        let output = output?;
        if !output.status.success() {
            return Err(command_failed(
                "could not retire stale managed SSH transport",
                &output,
            ));
        }
        Ok(true)
    }

    #[cfg(unix)]
    fn shared_control_command(&self, options: &ManagedSshOptions, control: &Path) -> Command {
        let mut command = Command::new("ssh");
        command
            .arg("-C")
            .arg("-F")
            .arg(&options.config_path)
            .arg("-S")
            .arg(control)
            .arg("-o")
            .arg("ControlMaster=no")
            .arg("-o")
            .arg("ControlPersist=no");
        apply_noninteractive_ssh_options(&mut command);
        command
    }

    #[cfg(unix)]
    fn bounded_control_output(
        &self,
        mut command: Command,
        timeout: Duration,
    ) -> io::Result<Output> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(super::process::cancelled());
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        wait_with_output_limit(
            command.spawn()?,
            timeout,
            Arc::clone(&self.cancelled),
            SSH_DIAGNOSTIC_OUTPUT_LIMIT,
        )
    }

    fn command(&self) -> Command {
        let mut command = self.base_command();
        if self.noninteractive {
            apply_noninteractive_ssh_options(&mut command);
        }
        command.arg("-T").arg(&self.target);
        command
    }

    fn base_command(&self) -> Command {
        let mut command = Command::new("ssh");
        apply_managed_ssh_options(&mut command, self.options());
        command
    }

    fn sh_output(&self, script: &str) -> io::Result<Output> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(super::process::cancelled());
        }
        let script = posix_remote_output_command(script);
        let child = self
            .command()
            .arg("/bin/sh -s")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        if !self.noninteractive {
            return normalize_remote_output(output_with_forwarded_stderr(
                child,
                Some(script.as_bytes()),
            )?);
        }

        let output = wait_with_output_timeout(
            child,
            Some(script.into_bytes()),
            NONINTERACTIVE_SSH_COMMAND_TIMEOUT,
            Arc::clone(&self.cancelled),
        )?;
        normalize_remote_output(output)
    }

    fn framed_user_shell_output(&self, remote_command: &str) -> io::Result<Output> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(super::process::cancelled());
        }
        let mut command = self.command();
        command
            // Windows OpenSSH can still read the console with stdin redirected to NUL.
            .arg("-n")
            .arg(remote_command)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = if self.noninteractive {
            wait_with_output_timeout(
                command.spawn()?,
                None,
                NONINTERACTIVE_SSH_COMMAND_TIMEOUT,
                Arc::clone(&self.cancelled),
            )
        } else {
            output_with_forwarded_stderr(command.spawn()?, None)
        }?;
        normalize_remote_output(output)
    }

    fn posix_user_shell_output(&self, remote_command: &str) -> io::Result<Output> {
        self.framed_user_shell_output(&posix_remote_output_command(remote_command))
    }

    fn shell_output(&self, platform: &RemotePlatform, remote_command: &str) -> io::Result<Output> {
        if platform.is_windows() {
            self.framed_user_shell_output(remote_command)
        } else {
            self.sh_output(remote_command)
        }
    }

}

// Only interactive setup uses this relay. Background probes retain their
// capture-only timeout path so SSH diagnostics cannot overwrite the active TUI.
fn output_with_forwarded_stderr(mut child: Child, stdin: Option<&[u8]>) -> io::Result<Output> {
    let mut child_stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "ssh command stderr missing"))?;
    let stderr_relay = thread::spawn(move || -> io::Result<Vec<u8>> {
        let mut captured = Vec::new();
        let mut buffer = [0_u8; 8 * 1024];
        let mut destination = io::stderr();

        loop {
            let read = child_stderr.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            captured.extend_from_slice(&buffer[..read]);
            if destination.write_all(&buffer[..read]).is_ok() {
                let _ = destination.flush();
            }
        }

        Ok(captured)
    });

    let write_result = if let Some(bytes) = stdin {
        if let Some(mut child_stdin) = child.stdin.take() {
            child_stdin.write_all(bytes)
        } else {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "ssh bootstrap stdin missing",
            ))
        }
    } else {
        Ok(())
    };
    let output_result = child.wait_with_output();
    let stderr_result = stderr_relay
        .join()
        .map_err(|_| io::Error::other("ssh stderr relay panicked"))?;

    let mut output = output_result?;
    write_result?;
    output.stderr = stderr_result?;
    Ok(output)
}

fn normalize_remote_output(mut output: Output) -> io::Result<Output> {
    normalize_remote_stdout(&mut output.stdout, output.status.success())?;
    Ok(output)
}

fn normalize_remote_stdout(stdout: &mut Vec<u8>, command_succeeded: bool) -> io::Result<()> {
    let consumed = {
        let mut reader = io::Cursor::new(stdout.as_slice());
        match discard_remote_output_preamble(&mut reader) {
            Ok(()) => reader.position() as usize,
            Err(_) if !command_succeeded => return Ok(()),
            Err(err) => return Err(err),
        }
    };
    stdout.drain(..consumed);
    Ok(())
}

fn decode_windows_remote_path(encoded: &str) -> io::Result<String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|err| {
            io::Error::other(format!("remote path result is not valid base64: {err}"))
        })?;
    let path = String::from_utf8(bytes)
        .map_err(|err| io::Error::other(format!("remote path result is not valid UTF-8: {err}")))?;
    if path.is_empty() {
        return Err(io::Error::other("remote path result is empty"));
    }
    Ok(path)
}

fn apply_noninteractive_ssh_options(command: &mut Command) {
    command
        .arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("NumberOfPasswordPrompts=0")
        .arg("-o")
        .arg("StrictHostKeyChecking=yes")
        .arg("-o")
        .arg("ConnectTimeout=10")
        .arg("-o")
        .arg("ConnectionAttempts=1")
        .arg("-o")
        .arg("ServerAliveInterval=15")
        .arg("-o")
        .arg("ServerAliveCountMax=4");
}

fn apply_managed_ssh_options(command: &mut Command, options: Option<&ManagedSshOptions>) {
    // Compress the first connection too: multiplexed bridges inherit the master's transport.
    command.arg("-C");
    let Some(options) = options else {
        return;
    };

    command.arg("-F").arg(&options.config_path);
    if let Some(control_path) = &options.control_path {
        // User ControlPaths may be shared across isolated Apollo configs (or
        // explicitly disabled). Managed auth must use our scoped transport;
        // never stop or unlink a master belonging to the user's SSH setup.
        command
            .arg("-S")
            .arg(control_path)
            .arg("-o")
            .arg("ControlMaster=auto")
            .arg("-o")
            .arg("ControlPersist=600");
    }
}


pub(super) fn prepare_remote_apollo(
    ssh: &RemoteSsh,
    live_handoff_enabled: bool,
    require_surface_interest: bool,
) -> io::Result<PreparedRemoteApollo> {
    let platform = detect_remote_platform(ssh)?.into_setup_platform();
    let remote_apollo = RemoteApollo::for_platform(platform);
    let candidates = remote_binary_candidates(ssh, &remote_apollo)?;
    prepare_discovered_remote_apollo(
        ssh,
        remote_apollo,
        &candidates,
        live_handoff_enabled,
        require_surface_interest,
    )
}

fn prepare_discovered_remote_apollo(
    ssh: &RemoteSsh,
    remote_apollo: RemoteApollo,
    candidates: &[RemoteApollo],
    live_handoff_enabled: bool,
    require_surface_interest: bool,
) -> io::Result<PreparedRemoteApollo> {
    if remote_apollo.platform.is_windows() {
        return prepare_windows_remote_apollo(
            ssh,
            remote_apollo,
            candidates,
            live_handoff_enabled,
            require_surface_interest,
        );
    }
    let override_binary = remote_binary_override_path()?;

    if override_binary.is_none() {
        for candidate in candidates {
            if remote_binary_supports_endpoint_requirement(ssh, candidate, require_surface_interest)
                .unwrap_or(false)
            {
                return Ok(PreparedRemoteApollo {
                    remote_apollo: candidate.clone(),
                    stop_after_install_approved: false,
                });
            }
        }
        if remote_binary_supports_endpoint_requirement(
            ssh,
            &remote_apollo,
            require_surface_interest,
        )? {
            return Ok(PreparedRemoteApollo {
                remote_apollo,
                stop_after_install_approved: false,
            });
        }
    }

    Err(remote_apollo_missing(ssh.target(), &remote_apollo))
}

pub(super) fn find_installed_remote_apollo(ssh: &RemoteSsh) -> io::Result<RemoteApollo> {
    let platform = detect_remote_platform(ssh)?.platform;
    let remote_apollo = RemoteApollo::for_platform(platform);
    let candidates = remote_binary_candidates(ssh, &remote_apollo)?;
    for mut candidate in candidates {
        if let Some(status) = remote_client_status(ssh, &candidate)? {
            if status.supports_endpoint_requirement(&candidate.platform, true) {
                candidate.bridge_idle_timeout = status.remote_bridge_idle_timeout;
                return Ok(candidate);
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "matching Apollo is not ready on {}; run `apollo --remote {}` interactively to install or update it",
            ssh.target(),
            ssh.target()
        ),
    ))
}

fn prepare_windows_remote_apollo(
    ssh: &RemoteSsh,
    remote_apollo: RemoteApollo,
    candidates: &[RemoteApollo],
    live_handoff_enabled: bool,
    require_surface_interest: bool,
) -> io::Result<PreparedRemoteApollo> {
    let _ = live_handoff_enabled;
    for candidate in candidates {
        if remote_binary_supports_endpoint_requirement(ssh, candidate, require_surface_interest)? {
            return Ok(PreparedRemoteApollo {
                remote_apollo: candidate.clone(),
                stop_after_install_approved: false,
            });
        }
    }
    Err(remote_apollo_missing(ssh.target(), &remote_apollo))
}

/// Apollo never uploads itself, and installs itself over SSH only in the guided
/// setup, after the person agreed to the shown command ([`SavedSshSetup::install`]).
/// Everything else reports a host without a matching Apollo with this error.
fn remote_apollo_missing(target: &str, remote_apollo: &RemoteApollo) -> io::Error {
    let installer = if remote_apollo.platform.is_windows() {
        crate::brand::WINDOWS_INSTALL_COMMAND
    } else {
        crate::brand::UNIX_INSTALL_COMMAND
    };
    io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "no matching Apollo {} on {target} (looked for {}); install it there with: {installer}",
            crate::brand::APOLLO_VERSION,
            remote_apollo.executable.display(),
        ),
    )
}

pub(super) fn discover_remote_api_metadata(
    ssh: &RemoteSsh,
    session: &str,
) -> io::Result<crate::client::endpoint::SshMachineMetadata> {
    let platform = detect_remote_platform(ssh)?.platform;
    if !platform.is_windows() {
        // Deliver the discovery script on stdin (`/bin/sh -s`). OpenSSH for
        // Windows hands the SSH command argument to the login shell wrapped in
        // double quotes, which would expand the `$` and `$(...)` this script
        // needs before the intended `/bin/sh` parses it. Stdin is not
        // re-expanded, so a WSL-backed Windows host is discovered correctly.
        let output = ssh.sh_output(&posix_remote_api_discovery_script(&platform, session))?;
        if !output.status.success() {
            return Err(command_failed("remote binary discovery failed", &output));
        }
        let metadata = crate::client::endpoint::SshMachineMetadata {
            os: platform.os.to_owned(),
            executable: String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        };
        if !metadata.is_valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid remote Apollo executable path",
            ));
        }
        return Ok(metadata);
    }
    let remote_apollo = RemoteApollo::for_platform(platform);
    let candidates = remote_binary_candidates(ssh, &remote_apollo)?;
    for candidate in candidates {
        let probe =
            ssh.framed_user_shell_output(&remote_api_bridge_command(&candidate, session, true))?;
        if probe.status.code() == Some(255) {
            return Err(command_failed("remote SSH connection failed", &probe));
        }
        if probe.status.success()
            && String::from_utf8_lossy(&probe.stdout).trim() == "apollo-api-bridge-v1"
        {
            return Ok(crate::client::endpoint::SshMachineMetadata {
                os: "windows".into(),
                executable: candidate.executable.display().to_owned(),
            });
        }
    }
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "remote Apollo does not support machine API forwarding; update Apollo on this machine",
    ))
}

fn detect_remote_platform(ssh: &RemoteSsh) -> io::Result<DetectedRemotePlatform> {
    // Interactive setup forwards SSH stderr to the terminal, so a Windows host
    // whose default shell is PowerShell would print a raw
    // `CommandNotFoundException` for the POSIX `/bin/sh` probe below. Probe for
    // Windows first there so such hosts never receive a `/bin/sh` command.
    // Background bridges capture stderr instead, so they keep the POSIX-first
    // probe to avoid an extra round trip on Unix hosts.
    if !ssh.noninteractive {
        if let Some(platform) = detect_windows_remote_platform(ssh, true)? {
            return Ok(platform);
        }
    }

    let output = ssh.sh_output("uname -s\nuname -m\n")?;
    let mut windows_uname_hint = false;
    let posix_error = if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut lines = stdout.lines();
        let os = lines.next().unwrap_or_default();
        let arch = lines.next().unwrap_or_default();
        if let Some(platform) = RemotePlatform::from_uname(os, arch) {
            return Ok(DetectedRemotePlatform {
                platform,
                setup_note: None,
            });
        }
        windows_uname_hint = looks_like_windows_uname(os);
        io::Error::other(format!(
            "unsupported remote platform: {} {}",
            os.trim(),
            arch.trim()
        ))
    } else {
        command_failed("remote platform detection failed", &output)
    };

    // A POSIX-compatible shell on Windows (MINGW/MSYS/Cygwin) reports a Windows
    // `uname`; retry the direct probe for hosts the first attempt could not
    // confirm so the hint is not lost.
    if should_try_windows_probe(
        output.status.success(),
        output.status.code(),
        windows_uname_hint,
        ssh.noninteractive,
    ) {
        if let Some(platform) = detect_windows_remote_platform(ssh, !windows_uname_hint)? {
            return Ok(platform);
        }
    }
    Err(posix_error)
}

fn detect_windows_remote_platform(
    ssh: &RemoteSsh,
    native_shell_only: bool,
) -> io::Result<Option<DetectedRemotePlatform>> {
    // Capture a Unix login shell's expected "command not found" in stdout;
    // an ordinary failed probe is discarded without printing that diagnostic.
    let command = format!("{} 2>&1", windows_platform_probe_command(native_shell_only));
    // Propagate cancellation, spawn failures, and SSH transport failures (exit
    // 255) rather than retrying them against the POSIX probe, which would repeat
    // an authentication failure. An ordinary command failure means "not Windows".
    let output = ssh.framed_user_shell_output(&command)?;
    if output.status.code() == Some(255) {
        return Err(command_failed("remote platform detection failed", &output));
    }
    if !output.status.success() {
        return Ok(None);
    }
    parse_windows_platform_probe(&String::from_utf8_lossy(&output.stdout)).map_err(io::Error::other)
}

fn should_try_windows_probe(
    success: bool,
    exit_code: Option<i32>,
    windows_uname_hint: bool,
    noninteractive: bool,
) -> bool {
    (success && windows_uname_hint)
        || (noninteractive && !success && exit_code.is_some_and(|code| code != 255))
}

fn looks_like_windows_uname(os: &str) -> bool {
    let os = os.trim().to_ascii_uppercase();
    ["MINGW", "MSYS", "CYGWIN"]
        .iter()
        .any(|prefix| os.starts_with(prefix))
}

fn windows_platform_probe_command(native_shell_only: bool) -> String {
    let script = "$arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }; [Console]::Out.WriteLine('apollo-windows:' + $arch); exit 0";
    if !native_shell_only {
        return windows_powershell_script_command(script);
    }
    // Expand in the SSH login shell, before launching Windows PowerShell:
    // PowerShell yields Windows_NT|%OS%, cmd yields $env:OS|Windows_NT,
    // and POSIX/fish retain :OS|%OS%, including WSL on Windows-mounted drives.
    let encoded = windows_powershell_encoded_script(script);
    format!(
        "powershell.exe -NoLogo -NoProfile -NonInteractive -Command \"if ('$env:OS|%OS%' -ne 'Windows_NT|%OS%' -and '$env:OS|%OS%' -ne ([string][char]36 + 'env:OS|Windows_NT')) {{ exit 1 }}; & ([ScriptBlock]::Create([Text.Encoding]::Unicode.GetString([Convert]::FromBase64String('{encoded}'))))\""
    )
}

fn parse_windows_platform_probe(stdout: &str) -> Result<Option<DetectedRemotePlatform>, String> {
    let Some(arch) = stdout
        .lines()
        .find_map(|line| line.trim().strip_prefix("apollo-windows:"))
    else {
        return Ok(None);
    };
    let setup_note = match arch.trim().to_ascii_uppercase().as_str() {
        "AMD64" | "X86_64" => None,
        "ARM64" => Some(
            "Windows ARM64 support is best-effort and uses x64 emulation; bugs and issues are expected.",
        ),
        arch => return Err(format!("unsupported remote platform: Windows {arch}")),
    };
    Ok(Some(DetectedRemotePlatform {
        platform: RemotePlatform {
            os: "windows",
            arch: "x86_64",
        },
        setup_note,
    }))
}

fn remote_binary_candidates(
    ssh: &RemoteSsh,
    remote_apollo: &RemoteApollo,
) -> io::Result<Vec<RemoteApollo>> {
    if remote_apollo.platform.is_windows() {
        let output = ssh.framed_user_shell_output(&windows_remote_binary_candidate_command())?;
        if !output.status.success() {
            return Err(command_failed("remote binary discovery failed", &output));
        }
        return Ok(windows_remote_binary_candidates(
            remote_apollo,
            &String::from_utf8_lossy(&output.stdout),
        ));
    }

    let mut candidates = Vec::new();

    if let Some(path_candidate) = remote_binary_on_path_any(ssh, remote_apollo)? {
        push_if_new_remote_binary_candidate(&mut candidates, path_candidate);
    }

    let output = ssh.sh_output(&known_remote_binary_candidate_script(
        &remote_apollo.platform,
    ))?;
    if !output.status.success() {
        return Err(command_failed("remote binary discovery failed", &output));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    for candidate in remote_apollos_from_path_discovery(remote_apollo, &stdout) {
        push_if_new_remote_binary_candidate(&mut candidates, candidate);
    }

    Ok(candidates)
}

fn windows_remote_binary_candidate_command() -> String {
    windows_powershell_script_command(&format!(
        r#"function Emit-ApolloPath([string]$CandidatePath) {{ if ([string]::IsNullOrWhiteSpace($CandidatePath) -or -not (Test-Path -LiteralPath $CandidatePath -PathType Leaf)) {{ return }}; $candidateFullPath = [System.IO.Path]::GetFullPath($CandidatePath); $encodedCandidate = [System.Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($candidateFullPath)); [Console]::Out.WriteLine('{WINDOWS_REMOTE_PATH_MARKER}' + $encodedCandidate) }}; $pathCommand = Get-Command apollo.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1; if ($null -ne $pathCommand) {{ Emit-ApolloPath $pathCommand.Source }}; $userSid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value; Get-CimInstance Win32_Process -Filter "Name = 'apollo.exe' OR Name = 'apollo-dev.exe'" -ErrorAction SilentlyContinue | ForEach-Object {{ $owner = Invoke-CimMethod -InputObject $_ -MethodName GetOwnerSid -ErrorAction SilentlyContinue; if ($owner.ReturnValue -eq 0 -and $owner.Sid -eq $userSid) {{ Emit-ApolloPath $_.ExecutablePath }} }}; $apolloHome = if ([string]::IsNullOrWhiteSpace($env:APOLLO_HOME)) {{ Join-Path $env:USERPROFILE '.apollo' }} else {{ $env:APOLLO_HOME }}; $activeJunction = Get-Item -LiteralPath (Join-Path $apolloHome 'packages\standalone\current') -Force -ErrorAction SilentlyContinue; if ($null -ne $activeJunction -and -not [string]::IsNullOrWhiteSpace([string]$activeJunction.Target)) {{ Emit-ApolloPath (Join-Path ([string]$activeJunction.Target) 'apollo.exe') }}; Get-ChildItem -Path (Join-Path $env:LOCALAPPDATA 'Apollo\releases\apollo-{}-*\apollo.exe') -ErrorAction SilentlyContinue | ForEach-Object {{ Emit-ApolloPath $_.FullName }}; exit 0"#,
        current_version()
    ))
}

fn windows_remote_binary_candidates(remote_apollo: &RemoteApollo, stdout: &str) -> Vec<RemoteApollo> {
    let mut candidates = Vec::new();
    for path in stdout.lines().filter_map(|line| {
        line.trim()
            .strip_prefix(WINDOWS_REMOTE_PATH_MARKER)
            .and_then(|encoded| decode_windows_remote_path(encoded).ok())
    }) {
        push_if_new_remote_binary_candidate(
            &mut candidates,
            remote_apollo.clone().with_windows_path(path),
        );
    }
    candidates
}

fn push_if_new_remote_binary_candidate(candidates: &mut Vec<RemoteApollo>, candidate: RemoteApollo) {
    if !candidates
        .iter()
        .any(|existing| existing.executable == candidate.executable)
    {
        candidates.push(candidate);
    }
}

fn known_remote_binary_candidate_script(platform: &RemotePlatform) -> String {
    let mut script = String::from(
        r#"home=${HOME:-}
user=${USER:-}
version="#,
    );
    script.push_str(&shell_quote(&current_version()));
    script.push_str(
        r#"
emit() {
    path=$1
    if [ -n "$path" ] && [ -x "$path" ]; then
        printf '%s\n' "$path"
    fi
}
if [ -n "$home" ]; then
    emit "$home/.local/bin/apollo"
    # Installed, but another file kept the installer from linking it.
    (set +f; for path in "$home"/.local/opt/apollo-"$version"-*/apollo; do
        emit "$path"
    done)
fi
"#,
    );
    if platform.os == "macos" {
        script.push_str(
            r#"    emit "/opt/homebrew/bin/apollo"
    emit "/usr/local/bin/apollo"
"#,
        );
    } else if platform.os == "linux" {
        script.push_str(
            r#"    emit "/home/linuxbrew/.linuxbrew/bin/apollo"
"#,
        );
    }
    script.push_str(
        r#"if [ -n "$home" ]; then
    emit "$home/.local/share/mise/installs/apollo/$version/bin/apollo"
    emit "$home/.local/share/mise/installs/apollo/$version/apollo"
    emit "$home/.local/share/mise/installs/github-ogulcancelik-apollo/$version/apollo"
    emit "$home/.nix-profile/bin/apollo"
fi
if [ -n "$user" ]; then
    emit "/etc/profiles/per-user/$user/bin/apollo"
fi
emit "/nix/var/nix/profiles/default/bin/apollo"
emit "/run/current-system/sw/bin/apollo"
"#,
    );

    script
}

fn remote_binary_on_path_any(
    ssh: &RemoteSsh,
    remote_apollo: &RemoteApollo,
) -> io::Result<Option<RemoteApollo>> {
    let output = ssh.posix_user_shell_output("command -v apollo")?;
    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        if let Some(candidate) = remote_apollo_from_path_discovery(remote_apollo, &stdout) {
            return Ok(Some(candidate));
        }
    }

    // Non-POSIX login shells such as xonsh reject `command -v`; retry through
    // /bin/sh while retaining the login-shell probe for shell-initialized PATHs.
    let output = ssh.sh_output("command -v apollo\n")?;
    if !output.status.success() {
        return Ok(None);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(remote_apollo_from_path_discovery(remote_apollo, &stdout))
}

fn remote_apollos_from_path_discovery(remote_apollo: &RemoteApollo, stdout: &str) -> Vec<RemoteApollo> {
    stdout
        .lines()
        .filter_map(|path| remote_apollo_from_path(remote_apollo, path))
        .collect()
}

fn remote_apollo_from_path_discovery(
    remote_apollo: &RemoteApollo,
    stdout: &str,
) -> Option<RemoteApollo> {
    stdout
        .lines()
        .find_map(|path| remote_apollo_from_path(remote_apollo, path))
}

fn remote_apollo_from_path(remote_apollo: &RemoteApollo, path: &str) -> Option<RemoteApollo> {
    let path = path.trim();
    if !path.starts_with('/') {
        return None;
    }
    if is_mise_shim_path(path) {
        return None;
    }
    Some(remote_apollo.clone().with_posix_path(path))
}

fn is_mise_shim_path(path: &str) -> bool {
    path.ends_with("/mise/shims/apollo")
}

fn remote_client_status(
    ssh: &RemoteSsh,
    remote_apollo: &RemoteApollo,
) -> io::Result<Option<RemoteClientStatusJson>> {
    let command = remote_apollo.executable.status_client_command();
    let output = ssh.shell_output(&remote_apollo.platform, &command)?;
    if !output.status.success() {
        if output.status.code() == Some(255) {
            return Err(command_failed("remote SSH connection failed", &output));
        }
        return Ok(None);
    }
    Ok(parse_client_status_json(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

fn remote_binary_supports_endpoint_requirement(
    ssh: &RemoteSsh,
    remote_apollo: &RemoteApollo,
    require_surface_interest: bool,
) -> io::Result<bool> {
    Ok(
        remote_client_status(ssh, remote_apollo)?.is_some_and(|status| {
            status.supports_endpoint_requirement(&remote_apollo.platform, require_surface_interest)
        }),
    )
}

/// Apollo never uploads a binary over SSH, so an override has nothing to
/// install; setting it is an error that says how to install Apollo instead.
fn remote_binary_override_path() -> io::Result<Option<PathBuf>> {
    if std::env::var_os(REMOTE_BINARY_ENV_VAR).is_none() {
        return Ok(None);
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "{REMOTE_BINARY_ENV_VAR} is not supported: Apollo does not upload itself; install Apollo on the remote host with: {}",
            crate::brand::UNIX_INSTALL_COMMAND
        ),
    ))
}

/// Enough of a file to read its executable header, PE offset included.
const EXECUTABLE_HEADER_BYTES: u64 = 4096;

fn read_executable_header(path: &Path) -> Option<Vec<u8>> {
    let mut header = Vec::new();
    File::open(path)
        .ok()?
        .take(EXECUTABLE_HEADER_BYTES)
        .read_to_end(&mut header)
        .ok()?;
    Some(header)
}

pub(crate) fn has_local_executable_header(path: &Path) -> bool {
    read_executable_header(path)
        .is_some_and(|header| native_header_matches(&header, &RemotePlatform::local()))
}

/// True when `header` starts a 64-bit executable that runs natively on
/// `platform`: ELF class and machine on Linux, Mach-O cputype (or a fat slice
/// for it) on macOS, and the PE machine on Windows.
fn native_header_matches(header: &[u8], platform: &RemotePlatform) -> bool {
    const ELF_X86_64: u16 = 62;
    const ELF_AARCH64: u16 = 183;
    const CPU_X86_64: u32 = 0x0100_0007;
    const CPU_ARM64: u32 = 0x0100_000c;
    const PE_X86_64: u16 = 0x8664;
    const PE_ARM64: u16 = 0xaa64;
    let u16_at = |offset: usize, big: bool| {
        let bytes: [u8; 2] = header.get(offset..offset + 2)?.try_into().ok()?;
        Some(if big {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        })
    };
    let u32_at = |offset: usize, big: bool| {
        let bytes: [u8; 4] = header.get(offset..offset + 4)?.try_into().ok()?;
        Some(if big {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        })
    };
    let x86_64 = platform.arch == "x86_64";
    let aarch64 = platform.arch == "aarch64";
    match (platform.os, header.get(..4)) {
        ("linux", Some([0x7f, b'E', b'L', b'F'])) => {
            let big = header.get(5) == Some(&2);
            let machine = u16_at(18, big);
            header.get(4) == Some(&2)
                && ((x86_64 && machine == Some(ELF_X86_64))
                    || (aarch64 && machine == Some(ELF_AARCH64)))
        }
        ("macos", Some(magic)) => {
            let wanted = if x86_64 {
                CPU_X86_64
            } else if aarch64 {
                CPU_ARM64
            } else {
                return false;
            };
            match magic {
                [0xcf, 0xfa, 0xed, 0xfe] => u32_at(4, false) == Some(wanted),
                [0xfe, 0xed, 0xfa, 0xcf] => u32_at(4, true) == Some(wanted),
                [0xca, 0xfe, 0xba, 0xbe | 0xbf] => {
                    let entry_len = if magic[3] == 0xbf { 32 } else { 20 };
                    let Some(count) = u32_at(4, true) else {
                        return false;
                    };
                    // Java class files share this magic; their "count" is huge.
                    count <= 32
                        && (0..count as usize)
                            .any(|slice| u32_at(8 + slice * entry_len, true) == Some(wanted))
                }
                _ => false,
            }
        }
        ("windows", Some([b'M', b'Z', ..])) => {
            let Some(pe) = u32_at(0x3c, false).map(|offset| offset as usize) else {
                return false;
            };
            let machine = u16_at(pe + 4, false);
            header.get(pe..pe + 4) == Some(b"PE\0\0")
                && ((x86_64 && machine == Some(PE_X86_64))
                    || (aarch64 && machine == Some(PE_ARM64)))
        }
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RemoteServerStatus {
    Running {
        version: Option<String>,
        endpoint_protocol_generation: Option<u32>,
        surface_interest: bool,
        health_check: bool,
        live_handoff: bool,
        detached_server_daemon: bool,
    },
    NotRunning,
}

impl RemoteServerStatus {
    fn with_endpoint_negotiation(
        mut self,
        negotiation: &crate::client::endpoint::EndpointNegotiation,
    ) -> Self {
        if let Self::Running {
            surface_interest,
            health_check,
            ..
        } = &mut self
        {
            *surface_interest = negotiation.supports_surface_interest();
            *health_check = negotiation.supports_health_check();
        }
        self
    }
}

fn ensure_remote_server_ready(
    ssh: &RemoteSsh,
    remote_apollo: &RemoteApollo,
    stop_after_install_approved: bool,
    live_handoff_enabled: bool,
    require_surface_interest: bool,
) -> io::Result<()> {
    let status = remote_server_status(ssh, remote_apollo, require_surface_interest)?;
    let RemoteServerStatus::Running {
        version,
        endpoint_protocol_generation,
        surface_interest,
        health_check,
        live_handoff,
        detached_server_daemon,
    } = status
    else {
        return Ok(());
    };

    let Some(reason) = remote_server_restart_reason(
        endpoint_protocol_generation,
        detached_server_daemon,
        require_surface_interest,
        surface_interest,
        health_check,
    ) else {
        return Ok(());
    };
    let Some(reason) = remote_server_replacement(
        crate::brand::IS_APOLLO,
        ssh.target(),
        version.as_deref(),
        reason,
    )?
    else {
        return Ok(());
    };

    if live_handoff_enabled && live_handoff {
        match live_handoff_remote_server(ssh, remote_apollo) {
            Ok(()) => return Ok(()),
            Err(err) => {
                eprintln!("remote live handoff failed: {err}");
                eprintln!("falling back to remote server restart.");
            }
        }
    }

    if stop_after_install_approved {
        stop_remote_server(ssh, remote_apollo)?;
        return Ok(());
    }

    if confirm_remote_server_stop(&ssh.destination(), version.as_deref(), reason)? {
        stop_remote_server(ssh, remote_apollo)?;
    }
    Ok(())
}

/// Whether a running remote server that needs `reason` may be replaced.
/// apollo never replaces or hands off a remote server, the same rule as
/// locally: a required update is an error naming apollo on that host, and an
/// optional restart is skipped.
fn remote_server_replacement(
    apollo: bool,
    target: &str,
    version: Option<&str>,
    reason: RemoteServerRestartReason,
) -> io::Result<Option<RemoteServerRestartReason>> {
    if !apollo {
        return Ok(Some(reason));
    }
    if reason == RemoteServerRestartReason::DaemonDetach {
        return Ok(None);
    }
    Err(io::Error::other(format!(
        "the remote apollo server on {target} is a different version (v{}); update it with apollo on that host",
        version_label(version)
    )))
}

fn remote_server_status(
    ssh: &RemoteSsh,
    remote_apollo: &RemoteApollo,
    require_surface_interest: bool,
) -> io::Result<RemoteServerStatus> {
    let command = remote_apollo
        .executable
        .session_command(&ssh.session_name, &["status", "server", "--json"]);
    let output = ssh.shell_output(&remote_apollo.platform, &command)?;
    if !output.status.success() {
        return Err(command_failed("remote server status failed", &output));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let status = parse_remote_server_status_json(stdout.trim())?;
    if require_surface_interest
        && matches!(
            status,
            RemoteServerStatus::Running {
                endpoint_protocol_generation: Some(
                    crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION
                ),
                surface_interest: true,
                health_check: true,
                ..
            }
        )
    {
        // Older status helpers omit newer capabilities. Ask the live endpoint rather than
        // assuming that the installed binary and the running daemon support the same features.
        let negotiation = probe_remote_endpoint(ssh, remote_apollo)?;
        return Ok(status.with_endpoint_negotiation(&negotiation));
    }
    Ok(status)
}

fn probe_remote_endpoint(
    ssh: &RemoteSsh,
    remote_apollo: &RemoteApollo,
) -> io::Result<crate::client::endpoint::EndpointNegotiation> {
    let path = local_forward_socket_path(ssh.target(), &ssh.session_name);
    // The bridge sets its own flag when it ends, so it cannot share the setup's.
    let stop = Arc::new(AtomicBool::new(false));
    let finished = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            while !finished.load(Ordering::Acquire) {
                if ssh.cancelled.load(Ordering::Acquire) {
                    stop.store(true, Ordering::Release);
                    return;
                }
                thread::sleep(BRIDGE_ACCEPT_POLL);
            }
        });
        let result = probe_through_bridge(ssh, remote_apollo, &path, &stop);
        finished.store(true, Ordering::Release);
        result
    })
}

fn probe_through_bridge(
    ssh: &RemoteSsh,
    remote_apollo: &RemoteApollo,
    path: &Path,
    stop: &Arc<AtomicBool>,
) -> io::Result<crate::client::endpoint::EndpointNegotiation> {
    let bridge = SshStdioBridge::start(
        ssh.target.clone(),
        remote_apollo.clone(),
        path.to_owned(),
        ssh.session_name.clone(),
        ssh.options(),
        true,
        Arc::clone(stop),
    )?;
    let mut stream = crate::ipc::connect_local_stream(path)?;
    // Use the saved client's noninteractive path. This metadata-only attachment never
    // acquires a surface or sends pane input.
    match crate::client::probe_endpoint_negotiation(&mut stream) {
        Ok(negotiation) => Ok(negotiation),
        Err(probe_error) => Err(bridge.reported_failure().unwrap_or(probe_error)),
    }
}

#[derive(Debug, Deserialize)]
struct RemoteClientStatusJson {
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    protocol: Option<u32>,
    #[serde(default)]
    endpoint_protocol_generation: Option<u32>,
    #[serde(default)]
    endpoint_capabilities: Vec<String>,
    #[serde(default)]
    remote_host_bridge: bool,
    #[serde(default)]
    remote_bridge_idle_timeout: bool,
}

impl RemoteClientStatusJson {
    fn supports_endpoint_requirement(
        &self,
        platform: &RemotePlatform,
        require_surface_interest: bool,
    ) -> bool {
        self.endpoint_protocol_generation
            == Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION)
            && (!platform.is_windows() || self.remote_host_bridge)
            && (!require_surface_interest
                || [
                    crate::protocol::endpoint::SURFACE_INTEREST_CAPABILITY,
                    crate::protocol::endpoint::PRESENTATION_EFFECTS_FENCE_CAPABILITY,
                    crate::protocol::endpoint::HEALTH_CHECK_CAPABILITY,
                ]
                .iter()
                .all(|required| {
                    self.endpoint_capabilities
                        .iter()
                        .any(|capability| capability == required)
                }))
    }
}

#[derive(Debug, Deserialize)]
struct RemoteServerStatusJson {
    running: bool,
    version: Option<String>,
    capabilities: Option<RemoteServerCapabilitiesJson>,
}

#[derive(Debug, Deserialize)]
struct RemoteServerCapabilitiesJson {
    live_handoff: bool,
    #[serde(default)]
    detached_server_daemon: bool,
    #[serde(default)]
    endpoint_protocol_generation: Option<u32>,
    #[serde(default)]
    surface_interest: bool,
    #[serde(default)]
    health_check: bool,
}

fn parse_client_status_json(status: &str) -> Option<RemoteClientStatusJson> {
    status
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<RemoteClientStatusJson>(line).ok())
        .find(|status| {
            status.version.is_some()
                || status.protocol.is_some()
                || status.endpoint_protocol_generation.is_some()
                || !status.endpoint_capabilities.is_empty()
        })
}

fn parse_remote_server_status_json(status: &str) -> io::Result<RemoteServerStatus> {
    let parsed: RemoteServerStatusJson = serde_json::from_str(status).map_err(|err| {
        io::Error::other(format!(
            "could not parse remote server status JSON from `{status}`: {err}"
        ))
    })?;
    if !parsed.running {
        return Ok(RemoteServerStatus::NotRunning);
    }

    let capabilities = parsed.capabilities;

    Ok(RemoteServerStatus::Running {
        version: parsed.version,
        endpoint_protocol_generation: capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.endpoint_protocol_generation),
        surface_interest: capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.surface_interest),
        health_check: capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.health_check),
        live_handoff: capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.live_handoff),
        detached_server_daemon: capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.detached_server_daemon),
    })
}

fn confirm_remote_server_stop(
    target: &str,
    version: Option<&str>,
    reason: RemoteServerRestartReason,
) -> io::Result<bool> {
    let required_upgrade = matches!(
        reason,
        RemoteServerRestartReason::EndpointProtocol
            | RemoteServerRestartReason::SurfaceInterest
            | RemoteServerRestartReason::HealthCheck
    );
    if !io::stdin().is_terminal() {
        if required_upgrade {
            return Err(io::Error::other(format!(
                "remote apollo server on {target} needs one final update before this client can attach; run from an interactive terminal to approve updating it"
            )));
        }

        eprintln!(
            "remote apollo server on {target} is still running v{}; it will use {} after it restarts.",
            version_label(version),
            current_version()
        );
        return Ok(false);
    }

    eprintln!("remote apollo server on {target} is currently running:");
    eprintln!("  server: v{}", version_label(version));
    eprintln!("  prepared binary: {}", current_version());
    eprintln!();

    match reason {
        RemoteServerRestartReason::EndpointProtocol => {
            eprintln!(
                "the remote server predates Apollo's stable endpoint protocol and must update before this client can attach."
            );
        }
        RemoteServerRestartReason::SurfaceInterest => {
            eprintln!(
                "the remote server must restart before it can join saved SSH endpoint federation."
            );
        }
        RemoteServerRestartReason::HealthCheck => {
            eprintln!("the remote server must restart to enable saved SSH endpoint health checks.");
        }
        RemoteServerRestartReason::DaemonDetach => {
            eprintln!(
                "the remote server was started by a apollo build that may not survive SSH connection loss. restart it so network drops disconnect only this client."
            );
        }
    }

    eprintln!("This stops active remote pane processes, including shells, agents, dev servers, and tests.");
    let prompt = if required_upgrade {
        "stop and update the remote server, then continue attaching? [y/N] "
    } else {
        "restart the remote server now? [y/N] "
    };
    eprint!("{prompt}");
    io::stderr().flush()?;

    if read_remote_confirmation(&mut io::stdin().lock(), false)? {
        return Ok(true);
    }
    if required_upgrade {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "remote apollo server stop cancelled",
        ));
    }

    Ok(false)
}

fn live_handoff_remote_server(ssh: &RemoteSsh, remote_apollo: &RemoteApollo) -> io::Result<()> {
    let status = remote_client_status(ssh, remote_apollo)?.ok_or_else(|| {
        io::Error::other("could not inspect the prepared remote apollo binary before live handoff")
    })?;
    let protocol = status.protocol.ok_or_else(|| {
        io::Error::other("prepared remote apollo did not report its private protocol")
    })?;
    let version = status
        .version
        .filter(|version| !version.is_empty())
        .ok_or_else(|| io::Error::other("prepared remote apollo did not report its version"))?;
    let command =
        remote_apollo
            .executable
            .live_handoff_command(&ssh.session_name, protocol, &version);
    let output = ssh.shell_output(&remote_apollo.platform, &command)?;
    if !output.status.success() {
        return Err(command_failed("remote server live handoff failed", &output));
    }

    eprintln!(
        "handed off the remote apollo server on {}; reconnecting to the prepared server.",
        ssh.target()
    );
    Ok(())
}

fn stop_remote_server(ssh: &RemoteSsh, remote_apollo: &RemoteApollo) -> io::Result<()> {
    let command = remote_apollo
        .executable
        .session_command(&ssh.session_name, &["server", "stop"]);
    let output = ssh.shell_output(&remote_apollo.platform, &command)?;
    if !output.status.success() {
        return Err(command_failed("remote server stop failed", &output));
    }

    wait_for_remote_server_shutdown(ssh, remote_apollo)?;
    eprintln!(
        "stopped the remote apollo server on {}; it will restart when the remote client bridge attaches.",
        ssh.target()
    );
    Ok(())
}

fn wait_for_remote_server_shutdown(ssh: &RemoteSsh, remote_apollo: &RemoteApollo) -> io::Result<()> {
    let deadline = Instant::now() + REMOTE_SERVER_SHUTDOWN_CONFIRM_TIMEOUT;
    loop {
        if remote_server_status(ssh, remote_apollo, false)? == RemoteServerStatus::NotRunning {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "shutdown was requested, but the old remote apollo server on {target} is still responding after {} seconds",
                    REMOTE_SERVER_SHUTDOWN_CONFIRM_TIMEOUT.as_secs(),
                    target = ssh.target()
                ),
            ));
        }
        thread::sleep(REMOTE_SERVER_SHUTDOWN_POLL_INTERVAL);
    }
}

fn version_label(version: Option<&str>) -> &str {
    version.unwrap_or("unknown")
}

fn read_remote_confirmation(reader: &mut impl io::BufRead, default: bool) -> io::Result<bool> {
    let mut answer = String::new();
    if reader.read_line(&mut answer)? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "remote setup cancelled",
        ));
    }
    match answer.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Ok(true),
        "n" | "no" => Ok(false),
        "" => Ok(default),
        _ => Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "remote setup cancelled: expected yes or no",
        )),
    }
}

fn posix_remote_api_discovery_script(platform: &RemotePlatform, session: &str) -> String {
    format!(
        r#"set -f
candidates=$(
command -v apollo
{discovery}
)
IFS='
'
for candidate in $candidates; do
    case "$candidate" in
        */mise/shims/apollo) continue ;;
        /*) ;;
        *) continue ;;
    esac
    [ -x "$candidate" ] || continue
    if capability=$("$candidate" --session {session} remote-api-bridge --check </dev/null 2>/dev/null) && [ "$capability" = apollo-api-bridge-v1 ]; then
        printf '%s\n' "$candidate"
        exit 0
    fi
done
printf '%s\n' 'remote Apollo does not support machine API forwarding; update Apollo on this machine' >&2
exit 2"#,
        discovery = known_remote_binary_candidate_script(platform),
        session = shell_quote(session),
    )
}

pub(super) const STALE_API_METADATA: &str = "apollo-machine-metadata-stale-v1";

pub(super) fn cached_remote_api_command(
    metadata: &crate::client::endpoint::SshMachineMetadata,
    session: &str,
) -> String {
    if metadata.os == "windows" {
        let path = crate::platform::quote_powershell_arg(&metadata.executable);
        let session_arg = crate::platform::quote_powershell_arg(session);
        let probe = format!(
            "$capability = & {path} --session {session_arg} remote-api-bridge --check 2>$null; if ($LASTEXITCODE -ne 0 -or $capability -ne 'apollo-api-bridge-v1') {{ [Console]::Error.WriteLine('{STALE_API_METADATA}'); exit 78 }}; "
        );
        return windows_powershell_script_command(&format!(
            "{probe}{}",
            windows_powershell_streaming_application_script(
                &metadata.executable,
                &["--session", session, "remote-api-bridge"]
            ),
        ));
    }
    let path = shell_quote(&metadata.executable);
    let session = shell_quote(session);
    let script = format!(
        "if capability=$({path} --session {session} remote-api-bridge --check </dev/null 2>/dev/null) && [ \"$capability\" = apollo-api-bridge-v1 ]; then\n{}\nelse\n    printf '%s\\n' '{STALE_API_METADATA}' >&2\n    exit 78\nfi",
        posix_remote_output_command(&format!(
            "exec {path} --session {session} remote-api-bridge <&3"
        )),
    );
    posix_base64_command(&script)
}

pub(super) fn remote_api_bridge_command(
    remote_apollo: &RemoteApollo,
    session_name: &str,
    check: bool,
) -> String {
    let mut args = vec!["--session", session_name, "remote-api-bridge"];
    if check {
        args.push("--check");
    }
    match &remote_apollo.executable {
        RemoteExecutable::PosixShellPath(_) => {
            posix_remote_output_command(&format!("exec {}", remote_apollo.executable.command(&args)))
        }
        RemoteExecutable::WindowsPath(path) => {
            windows_powershell_streaming_application_command(path, &args)
        }
    }
}
fn reattach_command(
    program: &str,
    target: &str,
    session_name: &str,
    keybindings: RemoteKeybindings,
    live_handoff: bool,
) -> String {
    let program = crate::platform::remote_reattach_program(program);
    let target = crate::platform::remote_reattach_argument(target);
    let mut command = format!("{program} --remote {target}");
    if keybindings != RemoteKeybindings::Local {
        command.push_str(" --remote-keybindings ");
        command.push_str(keybindings.as_str());
    }
    if live_handoff {
        command.push_str(" --handoff");
    }
    if session_name != crate::session::DEFAULT_SESSION_NAME {
        command.push_str(" --session ");
        command.push_str(&crate::platform::remote_reattach_argument(session_name));
    }
    command
}

fn command_failed(context: &str, output: &Output) -> io::Error {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    if stderr.is_empty() {
        io::Error::other(format!("{context}: {}", output.status))
    } else {
        io::Error::other(format!("{context}: {stderr}"))
    }
}

pub(super) struct SshStdioBridge {
    local_socket: PathBuf,
    socket_identity: crate::ipc::SocketFileIdentity,
    should_stop: Arc<AtomicBool>,
    failure_rx: mpsc::Receiver<io::Error>,
    thread: Option<JoinHandle<()>>,
}

impl SshStdioBridge {
    pub(super) fn start(
        target: String,
        remote_apollo: RemoteApollo,
        local_socket: PathBuf,
        session_name: String,
        ssh_options: Option<&ManagedSshOptions>,
        noninteractive: bool,
        should_stop: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        Self::start_command(
            target,
            if noninteractive && remote_apollo.bridge_idle_timeout {
                remote_apollo
                    .executable
                    .bridge_command_with_idle_timeout(&session_name, true)
            } else {
                remote_apollo.executable.bridge_command(&session_name)
            },
            local_socket,
            ssh_options,
            noninteractive,
            should_stop,
        )
    }

    pub(super) fn start_command(
        target: String,
        remote_command: String,
        local_socket: PathBuf,
        ssh_options: Option<&ManagedSshOptions>,
        noninteractive: bool,
        should_stop: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        crate::ipc::prepare_socket_path(&local_socket, |path| {
            format!("remote bridge is already listening at {}", path.display())
        })?;
        let listener = crate::ipc::bind_private_local_listener(&local_socket)?;
        let socket_identity = crate::ipc::socket_file_identity(&local_socket)?;
        if let Err(err) =
            crate::ipc::restrict_socket_permissions(&local_socket, BRIDGE_SOCKET_PERMISSION_MODE)
        {
            let _ = crate::ipc::remove_socket_file_if_owned(&local_socket, &socket_identity);
            return Err(err);
        }
        if let Err(err) = listener.set_nonblocking(ListenerNonblockingMode::Accept) {
            let _ = crate::ipc::remove_socket_file_if_owned(&local_socket, &socket_identity);
            return Err(err);
        }

        let thread_stop = Arc::clone(&should_stop);
        let thread_ssh_options = ssh_options.cloned();
        let (failure_tx, failure_rx) = mpsc::sync_channel(1);
        let thread = thread::spawn(move || {
            while !thread_stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok(stream) => {
                        if let Err(err) = bridge_connection(
                            stream,
                            &target,
                            &remote_command,
                            thread_ssh_options.as_ref(),
                            noninteractive,
                            &thread_stop,
                        ) {
                            let _ =
                                failure_tx.try_send(io::Error::new(err.kind(), err.to_string()));
                            if noninteractive {
                                tracing::warn!(error = %err, "saved SSH endpoint bridge failed");
                            } else {
                                eprintln!("apollo: remote bridge failed: {err}");
                            }
                        }
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(BRIDGE_ACCEPT_POLL);
                    }
                    Err(err) => {
                        if noninteractive {
                            tracing::warn!(error = %err, "saved SSH endpoint listener failed");
                        } else {
                            eprintln!("apollo: remote bridge listener failed: {err}");
                        }
                        break;
                    }
                }
            }
        });

        Ok(Self {
            local_socket,
            socket_identity,
            should_stop,
            failure_rx,
            thread: Some(thread),
        })
    }

    pub(super) fn reported_failure(&self) -> Option<io::Error> {
        self.failure_rx
            .recv_timeout(BRIDGE_FAILURE_REPORT_TIMEOUT)
            .ok()
    }
}

impl Drop for SshStdioBridge {
    fn drop(&mut self) {
        self.should_stop.store(true, Ordering::Release);
        #[cfg(unix)]
        let _ = crate::ipc::remove_socket_file_if_owned(&self.local_socket, &self.socket_identity);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        #[cfg(windows)]
        let _ = crate::ipc::remove_socket_file_if_owned(&self.local_socket, &self.socket_identity);
    }
}

fn ssh_config_quote(path: &str) -> String {
    format!("\"{path}\"")
}

fn ssh_config_include_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    if std::path::MAIN_SEPARATOR == '\\' {
        ssh_config_quote(&path.replace('\\', "/"))
    } else {
        ssh_config_quote(&path)
    }
}

/// Returns the `Include` value for the user's SSH config, or `None` when there
/// is nothing useful to include.
///
/// Git for Windows' OpenSSH (MSYS) does not resolve Windows drive-letter paths
/// inside `Include`, so an absolute `C:/.../.ssh/config` path is silently
/// ignored when apollo runs under Git Bash and host aliases stop resolving.
/// `~/.ssh/config` is expanded by both Windows OpenSSH (to the user profile)
/// and MSYS OpenSSH (through `HOME`), so each shell's `ssh` reads the same user
/// config it would read by default. A missing config is harmless because
/// OpenSSH ignores an `Include` that matches nothing.
#[cfg(windows)]
fn ssh_user_config_include(_path: Option<&Path>) -> Option<String> {
    Some(ssh_config_quote("~/.ssh/config"))
}

#[cfg(not(windows))]
fn ssh_user_config_include(path: Option<&Path>) -> Option<String> {
    path.filter(|path| path.is_file())
        .map(ssh_config_include_path)
}

/// Builds a temporary ssh config that includes the user's settings first, so
/// OpenSSH's first-value-wins behavior preserves explicit user keepalives.
fn write_managed_ssh_config(target: &str) -> io::Result<ManagedSshConfig> {
    let paths = crate::platform::remote_ssh_config_paths();
    let control_path = if paths.multiplexing {
        Some(crate::platform::shared_ssh_control_path(
            &crate::config::config_path(),
            target,
        )?)
    } else {
        None
    };

    let dir = crate::platform::create_remote_ssh_config_dir(SSH_CONTROL_SOCKET_NAME)?;
    let path = dir.join("config");
    let mut contents = String::new();
    if let Some(include) = ssh_user_config_include(paths.user_config.as_deref()) {
        contents.push_str(&format!("Include {include}\n"));
    }
    if let Some(system_config) = paths.system_config.filter(|path| path.is_file()) {
        contents.push_str(&format!(
            "Include {}\n",
            ssh_config_include_path(&system_config)
        ));
    }
    contents.push_str("Host *\n");
    contents.push_str("  ServerAliveInterval 15\n");
    contents.push_str("  ServerAliveCountMax 4\n");

    let write_result = (|| {
        let mut file = crate::platform::create_remote_ssh_config_file(&path)?;
        file.write_all(contents.as_bytes())
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_dir_all(&dir);
        return Err(err);
    }
    Ok(ManagedSshConfig {
        options: ManagedSshOptions {
            config_path: path,
            control_path,
            _directory: Arc::new(ManagedSshConfigDirectory(dir)),
        },
    })
}

struct BridgeUploadStop {
    stopped: AtomicBool,
    wake: crate::platform::RemoteBridgeWake,
}

impl BridgeUploadStop {
    fn new() -> io::Result<Self> {
        Ok(Self {
            stopped: AtomicBool::new(false),
            wake: crate::platform::RemoteBridgeWake::new()?,
        })
    }

    fn cancel(&self) {
        if !self.stopped.swap(true, Ordering::AcqRel) {
            if let Err(error) = self.wake.cancel() {
                tracing::debug!(%error, "remote bridge read cancellation failed");
            }
        }
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
}

#[cfg(all(test, unix))]
pub(crate) fn bridge_upload_cancellation_for_test(
    stream: crate::ipc::LocalStream,
    mut writer: impl io::Write + Send + 'static,
) -> impl FnOnce() {
    stream.set_nonblocking(true).unwrap();
    let stop = Arc::new(BridgeUploadStop::new().unwrap());
    let worker_stop = Arc::clone(&stop);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        let closed = AtomicBool::new(false);
        let result = copy_local_stream_to_writer(
            stream,
            &mut writer,
            &worker_stop,
            &AtomicBool::new(false),
            &closed,
        );
        done_tx
            .send((result, closed.load(Ordering::Acquire)))
            .unwrap();
    });
    move || {
        stop.cancel();
        let (result, closed) = done_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        worker.join().unwrap();
        result.unwrap();
        assert!(!closed, "upload cancellation must not report peer EOF");
    }
}

fn bridge_connection(
    stream: crate::ipc::LocalStream,
    target: &str,
    remote_command: &str,
    ssh_options: Option<&ManagedSshOptions>,
    noninteractive: bool,
    bridge_stop: &Arc<AtomicBool>,
) -> io::Result<()> {
    let mut command = Command::new("ssh");
    apply_managed_ssh_options(&mut command, ssh_options);
    if noninteractive {
        apply_noninteractive_ssh_options(&mut command);
    }
    command
        .arg("-T")
        .arg(target)
        .arg(remote_command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(if noninteractive {
            Stdio::piped()
        } else {
            Stdio::inherit()
        });

    bridge_child(stream, command, bridge_stop)
}

fn bridge_child(
    stream: crate::ipc::LocalStream,
    mut command: Command,
    bridge_stop: &Arc<AtomicBool>,
) -> io::Result<()> {
    let upload_stop = Arc::new(BridgeUploadStop::new()?);

    let mut child =
        OwnedSshChild(command.spawn().map_err(|err| {
            io::Error::new(err.kind(), format!("failed to start ssh bridge: {err}"))
        })?);
    let pipe_control = PipeControl::new(Arc::clone(bridge_stop));
    let stdin = child
        .0
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("ssh bridge stdin missing"))?;
    let stdout = child
        .0
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("ssh bridge stdout missing"))?;
    let mut child_stdin = CancellablePipe::new(
        crate::platform::ChildPipe::new_writer(stdin)?,
        &pipe_control,
    );
    let child_stdout = CancellablePipe::new(
        crate::platform::ChildPipe::new_reader(stdout)?,
        &pipe_control,
    );
    let stderr = child
        .0
        .stderr
        .take()
        .map(crate::platform::ChildPipe::new_reader)
        .transpose()?
        .map(|pipe| CancellablePipe::new(pipe, &pipe_control));
    let stream_to_child = stream.try_clone()?;
    // Both directions poll their own reads; writes must also remain cancellable on Windows.
    stream.set_nonblocking(true)?;
    let stderr_reader = stderr.map(|stderr| thread::spawn(move || capture_ssh_stderr(stderr)));
    let mut child_to_stream = stream;

    let connection_stop = Arc::new(AtomicBool::new(false));
    let client_closed = Arc::new(AtomicBool::new(false));
    let upload_cancel = Arc::clone(&upload_stop);
    let upload_bridge_stop = Arc::clone(bridge_stop);
    let upload_client_closed = Arc::clone(&client_closed);
    let upload = thread::spawn(move || {
        copy_local_stream_to_writer(
            stream_to_child,
            &mut child_stdin,
            &upload_cancel,
            &upload_bridge_stop,
            &upload_client_closed,
        )
    });
    let download_stop = Arc::clone(&connection_stop);
    let download_bridge_stop = Arc::clone(bridge_stop);
    let download_upload_stop = Arc::clone(&upload_stop);
    let download = thread::spawn(move || {
        let mut child_stdout = io::BufReader::new(child_stdout);
        let result = discard_remote_output_preamble(&mut child_stdout).and_then(|()| {
            copy_reader_to_local_stream(
                &mut child_stdout,
                &mut child_to_stream,
                &download_stop,
                &download_bridge_stop,
            )
        });
        download_upload_stop.cancel();
        result
    });

    let mut stopped_at = None;
    let (status_result, child_exited) = loop {
        match child.0.try_wait() {
            Ok(Some(status)) => {
                upload_stop.cancel();
                pipe_control.finish_reads();
                break (Ok(status), true);
            }
            Ok(None) => {}
            Err(err) => {
                connection_stop.store(true, Ordering::Release);
                upload_stop.cancel();
                let _ = child.0.kill();
                let _ = child.0.wait();
                break (Err(err), false);
            }
        }
        if bridge_stop.load(Ordering::Acquire) {
            connection_stop.store(true, Ordering::Release);
            upload_stop.cancel();
            let _ = child.0.kill();
            break (child.0.wait(), false);
        }
        if client_closed.load(Ordering::Acquire) || upload.is_finished() || download.is_finished() {
            upload_stop.cancel();
            let stopped_at = stopped_at.get_or_insert_with(Instant::now);
            if stopped_at.elapsed() >= Duration::from_millis(250) {
                connection_stop.store(true, Ordering::Release);
                let _ = child.0.kill();
                break (child.0.wait(), false);
            }
        }
        thread::sleep(BRIDGE_ACCEPT_POLL);
    };
    upload_stop.cancel();
    if !child_exited {
        connection_stop.store(true, Ordering::Release);
        pipe_control.stop();
    }
    let upload_result = upload
        .join()
        .map_err(|_| io::Error::other("remote bridge upload worker panicked"))?;
    let download_result = download
        .join()
        .map_err(|_| io::Error::other("remote bridge download worker panicked"))?;
    let stderr = match stderr_reader {
        Some(reader) => reader
            .join()
            .map_err(|_| io::Error::other("SSH stderr reader panicked"))??,
        None => Vec::new(),
    };
    let status = status_result?;

    let stopping = bridge_stop.load(Ordering::Acquire);
    let client_closed = client_closed.load(Ordering::Acquire);
    if child_exited && !status.success() && !stopping && !client_closed {
        return Err(ssh_bridge_exit_error(status, &stderr));
    }
    if !stopping && !client_closed {
        upload_result.map_err(|err| {
            io::Error::new(err.kind(), format!("remote bridge upload failed: {err}"))
        })?;
        download_result.map_err(|err| {
            io::Error::new(err.kind(), format!("remote bridge download failed: {err}"))
        })?;
    }

    if status.success() || stopping || client_closed {
        Ok(())
    } else {
        Err(ssh_bridge_exit_error(status, &stderr))
    }
}

fn ssh_bridge_exit_error(status: std::process::ExitStatus, stderr: &[u8]) -> io::Error {
    let stderr = String::from_utf8_lossy(stderr);
    let stderr = stderr.trim();
    let message = if stderr.is_empty() {
        format!("ssh bridge exited with {status}")
    } else {
        format!("remote SSH connection failed: {stderr}")
    };
    io::Error::new(io::ErrorKind::ConnectionAborted, message)
}

fn capture_ssh_stderr(mut stderr: impl io::Read) -> io::Result<Vec<u8>> {
    let mut captured = Vec::new();
    let mut buffer = [0_u8; 4 * 1024];
    loop {
        let read = stderr.read(&mut buffer)?;
        if read == 0 {
            return Ok(captured);
        }
        let remaining = NONINTERACTIVE_SSH_STDERR_LIMIT.saturating_sub(captured.len());
        captured.extend_from_slice(&buffer[..read.min(remaining)]);
    }
}

fn discard_remote_output_preamble(reader: &mut impl io::BufRead) -> io::Result<()> {
    let marker = REMOTE_OUTPUT_READY_MARKER.as_bytes();
    let mut matched = 0;
    let mut matching = true;
    loop {
        let (consumed, ready) = {
            let buffer = reader.fill_buf()?;
            if buffer.is_empty() {
                if matching && matched == marker.len() {
                    return Ok(());
                }
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "remote command exited before producing its output marker",
                ));
            }

            let mut consumed = 0;
            let mut ready = false;
            for &byte in buffer {
                consumed += 1;
                if byte == b'\n' {
                    if matching && matched == marker.len() {
                        ready = true;
                        break;
                    }
                    matched = 0;
                    matching = true;
                } else if matching && matched < marker.len() && byte == marker[matched] {
                    matched += 1;
                } else if matching && (matched != marker.len() || byte != b'\r') {
                    matching = false;
                }
            }
            (consumed, ready)
        };
        reader.consume(consumed);
        if ready {
            return Ok(());
        }
    }
}

fn copy_reader_to_local_stream<R: io::Read>(
    reader: &mut R,
    stream: &mut crate::ipc::LocalStream,
    connection_stop: &AtomicBool,
    bridge_stop: &AtomicBool,
) -> io::Result<u64> {
    let mut buffer = [0_u8; 16 * 1024];
    let mut total = 0;

    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => return Ok(total),
            Ok(read) => read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        let mut written = 0;
        while written < read {
            if connection_stop.load(Ordering::Acquire) || bridge_stop.load(Ordering::Acquire) {
                return Ok(total);
            }
            // Match the endpoint writer: larger nonblocking Windows writes can make
            // no progress when a client polls its 512-byte named-pipe buffer.
            let chunk_len = (read - written).min(if cfg!(windows) { 512 } else { 4 * 1024 });
            match stream.write(&buffer[written..written + chunk_len]) {
                Ok(0) => thread::sleep(BRIDGE_IO_POLL),
                Ok(count) => written += count,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(BRIDGE_IO_POLL);
                }
                Err(err) => return Err(err),
            }
        }
        stream.flush()?;
        total += read as u64;
    }
}

fn copy_local_stream_to_writer<W: io::Write>(
    mut stream: crate::ipc::LocalStream,
    writer: &mut W,
    connection_stop: &BridgeUploadStop,
    bridge_stop: &AtomicBool,
    client_closed: &AtomicBool,
) -> io::Result<u64> {
    let mut buffer = [0_u8; 16 * 1024];
    let mut total = 0;

    while !connection_stop.is_stopped() && !bridge_stop.load(Ordering::Acquire) {
        #[cfg(all(test, unix))]
        tests::UPLOAD_READ_ATTEMPTS.with(|attempts| {
            if let Some(attempts) = attempts.borrow().as_ref() {
                attempts.fetch_add(1, Ordering::Relaxed);
            }
        });
        match crate::ipc::poll_local_stream_read_count(&mut stream, &mut buffer)? {
            crate::ipc::LocalStreamReadCount::Data(read) => {
                writer.write_all(&buffer[..read])?;
                writer.flush()?;
                total += read as u64;
            }
            crate::ipc::LocalStreamReadCount::Pending => {
                connection_stop.wake.wait(&stream)?;
            }
            crate::ipc::LocalStreamReadCount::Closed => {
                client_closed.store(true, Ordering::Release);
                break;
            }
        }
    }

    Ok(total)
}

fn run_client_process(
    local_socket: &Path,
    reattach_command: &str,
    keybindings: RemoteKeybindings,
    target: &str,
    session: &str,
) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut command = Command::new(exe);
    command.arg("client");
    configure_remote_client_environment(
        &mut command,
        local_socket,
        reattach_command,
        keybindings,
        target,
        session,
    )?;
    let status = command
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()?;

    if status.success() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            format!("remote client exited with {status}"),
        ))
    }
}

fn configure_remote_client_environment(
    command: &mut Command,
    local_socket: &Path,
    reattach_command: &str,
    keybindings: RemoteKeybindings,
    target: &str,
    session: &str,
) -> io::Result<()> {
    let preference_identity =
        serde_json::to_string(&(target, session)).map_err(io::Error::other)?;
    command
        .env(
            crate::server::socket_paths::CLIENT_SOCKET_PATH_ENV_VAR,
            local_socket,
        )
        .env(REMOTE_PREFERENCES_ENV_VAR, preference_identity)
        .env(REATTACH_COMMAND_ENV_VAR, reattach_command)
        .env(REMOTE_KEYBINDINGS_ENV_VAR, keybindings.as_str())
        .env_remove(crate::api::SOCKET_PATH_ENV_VAR);
    Ok(())
}

fn local_forward_socket_path(target: &str, session_name: &str) -> PathBuf {
    let pid = std::process::id();
    let target_clean = sanitize_path_component(target);
    let session_clean = sanitize_path_component(session_name);
    let readable_name = format!("apollo-remote-{pid}-{target_clean}-{session_clean}.sock");
    let target_prefix: String = target_clean.chars().take(8).collect();
    let hash = short_socket_hash(target, session_name);
    let short_name = format!("apollo-r-{pid}-{target_prefix}-{hash}.sock");
    crate::platform::remote_bridge_endpoint_path(&readable_name, &short_name)
}

#[cfg(all(test, unix))]
fn fits_unix_socket_path(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;

    path.as_os_str().as_bytes().len() <= 103
}

fn short_socket_hash(target: &str, session: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    target.hash(&mut hasher);
    0u8.hash(&mut hasher);
    session.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn sanitize_path_component(input: &str) -> String {
    let sanitized: String = input
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '-'
            }
        })
        .collect();

    sanitized.trim_matches('-').chars().take(32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    #[ignore = "requires a private loopback OpenSSH fixture"]
    fn shared_transport_loopback_fixture() {
        let config = std::env::var_os("APOLLO_SSH_FIXTURE_CONFIG").expect("fixture SSH config");
        let control =
            std::env::var_os("APOLLO_SSH_FIXTURE_CONTROL").expect("fixture control socket");
        let directory = crate::platform::create_remote_ssh_config_dir("ctl").unwrap();
        let config_path = directory.join("config");
        fs::copy(config, &config_path).unwrap();
        let ssh = RemoteSsh {
            target: "fixture".into(),
            session_name: "fixture".into(),
            managed_config: Some(ManagedSshConfig {
                options: ManagedSshOptions {
                    config_path,
                    control_path: Some(PathBuf::from(control)),
                    _directory: Arc::new(ManagedSshConfigDirectory(directory)),
                },
            }),
            noninteractive: true,
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let mode = std::env::var("APOLLO_SSH_FIXTURE_MODE").unwrap_or_default();
        let outcome = if mode == "baseline" {
            Ok(false)
        } else {
            ssh.prepare_shared_transport()
        };
        let expected = std::env::var("APOLLO_SSH_FIXTURE_ERROR").unwrap_or_default();
        if expected.is_empty() {
            outcome.unwrap();
            if !mode.is_empty() {
                let mut command = ssh.command();
                command.arg("exit");
                let output = ssh
                    .bounded_control_output(command, SSH_CONTROL_TIMEOUT)
                    .unwrap();
                assert!(output.status.success());
            }
        } else {
            assert!(outcome.unwrap_err().to_string().contains(&expected));
        }
    }

    #[test]
    fn bridge_cancellation_releases_stalled_preamble_upload_and_download() {
        for mode in ["bridge-preamble", "bridge-input", "bridge-output"] {
            let socket =
                std::env::temp_dir().join(format!("hbridge-{}-{mode}.sock", std::process::id()));
            let listener = crate::ipc::bind_private_local_listener(&socket).unwrap();
            let mut client = crate::ipc::connect_local_stream(&socket).unwrap();
            let server = listener.accept().unwrap();
            drop(listener);
            fs::remove_file(socket).unwrap();
            client.set_nonblocking(true).unwrap();
            let fixture = super::super::process::tests::PipeFixture::new(mode);
            let mut command = fixture.command();
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let stop = Arc::new(AtomicBool::new(false));
            let worker_stop = Arc::clone(&stop);
            let (done_tx, done_rx) = mpsc::channel();
            let worker = thread::spawn(move || {
                done_tx
                    .send(bridge_child(server, command, &worker_stop))
                    .unwrap();
            });
            let descendant = fixture.ready();
            // Fill upload buffers while the fixture deliberately never reads stdin.
            let deadline = Instant::now() + Duration::from_millis(150);
            while Instant::now() < deadline {
                if mode == "bridge-input" {
                    let _ = client.write(&[b'x'; 16 * 1024]);
                }
                thread::sleep(Duration::from_millis(1));
            }
            stop.store(true, Ordering::Release);
            let result = done_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("bridge worker completes");
            worker.join().unwrap();
            assert!(result.is_ok(), "{mode}: {result:?}");
            assert!(
                crate::platform::process_exists(descendant),
                "{mode}: cleanup waited for or killed the independent holder"
            );
        }
    }

    #[test]
    fn bridge_drains_final_output_while_descendant_retains_pipes() {
        let socket =
            std::env::temp_dir().join(format!("hbridge-{}-final.sock", std::process::id()));
        let listener = crate::ipc::bind_private_local_listener(&socket).unwrap();
        let mut client = crate::ipc::connect_local_stream(&socket).unwrap();
        let server = listener.accept().unwrap();
        drop(listener);
        fs::remove_file(socket).unwrap();
        let fixture = super::super::process::tests::PipeFixture::new("bridge-final");
        let mut command = fixture.command();
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let worker =
            thread::spawn(move || bridge_child(server, command, &Arc::new(AtomicBool::new(false))));
        let descendant = fixture.ready();
        let mut output = Vec::new();
        client.read_to_end(&mut output).unwrap();
        worker.join().unwrap().unwrap();
        assert!(
            crate::platform::process_exists(descendant),
            "cleanup waited for or killed the independent holder"
        );
        assert!(String::from_utf8_lossy(&output).contains("final child output"));
    }

    #[test]
    fn remote_client_preferences_cross_process_handoff() {
        let root =
            std::env::temp_dir().join(format!("apollo-preference-handoff-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for bridge in ["bridge-100.sock", "bridge-200.sock"] {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.args(["--exact", "client::shell::tests::keybindings_settings::remote_client_preferences_process_child", "--nocapture"]);
            command
                .env("APOLLO_TEST_PREFERENCES_CHILD", "1")
                .env("XDG_STATE_HOME", &root);
            // A stale inherited identity must be replaced by this launch's identity.
            command.env(REMOTE_PREFERENCES_ENV_VAR, r#"["wrong", "session"]"#);
            configure_remote_client_environment(
                &mut command,
                &root.join(bridge),
                "apollo --remote dev",
                RemoteKeybindings::Local,
                "dev",
                "agents",
            )
            .unwrap();
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "child failed: {}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "child test did not run: {}",
                String::from_utf8_lossy(&output.stdout)
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    fn decode_windows_command(command: &str) -> String {
        let encoded = command
            .strip_prefix("powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand ")
            .expect("encoded PowerShell command");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .expect("base64");
        let utf16 = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>();
        String::from_utf16(&utf16).expect("UTF-16LE")
    }

    #[cfg(unix)]
    thread_local! {
        pub(super) static UPLOAD_READ_ATTEMPTS: std::cell::RefCell<Option<Arc<std::sync::atomic::AtomicUsize>>> = const { std::cell::RefCell::new(None) };
    }

    #[cfg(unix)]
    fn upload_test_streams(name: &str) -> (crate::ipc::LocalStream, crate::ipc::LocalStream) {
        let socket = local_forward_socket_path(name, "upload-test");
        let listener = crate::ipc::bind_private_local_listener(&socket).unwrap();
        let client = crate::ipc::connect_local_stream(&socket).unwrap();
        let server = listener.accept().unwrap();
        server.set_nonblocking(true).unwrap();
        drop(listener);
        std::fs::remove_file(socket).unwrap();
        (client, server)
    }

    #[cfg(unix)]
    #[test]
    fn bridge_upload_idle_waits_without_repeated_reads_and_cancels() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::mpsc;

        let (mut client, stream) = upload_test_streams("idle");
        let attempts = Arc::new(AtomicUsize::new(0));
        let worker_attempts = Arc::clone(&attempts);
        let stop = Arc::new(BridgeUploadStop::new().unwrap());
        let worker_stop = Arc::clone(&stop);
        let (done_tx, done_rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            UPLOAD_READ_ATTEMPTS.with(|slot| *slot.borrow_mut() = Some(worker_attempts));
            let mut output = Vec::new();
            let closed = AtomicBool::new(false);
            let result = copy_local_stream_to_writer(
                stream,
                &mut output,
                &worker_stop,
                &AtomicBool::new(false),
                &closed,
            );
            done_tx
                .send((result, output, closed.load(Ordering::Acquire)))
                .unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while attempts.load(Ordering::Relaxed) == 0 {
            assert!(Instant::now() < deadline, "upload worker did not start");
            thread::sleep(Duration::from_millis(1));
        }
        thread::sleep(Duration::from_millis(100));
        let idle_reads = attempts.load(Ordering::Relaxed);
        client.write_all(b"pane input").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while attempts.load(Ordering::Relaxed) < idle_reads + 2 {
            assert!(
                Instant::now() < deadline,
                "input did not wake the upload worker"
            );
            thread::sleep(Duration::from_millis(1));
        }
        thread::sleep(Duration::from_millis(100));
        let reads_after_input = attempts.load(Ordering::Relaxed);
        stop.cancel();
        let (result, output, closed) = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        worker.join().unwrap();
        assert_eq!(result.unwrap(), 10);
        assert_eq!(output, b"pane input");
        assert!(!closed, "cancellation is not a peer disconnect");
        assert_eq!(idle_reads, 1, "idle forwarding must wait, not retry reads");
        assert_eq!(
            reads_after_input, 3,
            "forwarding must sleep again after input"
        );
    }

    #[cfg(unix)]
    #[test]
    fn bridge_upload_cancel_before_wait_preserves_download() {
        use std::io::Read as _;

        let (mut client, stream) = upload_test_streams("cancel-before-wait");
        let mut download = stream.try_clone().unwrap();
        let stop = BridgeUploadStop::new().unwrap();
        stop.cancel();
        stop.cancel();
        let closed = AtomicBool::new(false);
        let count = copy_local_stream_to_writer(
            stream,
            &mut Vec::new(),
            &stop,
            &AtomicBool::new(false),
            &closed,
        )
        .unwrap();
        assert_eq!(count, 0);
        assert!(!closed.load(Ordering::Acquire));
        download.write_all(b"final frame").unwrap();
        let mut output = [0; 11];
        client.read_exact(&mut output).unwrap();
        assert_eq!(&output, b"final frame");
    }

    #[cfg(unix)]
    #[test]
    fn bridge_upload_cancel_between_stop_check_and_wait_is_retained() {
        let (_client, stream) = upload_test_streams("cancel-before-poll");
        let stop = BridgeUploadStop::new().unwrap();
        assert!(!stop.is_stopped());
        stop.cancel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            done_tx.send(stop.wake.wait(&stream)).unwrap();
        });
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        worker.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn bridge_upload_drains_input_before_peer_eof() {
        let (mut client, stream) = upload_test_streams("drain");
        let payload = vec![b'x'; 1024 * 1024];
        let expected = payload.clone();
        let worker = thread::spawn(move || {
            let stop = BridgeUploadStop::new().unwrap();
            let mut output = Vec::new();
            let closed = AtomicBool::new(false);
            let count = copy_local_stream_to_writer(
                stream,
                &mut output,
                &stop,
                &AtomicBool::new(false),
                &closed,
            )
            .unwrap();
            assert!(closed.load(Ordering::Acquire));
            assert_eq!(count, output.len() as u64);
            output
        });
        client.write_all(&payload).unwrap();
        drop(client);
        assert_eq!(worker.join().unwrap(), expected);
    }

    #[cfg(unix)]
    #[test]
    fn bridge_socket_is_user_only() {
        use std::os::unix::fs::PermissionsExt;

        let socket = std::env::temp_dir().join(format!(
            "apollo-bridge-permissions-test-{}.sock",
            std::process::id()
        ));
        let remote_apollo = RemoteApollo::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let bridge = SshStdioBridge::start(
            "example".to_string(),
            remote_apollo,
            socket.clone(),
            "default".to_string(),
            None,
            false,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("start bridge listener");

        let mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, BRIDGE_SOCKET_PERMISSION_MODE);

        drop(bridge);
        let _ = std::fs::remove_file(socket);
    }

    #[cfg(windows)]
    #[test]
    fn bridge_stream_delivers_large_frame_before_delayed_reply() {
        use std::sync::mpsc;
        use std::time::{SystemTime, UNIX_EPOCH};

        fn read_exact(stream: &mut crate::ipc::LocalStream, mut buffer: &mut [u8]) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !buffer.is_empty() {
                match crate::ipc::poll_local_stream_read_count(stream, buffer).unwrap() {
                    crate::ipc::LocalStreamReadCount::Data(count) => buffer = &mut buffer[count..],
                    crate::ipc::LocalStreamReadCount::Closed => panic!("bridge closed mid-frame"),
                    crate::ipc::LocalStreamReadCount::Pending => {
                        assert!(Instant::now() < deadline, "bridge frame stalled");
                        thread::sleep(BRIDGE_IO_POLL);
                    }
                }
            }
        }

        fn read_frame(stream: &mut crate::ipc::LocalStream) -> Vec<u8> {
            let mut length = [0; 4];
            read_exact(stream, &mut length);
            let length = usize::try_from(u32::from_le_bytes(length)).expect("frame length fits");
            let mut body = vec![0; length];
            read_exact(stream, &mut body);
            body
        }

        fn write_frame(stream: &mut impl io::Write, body: &[u8]) {
            let length = u32::try_from(body.len()).expect("frame length fits");
            stream
                .write_all(&length.to_le_bytes())
                .expect("write frame length");
            stream.write_all(body).expect("write frame body");
        }

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_nanos();
        let socket = std::env::temp_dir().join(format!(
            "apollo-bridge-large-frame-{}-{nonce}.sock",
            std::process::id()
        ));
        let listener = crate::ipc::bind_private_local_listener(&socket).expect("bind listener");
        let (large_received_tx, large_received_rx) = mpsc::channel();
        let client_socket = socket.clone();
        let client = thread::spawn(move || {
            let mut stream =
                crate::ipc::connect_local_stream(&client_socket).expect("connect client");
            assert_eq!(read_frame(&mut stream), b"welcome");
            assert_eq!(read_frame(&mut stream), vec![b'x'; 16 * 1024]);
            large_received_tx.send(()).expect("signal large frame");
            assert_eq!(read_frame(&mut stream), b"pong");
        });
        let mut server = listener.accept().expect("accept client");
        server.set_nonblocking(true).unwrap();
        let stopped = AtomicBool::new(false);
        let mut frames = Vec::new();
        write_frame(&mut frames, b"welcome");
        write_frame(&mut frames, &vec![b'x'; 16 * 1024]);
        copy_reader_to_local_stream(&mut frames.as_slice(), &mut server, &stopped, &stopped)
            .unwrap();
        large_received_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("client received large frame");
        frames.clear();
        write_frame(&mut frames, b"pong");
        copy_reader_to_local_stream(&mut frames.as_slice(), &mut server, &stopped, &stopped)
            .unwrap();

        client.join().expect("client thread");
        drop(server);
        drop(listener);
        let _ = std::fs::remove_file(socket);
    }

    #[test]
    fn bridge_drop_while_waiting_for_client_is_bounded() {
        let socket = local_forward_socket_path("drop-test", "default");
        let remote_apollo = RemoteApollo::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let bridge = SshStdioBridge::start(
            "example".to_string(),
            remote_apollo,
            socket.clone(),
            "default".to_string(),
            None,
            false,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("start bridge listener");
        let started = Instant::now();

        drop(bridge);

        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(!socket.exists());
    }

    #[cfg(unix)]
    #[test]
    fn managed_ssh_config_includes_user_config_then_fallback() {
        use std::os::unix::fs::PermissionsExt;

        let managed_config = write_managed_ssh_config("example").expect("write managed config");
        let path = managed_config.options.config_path.clone();
        let control_path = managed_config
            .options
            .control_path
            .clone()
            .expect("Unix managed config has a control path");
        let contents = std::fs::read_to_string(&path).expect("read keepalive config");

        // apollo's fallback transport settings are present...
        assert!(
            contents.contains("Host *"),
            "config should add a Host * fallback block: {contents}"
        );
        assert!(
            contents.contains("ServerAliveInterval 15"),
            "config should set the keepalive interval: {contents}"
        );
        assert!(
            contents.contains("ServerAliveCountMax 4"),
            "config should set the keepalive count: {contents}"
        );
        assert!(!contents.contains("ControlMaster"));
        assert!(!contents.contains("ControlPersist"));
        assert!(!contents.contains("ControlPath"));
        // ...and any user config is Included (quoted) BEFORE it so
        // first-value-wins keeps the user's own settings.
        if let Some(home) = std::env::var_os("HOME") {
            let user_config = PathBuf::from(home).join(".ssh").join("config");
            if user_config.is_file() {
                let include = format!(
                    "Include {}",
                    ssh_config_quote(&user_config.to_string_lossy())
                );
                let include_at = contents.find(&include).expect("user config Included");
                let fallback_at = contents.find("Host *").expect("fallback present");
                assert!(
                    include_at < fallback_at,
                    "user config must be Included before apollo's fallback: {contents}"
                );
            }
        }

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, BRIDGE_SOCKET_PERMISSION_MODE,
            "keepalive config must be user-only"
        );
        // The config lives in a private 0700 dir, not a predictable temp path.
        let dir = path.parent().expect("config has a parent dir");
        let dir_mode = std::fs::metadata(dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "ssh config dir must be user-only");
        assert!(
            fits_unix_socket_path(&control_path),
            "control socket path must fit portable Unix socket limits"
        );

        drop(managed_config);
    }

    #[cfg(unix)]
    #[test]
    fn shared_ssh_transport_survives_helper_config_drop() {
        let first = write_managed_ssh_config("example").unwrap();
        let second = write_managed_ssh_config("example").unwrap();
        let socket = first.options.control_path.clone().unwrap();
        assert_eq!(Some(&socket), second.options.control_path.as_ref());
        assert_ne!(socket.parent(), first.options.config_path.parent());
        let config_path = first.options.config_path.clone();
        drop(first);
        assert!(!config_path.exists());
        assert!(socket.parent().unwrap().is_dir());
    }

    #[test]
    fn ssh_authentication_diagnostics_are_narrow() {
        for message in [
            "user@host: Permission denied (publickey).",
            "Permission denied (keyboard-interactive,password).",
            "Permission denied (password).",
            "sign_and_send_pubkey: signing failed for ED25519 from agent: agent refused operation",
        ] {
            assert!(ssh_error_requires_authentication(message), "{message}");
        }
        for message in [
            "Host key verification failed.",
            "REMOTE HOST IDENTIFICATION HAS CHANGED!",
            "Permission denied opening /tmp/file",
            "Connection refused",
            "agent disconnected",
            "Permission denied (publickey). Host key verification failed.",
        ] {
            assert!(!ssh_error_requires_authentication(message), "{message}");
        }
    }

    #[test]
    fn bridge_options_keep_temporary_config_alive_after_helper_drop() {
        let config = write_managed_ssh_config("example").unwrap();
        let path = config.options.config_path.clone();
        let worker_options = config.options.clone();
        drop(config);
        assert!(path.is_file());
        drop(worker_options);
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn authentication_command_uses_shared_transport_without_askpass_or_host_key_relaxation() {
        let config = write_managed_ssh_config("example").unwrap();
        let setup = RemoteSsh::new("example".into(), true, "other-session".into());
        assert_eq!(
            config.options.control_path,
            setup.options().unwrap().control_path
        );
        let authentication = authentication_command_with_config("example", config);
        let command = &authentication.command;
        assert_eq!(command.get_program(), "ssh");
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy())
            .collect::<Vec<_>>();
        for required in [
            "ControlMaster=auto",
            "ControlPersist=600",
            "BatchMode=no",
            "StrictHostKeyChecking=yes",
        ] {
            assert!(args.iter().any(|arg| arg == required), "missing {required}");
        }
        assert_eq!(&args[args.len() - 3..], &["-T", "example", "exit"]);
        let env = command.get_envs().collect::<Vec<_>>();
        assert!(env.iter().any(
            |(key, value)| *key == std::ffi::OsStr::new("SSH_ASKPASS_REQUIRE")
                && *value == Some(std::ffi::OsStr::new("never"))
        ));
        assert!(env
            .iter()
            .any(|(key, value)| *key == std::ffi::OsStr::new("SSH_ASKPASS") && value.is_none()));
    }

    #[test]
    fn authentication_command_rejects_option_injection() {
        assert_eq!(
            ssh_authentication_command("-oProxyCommand=bad")
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn unmanaged_ssh_setup_preserves_plain_transport() {
        let ssh = RemoteSsh::new("example".into(), false, "main".into());
        assert!(ssh.options().is_none());
        assert!(!ssh.command().get_args().any(|arg| arg == "-F"));
    }

    #[test]
    fn ssh_config_quote_wraps_path_with_spaces() {
        assert_eq!(
            ssh_config_quote("/home/a b/.ssh/config"),
            "\"/home/a b/.ssh/config\""
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_managed_ssh_config_uses_keepalives_without_control_socket() {
        let managed_config = write_managed_ssh_config("example").expect("write managed config");
        let config_path = managed_config.options.config_path.clone();
        assert!(managed_config.options.control_path.is_none());
        let contents = std::fs::read_to_string(&config_path).expect("read managed config");
        assert!(contents.contains("ServerAliveInterval 15"));
        assert!(contents.contains("ServerAliveCountMax 4"));
        // Git Bash's MSYS OpenSSH ignores drive-letter `Include` paths, so the
        // user config must be referenced through `~` for aliases to resolve.
        let include_at = contents
            .find("Include \"~/.ssh/config\"")
            .expect("user config Included through home");
        let fallback_at = contents.find("Host *").expect("fallback present");
        assert!(
            include_at < fallback_at,
            "user config must be Included before apollo's fallback: {contents}"
        );

        let ssh = RemoteSsh {
            target: "example".to_string(),
            session_name: crate::session::DEFAULT_SESSION_NAME.into(),
            managed_config: Some(managed_config),
            noninteractive: false,
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let args = ssh
            .command()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            args,
            vec![
                "-C".to_string(),
                "-F".to_string(),
                config_path.to_string_lossy().into_owned(),
                "-T".to_string(),
                "example".to_string(),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_ssh_config_include_uses_forward_slashes() {
        assert_eq!(
            ssh_config_include_path(Path::new(r"C:\Users\A B\.ssh\config")),
            r#""C:/Users/A B/.ssh/config""#
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_ssh_user_config_include_uses_home_shorthand() {
        // MSYS/Git Bash OpenSSH does not resolve `C:/...` in `Include`, so the
        // user config is referenced through `~` regardless of the profile path.
        assert_eq!(
            ssh_user_config_include(Some(Path::new(r"C:\Users\A B\.ssh\config"))),
            Some(r#""~/.ssh/config""#.to_string())
        );
        assert_eq!(
            ssh_user_config_include(None),
            Some(r#""~/.ssh/config""#.to_string())
        );
    }

    #[cfg(unix)]
    #[test]
    fn endpoint_probe_preserves_setup_ssh_options() {
        let managed_config = write_managed_ssh_config("example").expect("write managed config");
        let marker = managed_config
            .options
            .config_path
            .with_file_name("probe-ran");
        fs::write(
            &managed_config.options.config_path,
            format!(
                "Host *\n  ProxyCommand /bin/sh -c {}\n",
                shell_quote(&format!(
                    ": > {}; exit 1",
                    shell_quote(&marker.to_string_lossy())
                ))
            ),
        )
        .expect("write isolated probe config");
        let ssh = RemoteSsh {
            target: "apollo-probe.invalid".into(),
            session_name: "probe-options".into(),
            managed_config: Some(managed_config),
            noninteractive: false,
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let remote = RemoteApollo::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });

        let error = probe_remote_endpoint(&ssh, &remote).expect_err("proxy refuses connection");

        assert!(
            marker.exists(),
            "endpoint probe discarded the authenticated setup's SSH options: {error}"
        );
        fs::remove_file(&marker).unwrap();
        let output = ssh
            .framed_user_shell_output("unused")
            .expect("probe teardown must leave setup commands usable");
        assert!(!output.status.success());
        assert!(
            marker.exists(),
            "setup must still reach SSH after probe teardown"
        );
    }

    #[test]
    fn noninteractive_ssh_stderr_capture_is_bounded() {
        let stderr = vec![b'x'; NONINTERACTIVE_SSH_STDERR_LIMIT + 4096];
        let captured = capture_ssh_stderr(stderr.as_slice()).expect("capture stderr");
        assert_eq!(captured.len(), NONINTERACTIVE_SSH_STDERR_LIMIT);
    }

    #[test]
    fn noninteractive_ssh_command_cannot_prompt_or_accept_unknown_hosts() {
        let ssh = RemoteSsh::new_noninteractive("example".into());
        let args = ssh
            .command()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        for required in [
            "-C",
            "BatchMode=yes",
            "NumberOfPasswordPrompts=0",
            "StrictHostKeyChecking=yes",
            "ConnectTimeout=10",
            "ConnectionAttempts=1",
            "ServerAliveInterval=15",
            "ServerAliveCountMax=4",
        ] {
            assert!(args.iter().any(|arg| arg == required), "missing {required}");
        }
        assert_eq!(args.iter().any(|arg| arg == "-F"), ssh.options().is_some());
    }

    #[test]
    fn remote_setup_approval_requires_input_and_rejects_unrecognized_answers() {
        for default in [false, true] {
            for input in ["", "maybe\n"] {
                assert_eq!(
                    read_remote_confirmation(&mut input.as_bytes(), default)
                        .unwrap_err()
                        .kind(),
                    io::ErrorKind::Interrupted
                );
            }
            assert_eq!(
                read_remote_confirmation(&mut "\n".as_bytes(), default).unwrap(),
                default
            );
            assert!(read_remote_confirmation(&mut "YES\n".as_bytes(), default).unwrap());
            assert!(!read_remote_confirmation(&mut "no\n".as_bytes(), default).unwrap());
        }
    }

    #[test]
    fn saved_machine_compatibility_uses_capabilities_not_release_or_private_protocol() {
        let linux = RemotePlatform {
            os: "linux",
            arch: "x86_64",
        };
        let mut status = RemoteClientStatusJson {
            version: Some("0.1.0".into()),
            protocol: Some(1),
            endpoint_protocol_generation: Some(
                crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION,
            ),
            endpoint_capabilities: vec![
                crate::protocol::endpoint::SURFACE_INTEREST_CAPABILITY.into(),
                crate::protocol::endpoint::PRESENTATION_EFFECTS_FENCE_CAPABILITY.into(),
                crate::protocol::endpoint::HEALTH_CHECK_CAPABILITY.into(),
            ],
            remote_host_bridge: false,
            remote_bridge_idle_timeout: false,
        };
        assert!(status.supports_endpoint_requirement(&linux, true));
        for index in 0..status.endpoint_capabilities.len() {
            let removed = status.endpoint_capabilities.remove(index);
            assert!(!status.supports_endpoint_requirement(&linux, true));
            assert!(status.supports_endpoint_requirement(&linux, false));
            status.endpoint_capabilities.insert(index, removed);
        }
        status.endpoint_protocol_generation = None;
        assert!(!status.supports_endpoint_requirement(&linux, true));
    }

    #[test]
    fn saved_machine_server_commands_are_scoped_to_the_explicit_session() {
        let apollo =
            RemoteApollo::for_platform(RemotePlatform::from_uname("Linux", "x86_64").unwrap());
        for (args, command) in [
            (&["status", "server", "--json"][..], "status server --json"),
            (&["server", "stop"][..], "server stop"),
            (&["remote-client-bridge"][..], "remote-client-bridge"),
        ] {
            assert_eq!(
                apollo.executable.session_command("agents", args),
                format!("{} --session agents {command}", apollo.executable.display())
            );
            assert_eq!(
                apollo
                    .executable
                    .session_command(crate::session::DEFAULT_SESSION_NAME, args),
                format!("{} {command}", apollo.executable.display())
            );
        }
        assert!(apollo
            .executable
            .live_handoff_command("agents", 19, "0.7.9")
            .starts_with(&format!(
                "{} --session agents server live-handoff",
                apollo.executable.display()
            )));
    }

    #[test]
    fn extract_remote_args_removes_space_form() {
        let args = vec![
            "apollo".into(),
            "--remote".into(),
            "dev".into(),
            "--help".into(),
        ];
        let (cleaned, remote) = extract_remote_args(&args).unwrap();
        assert_eq!(cleaned, vec!["apollo", "--help"]);
        let remote = remote.unwrap();
        assert_eq!(remote.target, "dev");
        assert_eq!(remote.keybindings, RemoteKeybindings::Local);
    }

    #[test]
    fn extract_remote_args_removes_equals_form() {
        let args = vec!["apollo".into(), "--remote=user@host".into()];
        let (cleaned, remote) = extract_remote_args(&args).unwrap();
        assert_eq!(cleaned, vec!["apollo"]);
        let remote = remote.unwrap();
        assert_eq!(remote.target, "user@host");
        assert_eq!(remote.keybindings, RemoteKeybindings::Local);
    }

    #[test]
    fn extract_remote_args_accepts_remote_keybindings_server() {
        let args = vec![
            "apollo".into(),
            "--remote".into(),
            "dev".into(),
            "--remote-keybindings=server".into(),
        ];
        let (cleaned, remote) = extract_remote_args(&args).unwrap();
        assert_eq!(cleaned, vec!["apollo"]);
        let remote = remote.unwrap();
        assert_eq!(remote.target, "dev");
        assert_eq!(remote.keybindings, RemoteKeybindings::Server);
    }

    #[test]
    fn extract_remote_args_accepts_remote_keybindings_space_form() {
        let args = vec![
            "apollo".into(),
            "--remote=dev".into(),
            "--remote-keybindings".into(),
            "server".into(),
        ];
        let (cleaned, remote) = extract_remote_args(&args).unwrap();
        assert_eq!(cleaned, vec!["apollo"]);
        assert_eq!(remote.unwrap().keybindings, RemoteKeybindings::Server);
    }

    #[test]
    fn extract_remote_args_accepts_explicit_handoff() {
        let args = vec!["apollo".into(), "--remote=dev".into(), "--handoff".into()];

        let (cleaned, remote) = extract_remote_args(&args).unwrap();

        assert_eq!(cleaned, vec!["apollo"]);
        let remote = remote.unwrap();
        assert_eq!(remote.target, "dev");
        assert!(remote.live_handoff);
    }

    #[test]
    fn extract_remote_args_preserves_child_remote_options_after_separator() {
        let args = vec![
            "apollo".into(),
            "agent".into(),
            "start".into(),
            "repro".into(),
            "--".into(),
            "child".into(),
            "--remote".into(),
            "dev".into(),
            "--remote-keybindings=server".into(),
            "--handoff".into(),
        ];

        let (cleaned, remote) = extract_remote_args(&args).unwrap();

        assert_eq!(cleaned, args);
        assert!(remote.is_none());
    }

    #[test]
    fn extract_remote_args_preserves_handoff_without_remote() {
        let args = vec!["apollo".into(), "update".into(), "--handoff".into()];

        let (cleaned, remote) = extract_remote_args(&args).unwrap();

        assert_eq!(cleaned, args);
        assert!(remote.is_none());
    }

    #[test]
    fn extract_remote_args_rejects_remote_keybindings_without_remote() {
        let args = vec!["apollo".into(), "--remote-keybindings=server".into()];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "--remote-keybindings requires --remote");
    }

    #[test]
    fn extract_remote_args_rejects_duplicate_remote_keybindings() {
        let args = vec![
            "apollo".into(),
            "--remote=dev".into(),
            "--remote-keybindings=local".into(),
            "--remote-keybindings=server".into(),
        ];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "--remote-keybindings can only be specified once");
    }

    #[test]
    fn extract_remote_args_requires_value() {
        let args = vec!["apollo".into(), "--remote".into()];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "missing value for --remote");
    }

    #[test]
    fn extract_remote_args_rejects_empty_value() {
        let args = vec!["apollo".into(), "--remote=".into()];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "missing value for --remote");
    }

    #[test]
    fn extract_remote_args_rejects_duplicate_values() {
        let args = vec![
            "apollo".into(),
            "--remote=dev".into(),
            "--remote=prod".into(),
        ];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "--remote can only be specified once");
    }

    #[test]
    fn extract_remote_args_rejects_option_like_target() {
        let args = vec!["apollo".into(), "--remote".into(), "-oProxyCommand=x".into()];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "--remote target must not start with '-'");
    }

    #[test]
    fn sanitize_path_component_removes_shell_sensitive_chars() {
        assert_eq!(sanitize_path_component("user@host:22"), "user-host-22");
    }

    #[test]
    fn windows_platform_probe_preserves_native_and_unsupported_architectures() {
        for arch in ["AMD64", "x86_64"] {
            assert_eq!(
                parse_windows_platform_probe(&format!("profile noise\r\napollo-windows:{arch}\r\n"))
                    .unwrap(),
                Some(DetectedRemotePlatform {
                    platform: RemotePlatform {
                        os: "windows",
                        arch: "x86_64",
                    },
                    setup_note: None,
                })
            );
        }
        assert_eq!(parse_windows_platform_probe("other output").unwrap(), None);
        assert_eq!(
            parse_windows_platform_probe("apollo-windows:x86").unwrap_err(),
            "unsupported remote platform: Windows X86"
        );
    }

    #[test]
    fn windows_probe_preserves_transport_and_unsupported_unix_failures() {
        let cases = [
            (true, Some(0), false, false, false),
            (true, Some(0), true, false, true),
            (false, Some(255), false, false, false),
            (false, Some(255), false, true, false),
            (false, None, false, true, false),
            (false, Some(1), false, false, false),
            (false, Some(1), false, true, true),
        ];
        for (success, exit_code, windows_uname_hint, noninteractive, expected) in cases {
            assert_eq!(
                should_try_windows_probe(success, exit_code, windows_uname_hint, noninteractive),
                expected,
                "success={success}, exit_code={exit_code:?}, windows_uname_hint={windows_uname_hint}, noninteractive={noninteractive}"
            );
        }

        for (os, expected) in [
            ("MINGW64_NT-10.0-26100", true),
            ("MSYS_NT-10.0", true),
            ("CYGWIN_NT-10.0", true),
            ("FreeBSD", false),
        ] {
            assert_eq!(looks_like_windows_uname(os), expected, "{os}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_bridge_returns_application_exit_while_descendant_is_running() {
        let pid_file = std::env::temp_dir().join(format!(
            "apollo bridge descendant {}-{}.pid",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("current time")
                .as_nanos()
        ));
        let script = format!(
            "$child = Start-Process powershell.exe -ArgumentList '-NoProfile -NonInteractive -Command Start-Sleep -Seconds 30' -NoNewWindow -PassThru; Set-Content -LiteralPath {} -Value $child.Id; exit 23",
            crate::platform::quote_powershell_arg(&pid_file.to_string_lossy())
        );
        let encoded = base64::engine::general_purpose::STANDARD.encode(
            script
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        );
        let command = windows_powershell_streaming_application_command(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded],
        );
        let mut launcher = Command::new("powershell.exe");
        launcher
            .args(["-NoProfile", "-NonInteractive", "-EncodedCommand"])
            .arg(command.split_whitespace().last().unwrap())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::platform::configure_background_command(&mut launcher);
        let mut launcher = launcher.spawn().expect("launch Windows bridge command");
        // A loaded runner may take longer than the exit deadline to start nested
        // PowerShell processes. Only time the bridge exit once the application
        // has spawned its descendant; a launcher waiting for it must still fail.
        let mut deadline = Instant::now() + Duration::from_secs(60);
        let mut ready = false;
        let status = loop {
            let status = launcher.try_wait().expect("poll bridge launcher");
            if !ready && pid_file.is_file() {
                ready = true;
                deadline = Instant::now() + Duration::from_secs(10);
            }
            if status.is_some() || Instant::now() >= deadline {
                break status;
            }
            thread::sleep(Duration::from_millis(20));
        };
        if status.is_none() {
            let mut cleanup = Command::new("taskkill.exe");
            cleanup.args(["/PID", &launcher.id().to_string(), "/T", "/F"]);
            crate::platform::configure_background_command(&mut cleanup);
            let _ = cleanup.output();
            let _ = launcher.kill();
        }
        let _ = launcher.wait();
        // Clean up the launcher before a missing PID can fail the test.
        let descendant = fs::read_to_string(&pid_file);
        let _ = fs::remove_file(pid_file);
        let descendant = descendant.unwrap_or_else(|err| {
            panic!("bridge application did not publish the descendant PID (launcher: {status:?}): {err}")
        });
        let descendant = descendant.trim().parse::<u32>().expect("numeric PID");
        let mut cleanup = Command::new("powershell.exe");
        cleanup
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!("Stop-Process -Id {descendant} -ErrorAction Stop"));
        crate::platform::configure_background_command(&mut cleanup);
        let descendant_was_running = cleanup.status().expect("stop test descendant").success();
        assert!(
            descendant_was_running,
            "descendant must outlive the application"
        );
        assert_eq!(status.and_then(|status| status.code()), Some(23));
    }

    #[test]
    fn machine_metadata_keeps_raw_resolved_paths_not_shell_expressions() {
        let remote = RemoteApollo::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        assert!(remote.machine_metadata().is_none());
        let path = "/home/user's files/$literal/apollo";
        let resolved = remote.with_posix_path(path);
        assert_eq!(resolved.machine_metadata().unwrap().executable, path);
        assert_eq!(resolved.executable.display(), shell_quote(path));
        let remote = RemoteApollo::for_platform(RemotePlatform {
            os: "windows",
            arch: "x86_64",
        });
        assert!(remote.machine_metadata().is_none());
        let path = r"C:\Users\A B\apollo.exe";
        assert_eq!(
            remote
                .with_windows_path(path.into())
                .machine_metadata()
                .unwrap()
                .executable,
            path
        );
    }

    #[test]
    fn cached_windows_api_command_checks_before_starting_the_stream() {
        let path = r"C:\Users\A'B\apollo.exe";
        let command = cached_remote_api_command(
            &crate::client::endpoint::SshMachineMetadata {
                os: "windows".into(),
                executable: path.into(),
            },
            "fleet",
        );
        let encoded = command.split_whitespace().last().unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        let words = bytes
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect::<Vec<_>>();
        let script = String::from_utf16(&words).unwrap();
        assert!(script.contains(&crate::platform::quote_powershell_arg(path)));
        assert!(script.contains(STALE_API_METADATA));
        assert!(
            script.find("remote-api-bridge --check").unwrap()
                < script.find("Start-Process").unwrap()
        );
        assert!(script.contains("$LASTEXITCODE -ne 0"));
        assert!(script.contains("-NoNewWindow -PassThru"));
        assert!(script.contains("--session fleet remote-api-bridge"));
    }

    #[test]
    fn cached_posix_api_command_survives_a_double_quoting_login_shell() {
        // OpenSSH for Windows wraps the SSH command argument in double quotes
        // and runs it through the login shell, expanding `$`, backticks, and `"`
        // before `/bin/sh` sees the script. Even the discovered executable path
        // can contain those characters, so the whole script travels base64
        // encoded and the command argument itself must stay free of them.
        for executable in [
            "/opt/apollo",
            "/home/a b/apollo",
            "/home/o'brien/apollo",
            "/opt/apollo-$build/apollo",
            "/opt/apollo`id`/apollo",
            "/opt/apollo\"quote/apollo",
        ] {
            let command = cached_remote_api_command(
                &crate::client::endpoint::SshMachineMetadata {
                    os: "linux".into(),
                    executable: executable.into(),
                },
                "fleet",
            );
            assert!(command.starts_with("/bin/sh -c "), "{command}");
            assert!(command.contains("exec 3<&0; "), "{command}");
            assert!(command.ends_with("| /bin/sh -s'"), "{command}");
            for banned in ['$', '`', '"'] {
                assert!(!command.contains(banned), "{banned} in {command}");
            }
            let encoded = command
                .split_whitespace()
                .nth(5)
                .expect("base64-encoded script");
            let script = String::from_utf8(
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .expect("valid base64 script"),
            )
            .expect("UTF-8 script");
            assert!(script.contains(&shell_quote(executable)), "{script}");
            assert!(script.contains("apollo-api-bridge-v1"), "{script}");
            assert!(script.contains(STALE_API_METADATA), "{script}");
            assert!(script.contains("remote-api-bridge <&3"), "{script}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn cached_posix_api_command_forwards_payload_and_exit_status() {
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt as _;

        let directory =
            std::env::temp_dir().join(format!("apollo-posix-bridge-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let executable = directory.join("apollo");
        fs::write(
            &executable,
            "#!/bin/sh\n\
             if [ \"$1\" = \"--session\" ] && [ \"$3\" = \"remote-api-bridge\" ]; then\n\
             \x20 if [ \"$4\" = \"--check\" ]; then printf 'apollo-api-bridge-v1\\n'; exit 0; fi\n\
             \x20 cat\n\
             \x20 exit 23\n\
             fi\n\
             exit 1\n",
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();

        let run = |command: &str, payload: Option<&[u8]>| {
            let mut child = Command::new("/bin/sh")
                .arg("-c")
                .arg(command)
                .stdin(if payload.is_some() {
                    Stdio::piped()
                } else {
                    Stdio::null()
                })
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            if let Some(bytes) = payload {
                child.stdin.take().unwrap().write_all(bytes).unwrap();
            }
            child.wait_with_output().unwrap()
        };

        let metadata = || crate::client::endpoint::SshMachineMetadata {
            os: "linux".into(),
            executable: executable.display().to_string(),
        };
        let output = run(
            &cached_remote_api_command(&metadata(), "fleet"),
            Some(b"API-PAYLOAD"),
        );
        assert_eq!(output.status.code(), Some(23), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains(REMOTE_OUTPUT_READY_MARKER), "{stdout}");
        assert!(stdout.contains("API-PAYLOAD"), "{stdout}");

        fs::remove_file(&executable).unwrap();
        let output = run(&cached_remote_api_command(&metadata(), "fleet"), None);
        assert_eq!(output.status.code(), Some(78), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(STALE_API_METADATA),
            "{output:?}"
        );
        let _ = fs::remove_dir_all(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn posix_remote_output_command_supports_tcsh() {
        let output = match Command::new("tcsh")
            .args(["-f", "-c"])
            .arg(posix_remote_output_command("echo probe-ok"))
            .output()
        {
            Ok(output) => output,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => panic!("failed to run tcsh: {error}"),
        };
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(
            output.stdout,
            format!("\n{REMOTE_OUTPUT_READY_MARKER}\nprobe-ok\n").as_bytes()
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_platform_probe_distinguishes_native_and_posix_login_shells() {
        use std::os::windows::process::CommandExt;

        let probe = format!("{} 2>&1", windows_platform_probe_command(true));
        let mut powershell = Command::new("powershell.exe");
        powershell.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &probe,
        ]);
        let mut cmd = Command::new("cmd.exe");
        cmd.args(["/d", "/s", "/c"]).raw_arg(format!("\"{probe}\""));
        for mut command in [powershell, cmd] {
            crate::platform::configure_background_command(&mut command);
            let output = normalize_remote_output(command.output().unwrap()).unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(output.stderr.is_empty(), "{output:?}");
            assert!(
                parse_windows_platform_probe(&String::from_utf8_lossy(&output.stdout))
                    .unwrap()
                    .is_some(),
                "{output:?}"
            );
        }

        // Git's real POSIX shell launches the same Windows PowerShell executable
        // from a Windows directory, reproducing WSL's mounted-drive ambiguity.
        let git = Command::new("git").arg("--exec-path").output().unwrap();
        assert!(git.status.success(), "{git:?}");
        let exec_path = String::from_utf8(git.stdout).unwrap();
        let shell = Path::new(exec_path.trim())
            .ancestors()
            .nth(3)
            .unwrap()
            .join("usr/bin/sh.exe");
        for env in ["", "Windows_NT", "$env"] {
            let mut command = Command::new(&shell);
            command.args(["-c", &probe]).env("env", env);
            crate::platform::configure_background_command(&mut command);
            let output = command.output().unwrap();
            assert_eq!(output.status.code(), Some(1), "{env}: {output:?}");
            assert!(output.stderr.is_empty(), "{env}: {output:?}");
            assert!(
                !String::from_utf8_lossy(&output.stdout).contains("apollo-windows:"),
                "{env}: {output:?}"
            );
        }
    }

    #[test]
    fn windows_remote_commands_suppress_powershell_progress_records() {
        // PowerShell serializes progress records (such as module auto-loading's
        // "Preparing modules for first use.") to the stderr CLIXML stream when
        // stderr is redirected under `-EncodedCommand`. Apollo forwards that
        // stderr, so the shared preamble must silence progress.
        let script = decode_windows_command(&windows_powershell_script_command("exit 0"));
        let preference = "$ProgressPreference = 'SilentlyContinue'; ";
        assert!(script.contains(preference), "{script}");
        assert!(
            script.find(preference).unwrap() < script.find("exit 0").unwrap(),
            "{script}"
        );
    }

    #[test]
    fn windows_candidate_discovery_prefers_path_then_active_release() {
        let remote_apollo = RemoteApollo::for_platform(RemotePlatform {
            os: "windows",
            arch: "x86_64",
        });
        let path = r"C:\stale\apollo.exe";
        let active = r"C:\Users\test\.apollo\packages\standalone\releases\current\apollo.exe";
        let stdout = format!(
            "{WINDOWS_REMOTE_PATH_MARKER}{}\nnoise\n{WINDOWS_REMOTE_PATH_MARKER}{}\n{WINDOWS_REMOTE_PATH_MARKER}{}\n",
            base64::engine::general_purpose::STANDARD.encode(path),
            base64::engine::general_purpose::STANDARD.encode(active),
            base64::engine::general_purpose::STANDARD.encode(active),
        );
        let candidates = windows_remote_binary_candidates(&remote_apollo, &stdout);
        assert_eq!(candidates.len(), 2);
        assert_eq!(
            candidates[0].executable,
            RemoteExecutable::WindowsPath(path.to_string())
        );
        assert_eq!(
            candidates[1].executable,
            RemoteExecutable::WindowsPath(active.to_string())
        );

        let command = decode_windows_command(&windows_remote_binary_candidate_command());
        assert!(command.contains("Get-Command apollo.exe"));
        assert!(command.contains("$activeJunction.Target"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_process_candidates_require_a_verified_current_user_owner() {
        // Supply ownership results without needing another Windows account.
        // Execute the real discovery script, including its path validation.
        let fixture = r#"
function Get-Command {}
function Get-Item {}
function Get-CimInstance {
    $sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    [pscustomobject]@{ ExecutablePath=$env:APOLLO_TEST_EXE; OwnerSid=$sid; OwnerResult=0 }
    [pscustomobject]@{ ExecutablePath="$env:SystemRoot\System32\cmd.exe"; OwnerSid='S-1-0-0'; OwnerResult=0 }
    [pscustomobject]@{ ExecutablePath="$PSHOME\powershell.exe"; OwnerSid=$sid; OwnerResult=2 }
}
function Invoke-CimMethod {
    param($InputObject)
    [pscustomobject]@{ ReturnValue=$InputObject.OwnerResult; Sid=$InputObject.OwnerSid }
}
function Get-Process {
    Get-CimInstance | ForEach-Object { [pscustomobject]@{ Path=$_.ExecutablePath } }
}
"#;
        let executable = std::env::current_exe().unwrap();
        let script = format!(
            "{fixture}\n{}",
            decode_windows_command(&windows_remote_binary_candidate_command())
        );
        let encoded = windows_powershell_script_command(&script);
        let mut command = Command::new("powershell.exe");
        command
            .args(["-NoProfile", "-NonInteractive", "-EncodedCommand"])
            .arg(encoded.split_whitespace().last().unwrap())
            .env("APOLLO_TEST_EXE", &executable);
        crate::platform::configure_background_command(&mut command);
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let paths = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix(WINDOWS_REMOTE_PATH_MARKER))
            .map(|path| decode_windows_remote_path(path).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(paths, [executable.to_string_lossy().into_owned()]);
    }

    #[test]
    fn remote_output_framing_discards_any_banner_and_preserves_binary() {
        let payload = [0, 1, 2, 0xff, b'\n'];
        let mut input = vec![b'x'; 4 * 1024 * 1024];
        input.extend_from_slice(b"\r\napollo-remote-output-ready:1\r\n");
        input.extend_from_slice(&payload);
        let mut reader = io::BufReader::with_capacity(17, io::Cursor::new(input));

        discard_remote_output_preamble(&mut reader).unwrap();
        let mut output = Vec::new();
        io::Read::read_to_end(&mut reader, &mut output).unwrap();
        assert_eq!(output, payload);

        let mut missing = b"profile output without marker".to_vec();
        assert!(normalize_remote_stdout(&mut missing, true).is_err());
        normalize_remote_stdout(&mut missing, false).unwrap();
        assert_eq!(missing, b"profile output without marker");

        let mut platform = b"profile output\napollo-remote-output-ready:1\nLinux\nx86_64\n".to_vec();
        normalize_remote_stdout(&mut platform, true).unwrap();
        let platform = String::from_utf8(platform).unwrap();
        let mut lines = platform.lines();
        assert_eq!(
            RemotePlatform::from_uname(lines.next().unwrap(), lines.next().unwrap()),
            Some(RemotePlatform {
                os: "linux",
                arch: "x86_64"
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn reattach_command_includes_remote_and_session() {
        assert_eq!(
            reattach_command(
                "target/release/apollo",
                "user@host",
                "work",
                RemoteKeybindings::Local,
                false,
            ),
            "target/release/apollo --remote user@host --session work"
        );
        assert_eq!(
            reattach_command(
                "apollo",
                "host name",
                crate::session::DEFAULT_SESSION_NAME,
                RemoteKeybindings::Local,
                false,
            ),
            "apollo --remote 'host name'"
        );
        assert_eq!(
            reattach_command(
                "apollo",
                "host",
                crate::session::DEFAULT_SESSION_NAME,
                RemoteKeybindings::Server,
                false,
            ),
            "apollo --remote host --remote-keybindings server"
        );
        assert_eq!(
            reattach_command(
                "apollo",
                "host",
                crate::session::DEFAULT_SESSION_NAME,
                RemoteKeybindings::Local,
                true,
            ),
            "apollo --remote host --handoff"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_reattach_command_uses_current_executable() {
        let executable = std::env::current_exe().expect("current test executable");
        assert_eq!(
            reattach_command(
                r"C:\Program Files\Apollo\apollo.exe",
                "host'name",
                "work'name",
                RemoteKeybindings::Local,
                false,
            ),
            format!(
                "& '{}' --remote 'host''name' --session 'work''name'",
                executable.display().to_string().replace('\'', "''")
            )
        );
    }

    #[test]
    fn remote_api_bridge_always_selects_the_saved_session() {
        let remote_apollo = RemoteApollo::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        for session in ["default", "agents"] {
            assert_eq!(
                remote_api_bridge_command(&remote_apollo, session, false),
                posix_remote_output_command(&format!(
                    "exec \"$HOME/.local/bin/apollo\" --session {session} remote-api-bridge"
                ))
            );
        }
    }

    #[test]
    fn remote_bridge_idle_timeout_requires_explicit_support_and_opt_in() {
        let legacy = parse_client_status_json(r#"{"endpoint_protocol_generation":1}"#).unwrap();
        assert!(!legacy.remote_bridge_idle_timeout);
        let current = parse_client_status_json(
            r#"{"endpoint_protocol_generation":1,"remote_bridge_idle_timeout":true}"#,
        )
        .unwrap();
        assert!(current.remote_bridge_idle_timeout);
        let remote = RemoteApollo::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        assert!(remote
            .executable
            .bridge_command_with_idle_timeout("agents", true)
            .ends_with(" --session agents remote-client-bridge --idle-timeout-v1"));
    }

    #[test]
    fn remote_bridge_command_uses_installed_binary() {
        let remote_apollo = RemoteApollo::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        assert_eq!(
            remote_apollo
                .executable
                .bridge_command(crate::session::DEFAULT_SESSION_NAME),
            "printf '\\n%s\\n' 'apollo-remote-output-ready:1'\nexec \"$HOME/.local/bin/apollo\" remote-client-bridge"
        );
        assert_eq!(
            remote_apollo.executable.saved_bridge_command("agents"),
            "exec \"$HOME/.local/bin/apollo\" --session agents remote-client-bridge </dev/null"
        );
    }

    #[test]
    fn remote_path_discovery_uses_path_binary() {
        let remote_apollo = RemoteApollo::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let remote_apollo = remote_apollo_from_path_discovery(&remote_apollo, "/usr/bin/apollo\n")
            .expect("path binary");

        assert_eq!(
            remote_apollo
                .executable
                .bridge_command(crate::session::DEFAULT_SESSION_NAME),
            "printf '\\n%s\\n' 'apollo-remote-output-ready:1'\nexec /usr/bin/apollo remote-client-bridge"
        );
    }

    #[test]
    fn remote_path_discovery_quotes_discovered_binary() {
        let remote_apollo = RemoteApollo::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let remote_apollo =
            remote_apollo_from_path_discovery(&remote_apollo, "/opt/apollo bin/apollo\n")
                .expect("path binary");

        assert_eq!(
            remote_apollo
                .executable
                .bridge_command(crate::session::DEFAULT_SESSION_NAME),
            "printf '\\n%s\\n' 'apollo-remote-output-ready:1'\nexec '/opt/apollo bin/apollo' remote-client-bridge"
        );
    }

    #[test]
    fn remote_path_discovery_reads_multiple_absolute_paths() {
        let remote_apollo = RemoteApollo::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let candidates = remote_apollos_from_path_discovery(
            &remote_apollo,
            "/usr/bin/apollo\nbin/apollo\n /opt/apollo bin/apollo\n",
        );

        assert_eq!(candidates.len(), 2);
        assert_eq!(
            candidates[0].executable,
            RemoteExecutable::PosixShellPath("/usr/bin/apollo".to_string())
        );
        assert_eq!(
            candidates[1].executable,
            RemoteExecutable::PosixShellPath("'/opt/apollo bin/apollo'".to_string())
        );
    }

    #[test]
    fn remote_path_discovery_ignores_mise_shims() {
        let remote_apollo = RemoteApollo::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let candidates = remote_apollos_from_path_discovery(
            &remote_apollo,
            "/home/can/.local/share/mise/shims/apollo\n/home/can/.local/share/mise/installs/apollo/0.7.1/bin/apollo\n",
        );

        assert_eq!(candidates.len(), 1);
        assert_eq!(
            candidates[0].executable,
            RemoteExecutable::PosixShellPath(
                "/home/can/.local/share/mise/installs/apollo/0.7.1/bin/apollo".to_string()
            )
        );
    }

    #[test]
    fn known_remote_binary_candidate_script_includes_mise_and_nix_paths() {
        let script = known_remote_binary_candidate_script(&RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });

        assert!(script.contains("emit \"$home/.local/bin/apollo\""));
        assert!(!script.contains("mise/shims/apollo"));
        assert!(script.contains(&format!("version={}", shell_quote(&current_version()))));
        assert!(
            script.contains("emit \"$home/.local/share/mise/installs/apollo/$version/bin/apollo\"")
        );
        assert!(script.contains("emit \"$home/.local/share/mise/installs/apollo/$version/apollo\""));
        assert!(script.contains(
            "emit \"$home/.local/share/mise/installs/github-ogulcancelik-apollo/$version/apollo\""
        ));
        assert!(script.contains("emit \"$home/.nix-profile/bin/apollo\""));
        assert!(script.contains("emit \"/etc/profiles/per-user/$user/bin/apollo\""));
        assert!(script.contains("emit \"/run/current-system/sw/bin/apollo\""));
        assert!(script.contains("emit \"/home/linuxbrew/.linuxbrew/bin/apollo\""));
        assert!(!script.contains("emit \"/opt/homebrew/bin/apollo\""));
    }

    #[test]
    fn known_remote_binary_candidate_script_includes_macos_homebrew_paths() {
        let script = known_remote_binary_candidate_script(&RemotePlatform {
            os: "macos",
            arch: "aarch64",
        });

        assert!(script.contains("emit \"/opt/homebrew/bin/apollo\""));
        assert!(script.contains("emit \"/usr/local/bin/apollo\""));
        assert!(!script.contains("emit \"/home/linuxbrew/.linuxbrew/bin/apollo\""));
    }

    #[test]
    fn remote_path_discovery_quotes_single_quotes_in_discovered_binary() {
        let remote_apollo = RemoteApollo::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let remote_apollo =
            remote_apollo_from_path_discovery(&remote_apollo, "/opt/apollo's/bin/apollo\n")
                .expect("path binary");

        assert_eq!(
            remote_apollo
                .executable
                .bridge_command(crate::session::DEFAULT_SESSION_NAME),
            "printf '\\n%s\\n' 'apollo-remote-output-ready:1'\nexec '/opt/apollo'\\''s/bin/apollo' remote-client-bridge"
        );
    }

    #[test]
    fn remote_path_discovery_ignores_relative_paths() {
        let remote_apollo = RemoteApollo::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let remote_apollo = remote_apollo_from_path_discovery(&remote_apollo, "bin/apollo\n");

        assert!(remote_apollo.is_none());
    }

    #[test]
    fn remote_path_discovery_ignores_empty_output() {
        let remote_apollo = RemoteApollo::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let remote_apollo = remote_apollo_from_path_discovery(&remote_apollo, "\n");

        assert!(remote_apollo.is_none());
    }

    #[test]
    fn parse_client_status_json_reads_last_json_record() {
        let status = parse_client_status_json(
            "wrapper output\n{\"version\":\"0.8.0\",\"protocol\":20,\"endpoint_protocol_generation\":1,\"endpoint_capabilities\":[\"surface_interest\",\"health_check\"]}\n{\"wrapper\":true}\n",
        )
        .unwrap();
        assert_eq!(status.version.as_deref(), Some("0.8.0"));
        assert_eq!(status.protocol, Some(20));
        assert_eq!(status.endpoint_protocol_generation, Some(1));
        assert_eq!(
            status.endpoint_capabilities,
            vec!["surface_interest", "health_check"]
        );
        assert!(
            parse_client_status_json(r#"{"endpoint_protocol_generation":"unknown"}"#).is_none()
        );
    }

    #[test]
    fn parse_remote_server_status_json_reads_running_server() {
        assert_eq!(
            parse_remote_server_status_json(
                r#"{"status":"running","running":true,"version":"0.6.0","protocol":8,"capabilities":{"live_handoff":true,"detached_server_daemon":true,"endpoint_protocol_generation":1,"surface_interest":true,"health_check":true}}"#
            )
            .unwrap(),
            RemoteServerStatus::Running {
                version: Some("0.6.0".into()),
                endpoint_protocol_generation: Some(1),
                surface_interest: true,
                health_check: true,
                live_handoff: true,
                detached_server_daemon: true
            }
        );
    }

    #[test]
    fn parse_remote_server_status_json_treats_missing_capability_as_old_server() {
        assert_eq!(
            parse_remote_server_status_json(
                r#"{"status":"running","running":true,"version":"0.6.0","protocol":8}"#
            )
            .unwrap(),
            RemoteServerStatus::Running {
                version: Some("0.6.0".into()),
                endpoint_protocol_generation: None,
                surface_interest: false,
                health_check: false,
                live_handoff: false,
                detached_server_daemon: false
            }
        );
    }

    #[test]
    fn parse_remote_server_status_json_reads_stopped_server() {
        assert_eq!(
            parse_remote_server_status_json(
                r#"{"status":"not_running","running":false,"version":null,"protocol":null}"#
            )
            .unwrap(),
            RemoteServerStatus::NotRunning
        );
    }

    fn elf_header(class: u8, machine: u16) -> Vec<u8> {
        let mut bytes = vec![0_u8; 64];
        bytes[..4].copy_from_slice(b"\x7fELF");
        bytes[4] = class;
        bytes[5] = 1; // little endian
        bytes[18..20].copy_from_slice(&machine.to_le_bytes());
        bytes
    }

    fn macho_header(magic: [u8; 4], cputype: u32) -> Vec<u8> {
        let mut bytes = magic.to_vec();
        bytes.extend_from_slice(&cputype.to_le_bytes());
        bytes.resize(64, 0);
        bytes
    }

    fn fat_header(fat64: bool, cputypes: &[u32]) -> Vec<u8> {
        let mut bytes = if fat64 {
            vec![0xca, 0xfe, 0xba, 0xbf]
        } else {
            vec![0xca, 0xfe, 0xba, 0xbe]
        };
        bytes.extend_from_slice(&(cputypes.len() as u32).to_be_bytes());
        for cputype in cputypes {
            bytes.extend_from_slice(&cputype.to_be_bytes());
            bytes.resize(bytes.len() + if fat64 { 28 } else { 16 }, 0);
        }
        bytes
    }

    fn pe_header(machine: u16) -> Vec<u8> {
        let mut bytes = vec![0_u8; 0x100];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&0x80_u32.to_le_bytes());
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        bytes[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        bytes
    }

    const MACHO64: [u8; 4] = [0xcf, 0xfa, 0xed, 0xfe];
    const CPU_X86_64: u32 = 0x0100_0007;
    const CPU_ARM64: u32 = 0x0100_000c;

    /// The header must be native for the remote's OS and arch, not just a
    /// known format: an x86_64 apollo (Rosetta) never seeds an arm64 remote.
    #[test]
    fn native_header_matches_the_remote_platform() {
        let platform = |os, arch| RemotePlatform { os, arch };
        let linux_x64 = platform("linux", "x86_64");
        let linux_arm = platform("linux", "aarch64");
        let mac_x64 = platform("macos", "x86_64");
        let mac_arm = platform("macos", "aarch64");
        let win_x64 = platform("windows", "x86_64");
        let win_arm = platform("windows", "aarch64");
        let all = [
            &linux_x64, &linux_arm, &mac_x64, &mac_arm, &win_x64, &win_arm,
        ];
        let table: Vec<(&str, Vec<u8>, Vec<&RemotePlatform>)> = vec![
            ("elf64 x86_64", elf_header(2, 62), vec![&linux_x64]),
            ("elf64 aarch64", elf_header(2, 183), vec![&linux_arm]),
            ("elf32 i386", elf_header(1, 3), vec![]),
            ("elf32 claiming x86_64", elf_header(1, 62), vec![]),
            (
                "mach-o arm64",
                macho_header(MACHO64, CPU_ARM64),
                vec![&mac_arm],
            ),
            (
                "mach-o x86_64",
                macho_header(MACHO64, CPU_X86_64),
                vec![&mac_x64],
            ),
            (
                "mach-o 32-bit",
                macho_header([0xce, 0xfa, 0xed, 0xfe], 7),
                vec![],
            ),
            (
                "fat x86_64 only",
                fat_header(false, &[CPU_X86_64]),
                vec![&mac_x64],
            ),
            (
                "fat universal",
                fat_header(false, &[CPU_X86_64, CPU_ARM64]),
                vec![&mac_x64, &mac_arm],
            ),
            (
                "fat64 arm64",
                fat_header(true, &[CPU_ARM64]),
                vec![&mac_arm],
            ),
            ("fat empty", fat_header(false, &[]), vec![]),
            ("pe x86_64", pe_header(0x8664), vec![&win_x64]),
            ("pe arm64", pe_header(0xaa64), vec![&win_arm]),
            ("pe i386", pe_header(0x014c), vec![]),
            ("script", b"#!/bin/sh\necho apollo\n".to_vec(), vec![]),
            ("truncated", b"\x7fELF".to_vec(), vec![]),
        ];
        for (name, header, accepted) in &table {
            for target in all {
                assert_eq!(
                    native_header_matches(header, target),
                    accepted.contains(&target),
                    "{name} for {} {}",
                    target.os,
                    target.arch
                );
            }
        }
    }

    /// apollo never asks a remote to replace its server: a required update is
    /// an error that names apollo on that host, and an optional restart is
    /// skipped. Stock keeps its replacement flow.
    #[test]
    fn apollo_never_replaces_a_remote_server() {
        let reasons = [
            RemoteServerRestartReason::EndpointProtocol,
            RemoteServerRestartReason::SurfaceInterest,
            RemoteServerRestartReason::HealthCheck,
            RemoteServerRestartReason::DaemonDetach,
        ];
        for reason in reasons {
            assert_eq!(
                remote_server_replacement(false, "dev", Some("0.8.2"), reason).unwrap(),
                Some(reason)
            );
        }
        for reason in &reasons[..3] {
            let err = remote_server_replacement(true, "dev", Some("0.8.2"), *reason).unwrap_err();
            assert_eq!(
                err.to_string(),
                "the remote apollo server on dev is a different version (v0.8.2); update it with apollo on that host"
            );
        }
        assert_eq!(
            remote_server_replacement(
                true,
                "dev",
                Some("0.9.5"),
                RemoteServerRestartReason::DaemonDetach
            )
            .unwrap(),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_local_forward_endpoint_uses_private_state_dir() {
        let path = local_forward_socket_path("user@example.com", "work");
        assert!(path.starts_with(crate::platform::remote_private_temp_base()));
        assert!(path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("apollo-r-")));
    }

    #[cfg(unix)]
    fn remote_env_lock() -> &'static std::sync::Mutex<()> {
        static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
        LOCK.get_or_init(|| std::sync::Mutex::new(()))
    }

    /// ensure_remote_server_ready against a fake ssh: an old remote server
    /// that needs an update. apollo refuses with the apollo-on-that-host
    /// message and sends no stop or handoff; stock apollo stops it.
    #[cfg(unix)]
    #[test]
    fn remote_server_that_needs_an_update_is_never_replaced_by_apollo() {
        use std::os::unix::fs::PermissionsExt;
        let _guard = remote_env_lock().lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("apollo-fake-ssh-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let log = root.join("commands.log");
        let ssh = root.join("ssh");
        fs::write(
            &ssh,
            format!(
                r#"#!/bin/sh
script=$(/bin/cat)
printf '%s
---
' "$script" >> '{log}'
printf '
%s
' '{REMOTE_OUTPUT_READY_MARKER}'
case "$script" in
    *"server stop"*) : > '{log}.stopped' ;;
    *"status server --json"*)
        if [ -e '{log}.stopped' ]; then
            echo '{{"status":"not_running","running":false,"version":null,"protocol":null}}'
        else
            echo '{{"status":"running","running":true,"version":"0.8.2","protocol":22,"capabilities":{{"live_handoff":true,"detached_server_daemon":true}}}}'
        fi ;;
esac
exit 0
"#,
                log = log.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
        let old_path = std::env::var_os("PATH");
        std::env::set_var("PATH", &root);

        let remote_ssh = RemoteSsh::new("fake-host".into(), false, "default".into());
        let remote_apollo = RemoteApollo::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let result = ensure_remote_server_ready(&remote_ssh, &remote_apollo, true, true, false);

        match old_path {
            Some(path) => std::env::set_var("PATH", path),
            None => std::env::remove_var("PATH"),
        }
        let commands = fs::read_to_string(&log).unwrap_or_default();
        let _ = fs::remove_dir_all(&root);

        if crate::brand::IS_APOLLO {
            assert_eq!(
                result.unwrap_err().to_string(),
                "the remote apollo server on fake-host is a different version (v0.8.2); update it with apollo on that host"
            );
            assert!(!commands.contains("server stop"), "{commands}");
            assert!(!commands.contains("live-handoff"), "{commands}");
            assert!(!commands.contains("status client"), "{commands}");
        } else {
            result.expect("stock stops the old server");
            assert!(commands.contains("server stop"), "{commands}");
        }
    }

    #[cfg(unix)]
    fn socket_path_byte_len(path: &Path) -> usize {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().len()
    }

    #[cfg(unix)]
    #[test]
    fn local_forward_socket_path_uses_readable_name_when_it_fits() {
        let _guard = remote_env_lock().lock().unwrap();
        // Short target + session leave plenty of room — keep the human-
        // readable form so the socket path stays grep-friendly.
        let path = local_forward_socket_path("dev", "default");
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        assert!(
            filename.starts_with("apollo-remote-"),
            "expected readable name, got {filename}"
        );
        assert!(filename.contains("-dev-default."), "got {filename}");
        assert!(
            fits_unix_socket_path(&path),
            "socket path too long: {} ({} bytes)",
            path.display(),
            socket_path_byte_len(&path)
        );
    }

    #[cfg(unix)]
    #[test]
    fn local_forward_socket_path_fits_in_sun_path() {
        let _guard = remote_env_lock().lock().unwrap();
        // Worst case for the readable form: macOS-style 49-char TMPDIR +
        // max-length sanitized components. Should fall back to the hashed
        // short name, which fits under TMPDIR.
        let target = "longish-host.example.com";
        let session = "a-fairly-long-session-name-here";
        let path = local_forward_socket_path(target, session);
        assert!(
            fits_unix_socket_path(&path),
            "socket path too long for sun_path: {} ({} bytes)",
            path.display(),
            socket_path_byte_len(&path)
        );
    }

    #[cfg(unix)]
    #[test]
    fn local_forward_socket_path_falls_back_to_tmp_when_dir_is_long() {
        let _guard = remote_env_lock().lock().unwrap();
        // Force a TMPDIR long enough that even the hashed short name cannot
        // fit inside it. The fallback should drop to /tmp.
        let prior = std::env::var_os("TMPDIR");
        let long_dir = std::env::temp_dir().join("a".repeat(80));
        let _ = fs::create_dir_all(&long_dir);
        std::env::set_var("TMPDIR", &long_dir);

        let path = local_forward_socket_path("longish-host.example.com", "default");
        let fits = fits_unix_socket_path(&path);
        let parent = path.parent().map(Path::to_path_buf);
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();

        match prior {
            Some(v) => std::env::set_var("TMPDIR", v),
            None => std::env::remove_var("TMPDIR"),
        }
        let _ = fs::remove_dir_all(&long_dir);

        assert!(fits, "fallback path still overflows: {}", path.display());
        assert_eq!(parent.as_deref(), Some(Path::new("/tmp")));
        assert!(
            filename.starts_with("apollo-r-"),
            "expected hashed fallback, got {filename}"
        );
    }

}
