//! The one place that starts programs. macOS makes a pipe first and only then says that children
//! don't get it. A program that another thread starts in between keeps the pipe open as long as it
//! runs, and whoever reads from that pipe waits for its end. So one thread at a time makes pipes
//! and starts a program, and nobody waits for a program meanwhile.

use std::io;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};

static STARTS: Mutex<()> = Mutex::new(());

/// No program starts while this is held: for what makes pipes or starts something in another way.
pub(crate) fn alone() -> MutexGuard<'static, ()> {
    STARTS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) trait StartProgram {
    /// Starts it, like `spawn`.
    fn start(&mut self) -> io::Result<Child>;
    /// Starts it and waits for its end, like `status`.
    fn start_and_wait(&mut self) -> io::Result<ExitStatus>;
    /// Starts it and reads what it prints until its end, like `output`. The input and the errors
    /// go where the command says, or where those of this process go.
    fn start_and_read(&mut self) -> io::Result<Output>;
}

impl StartProgram for Command {
    fn start(&mut self) -> io::Result<Child> {
        let _alone = alone();
        self.spawn()
    }

    fn start_and_wait(&mut self) -> io::Result<ExitStatus> {
        self.start()?.wait()
    }

    fn start_and_read(&mut self) -> io::Result<Output> {
        self.stdout(Stdio::piped()).start()?.wait_with_output()
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::*;

    /// Linux and Windows make pipes that no other program can get. The last three are only tests.
    const OTHERS: [&str; 6] = [
        "start_program.rs",
        "platform/linux",
        "platform/windows.rs",
        "platform/mailbox_credentials.rs",
        "remote/process.rs",
        "workspace/git/test_support.rs",
    ];
    /// Here `status()` is not about a program.
    const NO_PROGRAMS: [&str; 4] = [
        "agent_view_eval.rs",
        "cli.rs",
        "cli/status.rs",
        "client/shell/",
    ];

    #[test]
    fn programs_start_only_here() {
        let start = regex::Regex::new(r"\.(spawn|output)\(\)").unwrap();
        let status = regex::Regex::new(r"\.status\(\)").unwrap();
        let mut found = Vec::new();
        for (name, text) in crate::logging::tests::code() {
            let is = |list: &[&str]| list.iter().any(|one| name.starts_with(one));
            if is(&OTHERS) {
                continue;
            }
            let status = (!is(&NO_PROGRAMS)).then_some(&status);
            for pattern in [Some(&start), status].into_iter().flatten() {
                for at in pattern.find_iter(&text) {
                    let line = text[..at.start()].matches('\n').count() + 1;
                    found.push(format!("{name}:{line}: {}", at.as_str()));
                }
            }
        }
        assert!(found.is_empty(), "use start_program.rs: {found:#?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_program_does_not_keep_the_pipe_of_another() {
        let begin = std::time::Instant::now();
        std::thread::scope(|scope| {
            let starters: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        let start = |_| Command::new("sleep").arg("60").start().unwrap();
                        (0..40).map(start).collect::<Vec<_>>()
                    })
                })
                .collect();
            let readers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        for _ in 0..100 {
                            let mut echo = Command::new("echo");
                            let said = echo.arg("a").stdin(Stdio::null()).start_and_read();
                            assert_eq!(said.unwrap().stdout, b"a\n");
                        }
                    })
                })
                .collect();
            let read = readers
                .into_iter()
                .all(|reader| reader.join().is_ok() && begin.elapsed().as_secs() < 50);
            for mut program in starters.into_iter().flat_map(|one| one.join().unwrap()) {
                program.kill().unwrap();
                program.wait().unwrap();
            }
            assert!(read, "a reader waited for the end of another program");
        });
    }
}
