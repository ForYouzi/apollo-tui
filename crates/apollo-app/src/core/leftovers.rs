//! What a closed pane leaves behind. Core ends the program of a terminal and what is in front.
//! Here everything else in its session ends too, such as `nohup sleep 300 &`, as in every version
//! of Apollo. A program that made a session of its own goes on.
//!
//! The processes are listed before the terminal is killed, since nobody finds the session later.
//! The layout notes them, so that a process that dies in between leaves the rest to a repair.
//! Windows needs none of this: there core ends the whole job of a terminal.

use serde::{Deserialize, Serialize};

/// The session of a terminal: its number, which is that of the shell, and its processes, each
/// with its start, as a number can be used again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Session {
    id: u32,
    processes: Vec<(u32, u64)>,
}

#[cfg(unix)]
mod unix {
    use std::time::{Duration, Instant};

    use super::Session;
    use crate::platform::{
        process_start_token, session_members, session_of, signal_processes, Signal,
    };

    /// How long a process gets for each signal.
    const GRACE: Duration = Duration::from_millis(250);
    const LOOK_AGAIN: Duration = Duration::from_millis(10);

    impl Session {
        /// The session that this shell leads.
        pub(crate) fn led_by(shell: u32) -> Option<Self> {
            // Core starts each program as the leader of a session. Anything else is not a pane's,
            // and could be the session of this process.
            if shell == 0 || session_of(shell) != Some(shell) {
                return None;
            }
            Some(Self {
                id: shell,
                processes: with_start(session_members(shell)),
            })
        }

        /// Those that still run in it, also newer ones. While one of the noted processes is
        /// there, no other session can have this number.
        fn living(&self) -> Vec<(u32, u64)> {
            let still = |(pid, start): &&(u32, u64)| {
                session_of(*pid) == Some(self.id) && process_start_token(*pid) == Some(*start)
            };
            if !self.processes.iter().any(|process| still(&process)) {
                return Vec::new();
            }
            with_start(session_members(self.id))
        }
    }

    fn with_start(pids: Vec<u32>) -> Vec<(u32, u64)> {
        pids.into_iter()
            .filter_map(|pid| Some((pid, process_start_token(pid)?)))
            .collect()
    }

    /// Ends all that is left in these sessions, and says whether it worked.
    pub(crate) fn end(sessions: &[Session]) -> bool {
        for signal in [Signal::Hangup, Signal::Terminate, Signal::Kill] {
            let mut told = Vec::new();
            let until = Instant::now() + GRACE;
            loop {
                let left: Vec<_> = sessions.iter().flat_map(Session::living).collect();
                if left.is_empty() {
                    return true;
                }
                // One that started since the last look has not been told yet.
                let new: Vec<_> = left
                    .into_iter()
                    .filter(|process| !told.contains(process))
                    .collect();
                signal_processes(&new.iter().map(|(pid, _)| *pid).collect::<Vec<_>>(), signal);
                told.extend(new);
                if Instant::now() >= until {
                    break;
                }
                std::thread::sleep(LOOK_AGAIN);
            }
        }
        sessions.iter().all(|session| session.living().is_empty())
    }
}

#[cfg(unix)]
pub(crate) use unix::end;

#[cfg(windows)]
impl Session {
    pub(crate) fn led_by(_shell: u32) -> Option<Self> {
        None
    }
}

#[cfg(windows)]
pub(crate) fn end(_sessions: &[Session]) -> bool {
    true
}

#[cfg(all(test, unix))]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};

    use super::*;

    /// A shell that leads a session and prints the numbers of what it starts.
    fn shell(script: &str, lines: usize) -> (Child, Vec<u32>) {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]).stdout(Stdio::piped());
        // SAFETY: only an async-signal-safe call between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut shell = command.spawn().unwrap();
        let output = BufReader::new(shell.stdout.take().unwrap());
        let pids = output
            .lines()
            .take(lines)
            .map(|line| line.unwrap().trim().parse().unwrap())
            .collect();
        (shell, pids)
    }

    fn runs(pid: u32) -> bool {
        crate::platform::process_exists(pid)
    }

    #[test]
    fn programs_in_the_background_end_and_one_with_its_own_session_goes_on() {
        let script = "nohup sleep 300 >/dev/null 2>&1 & echo $!
            sh -c 'trap \"\" HUP TERM; echo $$; while :; do sleep 1; done' &
            perl -e 'use POSIX; setsid; print \"$$\\n\"; $|=1; close STDOUT; sleep 300' &
            wait";
        let (mut shell, pids) = shell(script, 3);
        let session = Session::led_by(shell.id()).unwrap();
        let daemon = *pids
            .iter()
            .find(|pid| crate::platform::session_of(**pid) == Some(**pid))
            .unwrap();
        // What core does: the shell goes, and nobody can ask for its session any more.
        shell.kill().unwrap();
        shell.wait().unwrap();
        // The note goes through the document.
        let session: Session =
            serde_json::from_value(serde_json::to_value(&session).unwrap()).unwrap();
        assert!(end(std::slice::from_ref(&session)));
        for pid in pids {
            assert_eq!(runs(pid), pid == daemon, "{pid}");
        }
        crate::platform::signal_processes(&[daemon], crate::platform::Signal::Kill);
        assert!(end(&[session]), "a second one finds nothing to do");
    }

    #[test]
    fn a_number_that_was_used_again_is_not_hit() {
        let (mut shell, pids) = shell("sleep 300 & echo $!; wait", 1);
        let mut session = Session::led_by(shell.id()).unwrap();
        for (_, start) in &mut session.processes {
            *start += 1;
        }
        assert!(end(&[session]));
        assert!(runs(shell.id()) && runs(pids[0]));
        assert!(end(&[Session::led_by(shell.id()).unwrap()]));
        shell.wait().unwrap();
    }

    #[test]
    fn only_the_leader_of_a_session_counts() {
        let (mut shell, pids) = shell("sleep 300 & echo $!; wait", 1);
        assert_eq!(Session::led_by(pids[0]), None);
        assert_eq!(Session::led_by(0), None);
        assert!(end(&[Session::led_by(shell.id()).unwrap()]));
        shell.wait().unwrap();
    }
}
