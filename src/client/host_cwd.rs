//! apollo `host_cwd`: before a folder goes to the host as OSC 7, ask the
//! stock server (`pane.process_info`) which programs run in the focused pane,
//! off the frame path. A pane running a remote shell (`ssh`, `mosh-client`,
//! ...) reports nothing. So does an unanswered, failed or empty answer, an
//! answer to an older question, and a server that may not be the one apollo
//! shows.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};

use crate::api::schema::{Method, PaneProcessInfoParams, Request, ResponseResult};

/// One question: may `cwd` of `pane_id` go to the host? `seq` is unique per
/// question, so an answer to an older one (say, from before a reload) never
/// clears a newer one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HostCwdAsk {
    pub(super) seq: u64,
    pub(super) pane_id: String,
    pub(super) cwd: std::path::PathBuf,
}

impl HostCwdAsk {
    /// Same pane and folder, whatever the question number.
    pub(super) fn same_target(&self, pane_id: &str, cwd: &std::path::Path) -> bool {
        self.pane_id == pane_id && self.cwd == cwd
    }
}

/// The answer: `local` is true when the server listed the pane's programs
/// and none is a remote shell client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HostCwdAnswer {
    pub(super) ask: HostCwdAsk,
    pub(super) local: bool,
}

/// Starts `apollo-host-cwd`. Questions queue one deep: a newer one while
/// the thread is busy is not sent, and the next frame asks again.
pub(super) fn spawn(
    ask_server: impl FnMut(&str) -> Option<Vec<String>> + Send + 'static,
    deliver: impl FnMut(HostCwdAnswer) -> bool + Send + 'static,
) -> std::io::Result<SyncSender<HostCwdAsk>> {
    let (tx, rx) = sync_channel(1);
    crate::thread_spawn::spawn_named("apollo-host-cwd", move || run(rx, ask_server, deliver))?;
    Ok(tx)
}

/// What became of an offered question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Offer {
    Sent,
    /// The thread is busy; ask again on a later frame.
    Busy,
    Gone,
}

pub(super) fn offer(tx: &SyncSender<HostCwdAsk>, ask: HostCwdAsk) -> Offer {
    match tx.try_send(ask) {
        Ok(()) => Offer::Sent,
        Err(TrySendError::Full(_)) => Offer::Busy,
        Err(TrySendError::Disconnected(_)) => Offer::Gone,
    }
}

fn run(
    rx: Receiver<HostCwdAsk>,
    mut ask_server: impl FnMut(&str) -> Option<Vec<String>>,
    mut deliver: impl FnMut(HostCwdAnswer) -> bool,
) {
    while let Ok(ask) = rx.recv() {
        let local = ask_server(&ask.pane_id).is_some_and(|names| is_local_job(&names));
        if !deliver(HostCwdAnswer { ask, local }) {
            return;
        }
    }
}

/// True when the job's names are known (the server returns none when it
/// cannot tell) and none is a remote shell client.
fn is_local_job(names: &[String]) -> bool {
    !names.is_empty() && !names.iter().any(|name| is_remote_client(name))
}

/// A remote shell client by program name or path: the launchers path links
/// know (`ssh`, `mosh`, `et`, `sshpass`) and the clients they run.
fn is_remote_client(name: &str) -> bool {
    const CLIENTS: [&str; 3] = ["mosh-client", "etterminal", "autossh"];
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim_start_matches('-');
    let lower = base.to_ascii_lowercase();
    let base = lower.strip_suffix(".exe").unwrap_or(&lower);
    super::shell::names_remote_shell(name) || CLIENTS.contains(&base)
}

/// The API socket of the server apollo shows, when that is certain: the
/// client socket apollo attaches to must be the one paired with it. A
/// client-only override (`APOLLO_CLIENT_SOCKET_PATH` alone) has no paired API
/// socket, so `None`.
pub(super) fn paired_api_socket() -> Option<std::path::PathBuf> {
    paired(
        crate::api::socket_path(),
        &crate::server::socket_paths::client_socket_path(),
    )
}

fn paired(api: std::path::PathBuf, client: &std::path::Path) -> Option<std::path::PathBuf> {
    (crate::server::socket_paths::derive_client_socket_from_api_socket(&api) == client)
        .then_some(api)
}

/// The foreground program names of `pane_id` from the server at
/// `api_socket`, or `None` when it cannot say.
pub(super) fn foreground_names(api_socket: &std::path::Path, pane_id: &str) -> Option<Vec<String>> {
    let request = Request {
        id: "apollo:host_cwd:process_info".into(),
        method: Method::PaneProcessInfo(PaneProcessInfoParams {
            pane_id: Some(pane_id.to_owned()),
        }),
    };
    let response = crate::api::client::ApiClient::for_target(
        crate::api::client::ConnectionTarget::SocketPath(api_socket.to_owned()),
    )
    .request_value_with_timeout(&request, std::time::Duration::from_secs(2))
    .ok()?;
    let ResponseResult::PaneProcessInfo { process_info } =
        crate::api::client::parse_response_value(response)
            .ok()?
            .result
    else {
        return None;
    };
    Some(
        process_info
            .foreground_processes
            .into_iter()
            .flat_map(|process| {
                [
                    Some(process.name),
                    process.argv0,
                    process.argv.and_then(|argv| argv.into_iter().next()),
                ]
                .into_iter()
                .flatten()
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(pane: &str) -> HostCwdAsk {
        HostCwdAsk {
            seq: 1,
            pane_id: pane.into(),
            cwd: std::env::temp_dir(),
        }
    }

    #[test]
    fn only_a_listed_job_with_no_remote_shell_client_is_local() {
        let (out_tx, out_rx) = std::sync::mpsc::channel();
        let tx = spawn(
            |pane| match pane {
                "zsh" => Some(vec!["-zsh".into(), "zsh".into()]),
                "ssh" => Some(vec!["zsh".into(), "ssh".into(), "/usr/bin/ssh".into()]),
                "mosh" => Some(vec!["mosh-client".into(), "/usr/bin/mosh-client".into()]),
                "et" => Some(vec!["etterminal".into()]),
                "windows" => Some(vec![r"C:\Windows\System32\OpenSSH\SSH.EXE".into()]),
                "agent" => Some(vec!["ssh-agent".into(), "sshd_config.txt".into()]),
                "unknown" => Some(Vec::new()),
                _ => None,
            },
            move |answer| out_tx.send(answer).is_ok(),
        )
        .unwrap();
        for (pane, local) in [
            ("zsh", true),
            ("ssh", false),
            ("mosh", false),
            ("et", false),
            ("windows", false),
            ("agent", true),
            ("unknown", false),
            ("gone", false),
        ] {
            tx.send(ask(pane)).unwrap();
            let answer = out_rx.recv().unwrap();
            assert_eq!(answer.ask, ask(pane));
            assert_eq!(answer.local, local, "{pane}");
        }
    }

    #[test]
    fn offer_reports_busy_and_a_gone_thread() {
        let (tx, rx) = sync_channel(1);
        assert_eq!(offer(&tx, ask("a")), Offer::Sent);
        assert_eq!(offer(&tx, ask("b")), Offer::Busy);
        assert_eq!(rx.try_recv().unwrap(), ask("a"));
        drop(rx);
        assert_eq!(offer(&tx, ask("c")), Offer::Gone);
    }

    #[test]
    fn only_the_client_socket_paired_with_the_api_socket_counts() {
        let dir = std::path::Path::new("/run/apollo");
        let api = dir.join("apollo.sock");
        assert_eq!(
            paired(api.clone(), &dir.join("apollo-client.sock")),
            Some(api.clone())
        );
        // A client-only override points at another server's client socket.
        assert_eq!(
            paired(
                api,
                &std::path::Path::new("/other").join("apollo-client.sock")
            ),
            None
        );
    }
}
