//! Machines a person may want to add: the hosts their SSH files already name,
//! and what they type or paste. Reads only; Apollo never writes SSH files.

use crate::start_program::StartProgram as _;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// Larger files are ignored whole, so a cut line is never read as a host.
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_HOSTS: usize = 500;
const MAX_FILES: usize = 64;
const MAX_TARGET_BYTES: usize = 1024;

/// Sites that accept SSH but give no shell to run agents in.
const CODE_HOSTS: &[&str] = &[
    "github.com",
    "ssh.github.com",
    "gitlab.com",
    "altssh.gitlab.com",
    "bitbucket.org",
    "altssh.bitbucket.org",
    "codeberg.org",
    "git.sr.ht",
    "ssh.dev.azure.com",
    "vs-ssh.visualstudio.com",
];

const BAD_NAME: &str = "Not a valid SSH address";
const BAD_PORT: &str = "The port must be a number from 1 to 65535";
const USE_CONFIG: &str = "Put other ssh options in ~/.ssh/config";

/// What the text in the command palette says about a machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TypedMachine {
    /// Ordinary search text.
    None,
    Target(String),
    Refused(&'static str),
}

pub(crate) fn typed_machine(text: &str) -> TypedMachine {
    let text = text.trim();
    let command = text.strip_prefix("$ ").unwrap_or(text).trim_start();
    let parsed = if let Some(arguments) = command.strip_prefix("ssh ") {
        parse_command(arguments)
    } else if text.starts_with("ssh://") || text.contains('@') {
        if text.starts_with('@') || text.ends_with('@') {
            return TypedMachine::None;
        }
        Address::parse(text).and_then(|address| address.target())
    } else {
        // `devbox:2222`, but not `12:30`.
        match text.rsplit_once(':') {
            Some((host, port))
                if host.contains(|ch: char| ch.is_ascii_alphabetic())
                    && valid_host(host)
                    && !host.contains(':')
                    && parse_port(port).is_ok() =>
            {
                Address::parse(text).and_then(|address| address.target())
            }
            _ => return TypedMachine::None,
        }
    };
    match parsed {
        Ok(target) if target.len() > MAX_TARGET_BYTES => TypedMachine::Refused(BAD_NAME),
        Ok(target) => TypedMachine::Target(target),
        Err(reason) => TypedMachine::Refused(reason),
    }
}

/// Reads `[-p port] [-l user] target` in any order, as `ssh` does.
fn parse_command(arguments: &str) -> Result<String, &'static str> {
    let mut words = arguments.split_whitespace();
    let (mut port, mut user, mut address) = (None, None, None);
    while let Some(word) = words.next() {
        let option = |flag: &str| word.strip_prefix(flag);
        if let Some(value) = option("-p") {
            let value = if value.is_empty() {
                words.next().ok_or(BAD_PORT)?
            } else {
                value
            };
            if port.replace(parse_port(value)?).is_some() {
                return Err("The command has two ports");
            }
        } else if let Some(value) = option("-l") {
            let value = if value.is_empty() {
                words.next().ok_or(BAD_NAME)?
            } else {
                value
            };
            if user.replace(value.to_owned()).is_some() {
                return Err("The command has two users");
            }
        } else if word.starts_with('-') {
            return Err(USE_CONFIG);
        } else if address.is_some() {
            return Err("Paste only the address, without a remote command");
        } else {
            address = Some(Address::parse(word)?);
        }
    }
    let mut address = address.ok_or("Add the machine's address after the options")?;
    if port.is_some() {
        if address.port.is_some() {
            return Err("The command has two ports");
        }
        address.port = port;
    }
    if let Some(user) = user {
        if address.user.is_some() {
            return Err("The command has two users");
        }
        if !valid_user(&user) {
            return Err(BAD_NAME);
        }
        address.user = Some(user);
    }
    address.target()
}

fn parse_port(text: &str) -> Result<u16, &'static str> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(BAD_PORT);
    }
    match text.parse() {
        Ok(0) | Err(_) => Err(BAD_PORT),
        Ok(port) => Ok(port),
    }
}

/// The parts of a target. `user` is plain text, never percent-encoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Address {
    pub(crate) user: Option<String>,
    pub(crate) host: String,
    pub(crate) port: Option<u16>,
}

/// A part of an address that a person filled in wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BadPart {
    Host(&'static str),
    User(&'static str),
    Port(&'static str),
}

impl Address {
    /// Builds an address from separate fields. An empty user or port is left to
    /// the SSH settings.
    pub(crate) fn from_parts(host: &str, user: &str, port: &str) -> Result<Self, BadPart> {
        let (host, user, port) = (host.trim(), user.trim(), port.trim());
        if host.is_empty() {
            return Err(BadPart::Host("Add the machine's name or address"));
        }
        if !valid_host(host) || host.len() > MAX_TARGET_BYTES / 2 {
            return Err(BadPart::Host(BAD_NAME));
        }
        if !user.is_empty() && !valid_user(user) || user.len() > MAX_TARGET_BYTES / 8 {
            return Err(BadPart::User("Not a valid username"));
        }
        let port = match port {
            "" => None,
            port => Some(parse_port(port).map_err(|_| BadPart::Port("1 to 65535"))?),
        };
        Ok(Self {
            user: (!user.is_empty()).then(|| user.to_owned()),
            host: host.to_owned(),
            port,
        })
    }

    pub(crate) fn parse(text: &str) -> Result<Self, &'static str> {
        let url = text.strip_prefix("ssh://");
        let rest = url.map_or(text, |rest| rest.strip_suffix('/').unwrap_or(rest));
        let (user, host) = match rest.rsplit_once('@') {
            Some((user, host)) => (Some(user), host),
            None => (None, rest),
        };
        let user = match (user, url) {
            (Some(user), Some(_)) => {
                if user.contains(':') {
                    return Err("Leave the password out; SSH asks for it");
                }
                Some(percent_decode(user).ok_or(BAD_NAME)?)
            }
            (user, _) => user.map(str::to_owned),
        };
        let (host, port) = if let Some(bracketed) = host.strip_prefix('[') {
            let (host, rest) = bracketed.split_once(']').ok_or(BAD_NAME)?;
            match rest.strip_prefix(':') {
                Some(port) => (host, Some(parse_port(port)?)),
                None if rest.is_empty() => (host, None),
                None => return Err(BAD_NAME),
            }
        } else {
            match host.split_once(':') {
                Some((name, port)) if !port.contains(':') => (name, Some(parse_port(port)?)),
                Some(_) if url.is_some() => return Err(BAD_NAME),
                _ => (host, None),
            }
        };
        if !valid_host(host) || user.as_deref().is_some_and(|user| !valid_user(user)) {
            return Err(BAD_NAME);
        }
        Ok(Self {
            user,
            host: host.to_owned(),
            port,
        })
    }

    /// The form `ssh` accepts as its destination: a URL only when a port needs it.
    pub(crate) fn target(&self) -> Result<String, &'static str> {
        let Some(port) = self.port else {
            return Ok(match &self.user {
                Some(user) => format!("{user}@{}", self.host),
                None => self.host.clone(),
            });
        };
        if self.host.contains('%') {
            return Err("Put this address and its port in ~/.ssh/config");
        }
        let user = self
            .user
            .as_deref()
            .map(|user| format!("{}@", percent_encode(user)))
            .unwrap_or_default();
        Ok(if self.host.contains(':') {
            format!("ssh://{user}[{}]:{port}", self.host)
        } else {
            format!("ssh://{user}{}:{port}", self.host)
        })
    }
}

/// `you@host:2222`, as a person writes it.
impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(user) = &self.user {
            write!(f, "{user}@")?;
        }
        match self.port {
            Some(port) if self.host.contains(':') => write!(f, "[{}]:{port}", self.host),
            Some(port) => write!(f, "{}:{port}", self.host),
            None => f.write_str(&self.host),
        }
    }
}

/// A target without the URL form that a port needs.
pub(crate) fn shown_target(target: &str) -> String {
    Address::parse(target).map_or_else(|_| target.to_owned(), |address| address.to_string())
}

/// What OpenSSH uses for a host when the target leaves it out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SshDefaults {
    pub(crate) host: String,
    pub(crate) user: String,
    pub(crate) port: u16,
}

/// Asks `ssh` itself, so every rule in the SSH settings counts.
pub(crate) fn ssh_defaults(host: &str) -> Option<SshDefaults> {
    if !valid_host(host) {
        return None;
    }
    let mut command = std::process::Command::new("ssh");
    command
        .args(["-G", host])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    crate::platform::configure_background_command(&mut command);
    let output = super::process::wait_with_output(
        command.start().ok()?,
        std::time::Duration::from_secs(5),
        Default::default(),
        MAX_FILE_BYTES as usize,
    )
    .ok()?;
    output.status.success().then_some(())?;
    parse_defaults(host, &String::from_utf8_lossy(&output.stdout))
}

fn parse_defaults(host: &str, settings: &str) -> Option<SshDefaults> {
    let value = |name: &str| {
        settings
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
            .map(str::trim)
    };
    Some(SshDefaults {
        host: host.to_owned(),
        user: value("user").filter(|user| valid_user(user))?.to_owned(),
        port: value("port").and_then(|port| parse_port(port).ok())?,
    })
}

/// A name, an IPv4 address or an IPv6 address with an optional zone.
fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('-')
        && host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-_:%".contains(&byte))
}

fn valid_user(user: &str) -> bool {
    !user.is_empty()
        && !user.starts_with('-')
        && user
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-_+@\\".contains(&byte))
}

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ".-_".contains(ch) {
            out.push(ch);
        } else {
            out.push_str(&format!("%{:02X}", ch as u32));
        }
    }
    out
}

fn percent_decode(text: &str) -> Option<String> {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == b'%' {
            let hex = std::str::from_utf8(tail.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &tail[2..];
        } else {
            bytes.push(byte);
            rest = tail;
        }
    }
    String::from_utf8(bytes).ok()
}

/// Whether `target` reaches the machine saved as `saved`. A target without a
/// user leaves the user to the SSH settings, so it matches any user there.
pub(crate) fn same_machine(target: &str, saved: &str) -> bool {
    let (Ok(target), Ok(saved)) = (Address::parse(target), Address::parse(saved)) else {
        return target == saved;
    };
    target.host.eq_ignore_ascii_case(&saved.host)
        && target.port.unwrap_or(22) == saved.port.unwrap_or(22)
        && (target.user.is_none() || target.user == saved.user)
}

/// Whether two targets are written differently but mean the same. A missing user
/// or port is not a default here: the SSH settings may set another one.
pub(crate) fn same_target(a: &str, b: &str) -> bool {
    match (Address::parse(a), Address::parse(b)) {
        (Ok(a), Ok(b)) => {
            a.host.eq_ignore_ascii_case(&b.host) && a.user == b.user && a.port == b.port
        }
        _ => a == b,
    }
}

/// The name `known_hosts` uses for a target: `host` or `[host]:port`.
pub(super) fn host_key_name(target: &str) -> String {
    match Address::parse(target) {
        Ok(Address {
            host,
            port: Some(port),
            ..
        }) if port != 22 => format!("[{host}]:{port}"),
        Ok(address) => address.host,
        Err(_) => target.to_owned(),
    }
}

fn is_code_host(host: &str) -> bool {
    CODE_HOSTS
        .iter()
        .any(|known| host.eq_ignore_ascii_case(known))
}

/// SSH targets from `config` and `known_hosts` in `ssh_dir`, config hosts first.
pub(crate) fn ssh_hosts(ssh_dir: &Path, home: &Path) -> Vec<String> {
    let mut config = ConfigHosts {
        ssh_dir,
        home,
        visited: Vec::new(),
        hosts: Vec::new(),
        addresses: Vec::new(),
    };
    config.read(&ssh_dir.join("config"));
    let ConfigHosts {
        mut hosts,
        addresses,
        ..
    } = config;
    for line in read_text(&ssh_dir.join("known_hosts"))
        .unwrap_or_default()
        .lines()
    {
        if hosts.len() >= MAX_HOSTS {
            break;
        }
        if let Some(target) = known_host_target(line, &hosts, &addresses) {
            hosts.push(target);
        }
    }
    hosts.truncate(MAX_HOSTS);
    hosts
}

/// A line is `name[,name...] key-type key [comment]`; `|` starts a hashed name
/// and `@` a marker such as `@revoked`.
fn known_host_target(line: &str, hosts: &[String], addresses: &[String]) -> Option<String> {
    let mut fields = line.split_whitespace();
    let names = fields.next()?;
    fields.next()?;
    if names.starts_with(['#', '|', '@']) {
        return None;
    }
    let names = names
        .split(',')
        .filter_map(|name| Address::parse(name).ok())
        .collect::<Vec<_>>();
    // Any name that is already listed or belongs to a code host covers the line.
    if names.iter().any(|name| {
        is_code_host(&name.host)
            || name.port.is_none() && addresses.contains(&name.host)
            || name.target().is_ok_and(|target| hosts.contains(&target))
    }) {
        return None;
    }
    names
        .iter()
        .find(|name| name.host.parse::<std::net::IpAddr>().is_err())
        .or(names.first())?
        .target()
        .ok()
}

struct ConfigHosts<'a> {
    ssh_dir: &'a Path,
    home: &'a Path,
    visited: Vec<PathBuf>,
    hosts: Vec<String>,
    /// `HostName` values, so `known_hosts` does not list the same machine again.
    addresses: Vec<String>,
}

impl ConfigHosts<'_> {
    fn read(&mut self, path: &Path) {
        let Ok(path) = path.canonicalize() else {
            return;
        };
        if self.visited.contains(&path) || self.visited.len() >= MAX_FILES {
            return;
        }
        self.visited.push(path.clone());
        let Some(text) = read_text(&path) else {
            return;
        };
        let mut block = Vec::new();
        for line in text.lines() {
            let mut words = config_words(line).into_iter();
            let Some(keyword) = words.next() else {
                continue;
            };
            match keyword.to_ascii_lowercase().as_str() {
                "host" => {
                    self.finish(&mut block);
                    block = words
                        .filter(|name| valid_host(name) && !name.contains([':', '%']))
                        .collect();
                }
                "match" => self.finish(&mut block),
                "hostname" => {
                    if let Some(address) = words.next() {
                        if is_code_host(&address) {
                            block.clear();
                        } else if !block.is_empty() {
                            self.addresses.push(address);
                        }
                    }
                }
                "include" => {
                    self.finish(&mut block);
                    for pattern in words {
                        for path in self.included(&pattern) {
                            self.read(&path);
                        }
                    }
                }
                _ => {}
            }
        }
        self.finish(&mut block);
    }

    fn finish(&mut self, block: &mut Vec<String>) {
        for name in block.drain(..) {
            if self.hosts.len() < MAX_HOSTS && !is_code_host(&name) && !self.hosts.contains(&name) {
                self.hosts.push(name);
            }
        }
    }

    /// Relative paths start at `~/.ssh`, as in `ssh`. Patterns work in the last
    /// part of the path, which is where people use them.
    fn included(&self, pattern: &str) -> Vec<PathBuf> {
        let path = match pattern.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => self.ssh_dir.join(pattern),
        };
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return Vec::new();
        };
        if !name.contains(['*', '?']) {
            return vec![path];
        }
        let Some(entries) = path.parent().and_then(|dir| std::fs::read_dir(dir).ok()) else {
            return Vec::new();
        };
        let mut paths = entries
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|file| !file.starts_with('.') && matches_pattern(name, file))
            })
            .map(|entry| entry.path())
            .take(MAX_FILES)
            .collect::<Vec<_>>();
        paths.sort();
        paths
    }
}

fn matches_pattern(pattern: &str, text: &str) -> bool {
    let (pattern, text) = (pattern.as_bytes(), text.as_bytes());
    let (mut p, mut t, mut star) = (0, 0, None);
    while t < text.len() {
        if pattern.get(p) == Some(&b'*') {
            star = Some((p, t));
            p += 1;
        } else if pattern.get(p).is_some_and(|&ch| ch == b'?' || ch == text[t]) {
            p += 1;
            t += 1;
        } else if let Some((at, from)) = star {
            star = Some((at, from + 1));
            p = at + 1;
            t = from + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&ch| ch == b'*')
}

/// Splits `Keyword value "quoted value"` or `Keyword=value`, without comments.
fn config_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let (mut quoted, mut started) = (false, false);
    for ch in line.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '#' if !quoted && !started => break,
            ch if !quoted && (ch.is_whitespace() || ch == '=' && words.is_empty()) => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            ch => {
                word.push(ch);
                started = true;
            }
        }
    }
    if started && !quoted {
        words.push(word);
    }
    words
}

/// Regular files only: opening a named pipe would block.
fn read_text(path: &Path) -> Option<String> {
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_FILE_BYTES).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
#[path = "ssh_hosts_tests.rs"]
mod tests;
