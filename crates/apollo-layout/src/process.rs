//! Whether a program on this computer runs, and since when: a number alone can belong to another
//! one by now. So a client can tell which of the processes that work on the layout are gone.

use crate::layout::{Layout, Writer};

/// The start of a process is known to a second or two.
const SAME_START_MS: u64 = 2_000;

impl Writer {
    /// This process. `computer` is the id of the core of this computer.
    pub fn here(computer: &str) -> Self {
        let pid = std::process::id();
        Self {
            computer: computer.to_owned(),
            pid,
            started_ms: match process(pid) {
                Process::Since(at) => at,
                Process::Gone | Process::Unknown => 0,
            },
        }
    }

    /// Whether it surely runs no more, which only its own computer can tell.
    pub fn is_gone(&self, computer: &str) -> bool {
        self.computer == computer
            && match process(self.pid) {
                Process::Gone => true,
                Process::Since(at) => {
                    self.started_ms > 0 && at.abs_diff(self.started_ms) > SAME_START_MS
                }
                Process::Unknown => false,
            }
    }
}

/// Of those who started or ended something and have not finished it: the ones that surely run no
/// more. For [`crate::Seen`].
pub fn gone(layout: &Layout, computer: &str) -> Vec<Writer> {
    let pending = layout
        .pending
        .values()
        .filter_map(|entry| entry.by.as_ref());
    let closing = layout
        .closing
        .values()
        .filter_map(|entry| entry.by.as_ref());
    let gone = pending.chain(closing).filter(|by| by.is_gone(computer));
    gone.cloned().collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Process {
    Gone,
    /// Milliseconds since 1970, by the clock of this computer.
    Since(u64),
    /// It is there, or nobody can say.
    Unknown,
}

#[cfg(unix)]
pub fn process(pid: u32) -> Process {
    let Ok(id) = libc::pid_t::try_from(pid) else {
        return Process::Gone;
    };
    if let Some(since) = started_ms(id) {
        return Process::Since(since);
    }
    // SAFETY: signal 0 only asks.
    let runs = unsafe {
        libc::kill(id, 0) == 0
            || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    };
    if runs {
        Process::Unknown
    } else {
        Process::Gone
    }
}

#[cfg(target_os = "macos")]
fn started_ms(pid: libc::pid_t) -> Option<u64> {
    // SAFETY: plain numbers, for which all zeros are a value.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = i32::try_from(size_of_val(&info)).ok()?;
    // SAFETY: the kernel writes at most `size` bytes into `info`.
    let got =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (got == size).then(|| info.pbi_start_tvsec * 1000 + info.pbi_start_tvusec / 1000)
}

#[cfg(target_os = "linux")]
fn started_ms(pid: libc::pid_t) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name before it can hold spaces and brackets.
    let ticks: u64 = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()?;
    let boot: u64 = std::fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()?;
    // SAFETY: it only asks.
    let per_second = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
        .ok()
        .filter(|n| *n > 0)?;
    Some(boot * 1000 + ticks * 1000 / per_second)
}

#[cfg(windows)]
pub fn process(pid: u32) -> Process {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{
            GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    };
    const INVALID_PARAMETER: i32 = 87;
    const STILL_ACTIVE: u32 = 259;
    /// From 1601 to 1970, in the 100 ns that Windows counts.
    const TO_1970: u64 = 116_444_736_000_000_000;
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return if std::io::Error::last_os_error().raw_os_error() == Some(INVALID_PARAMETER) {
            Process::Gone
        } else {
            Process::Unknown
        };
    }
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut code = 0;
    // One that ended stays there while somebody holds it.
    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } != 0
        && code != STILL_ACTIVE
    {
        return Process::Gone;
    }
    let mut times = [FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    }; 4];
    let [created, ended, kernel, user] = &mut times;
    if unsafe { GetProcessTimes(process.as_raw_handle(), created, ended, kernel, user) } == 0 {
        return Process::Unknown;
    }
    let since = u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime);
    Process::Since(since.saturating_sub(TO_1970) / 10_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_since_when_a_program_runs_and_that_it_is_gone() {
        let now = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64
        };
        let before = now();
        let mut child = if cfg!(windows) {
            std::process::Command::new("cmd")
                .args(["/c", "pause"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        } else {
            std::process::Command::new("cat")
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        };
        let Process::Since(since) = process(child.id()) else {
            panic!("its start is not known")
        };
        assert!(
            since + 2000 >= before && since <= now() + 2000,
            "{before} {since}"
        );
        assert!(matches!(process(std::process::id()), Process::Since(at) if at <= since + 2000));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(process(child.id()), Process::Gone);

        let here = Writer::here("c1");
        assert!(here.started_ms > 0 && !here.is_gone("c1"));
        let ended = Writer {
            pid: child.id(),
            ..here.clone()
        };
        assert!(ended.is_gone("c1") && !ended.is_gone("c2"));
        // Another program has its number now.
        let before = Writer {
            started_ms: here.started_ms - 60_000,
            ..here
        };
        assert!(before.is_gone("c1"));
    }
}
