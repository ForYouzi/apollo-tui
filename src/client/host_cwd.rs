//! apollo `host_cwd`: before a folder goes to the host as OSC 7, ask the
//! stock server (`pane.process_info`) which programs run in the focused pane,
//! off the frame path. A pane running a remote shell (`ssh`, `mosh`, ...)
//! reports nothing; an unanswered or failed question reports nothing either.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};

use crate::api::schema::{Method, PaneProcessInfoParams, Request, ResponseResult};

/// One question: may `cwd` of `pane_id` go to the host?
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HostCwdAsk {
    pub(super) pane_id: String,
    pub(super) cwd: std::path::PathBuf,
}

/// The answer: `local` is true when no remote shell runs in the pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HostCwdAnswer {
    pub(super) ask: HostCwdAsk,
    pub(super) local: bool,
}

/// Starts `apollo-host-cwd`. Questions queue one deep: a newer one while
/// the thread is busy is dropped, and the next frame asks again.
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
        let local = ask_server(&ask.pane_id).is_some_and(|names| {
            !names
                .iter()
                .any(|name| super::shell::names_remote_shell(name))
        });
        if !deliver(HostCwdAnswer { ask, local }) {
            return;
        }
    }
}

/// The foreground program names of `pane_id` from the local server, or
/// `None` when it cannot say.
pub(super) fn foreground_names(pane_id: &str) -> Option<Vec<String>> {
    let request = Request {
        id: "apollo:host_cwd:process_info".into(),
        method: Method::PaneProcessInfo(PaneProcessInfoParams {
            pane_id: Some(pane_id.to_owned()),
        }),
    };
    let response = crate::api::client::ApiClient::local()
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
            pane_id: pane.into(),
            cwd: std::env::temp_dir(),
        }
    }

    #[test]
    fn a_pane_running_a_remote_shell_or_unknown_is_not_local() {
        let (out_tx, out_rx) = std::sync::mpsc::channel();
        let tx = spawn(
            |pane| match pane {
                "zsh" => Some(vec!["-zsh".into(), "zsh".into()]),
                "ssh" => Some(vec!["zsh".into(), "ssh".into(), "/usr/bin/ssh".into()]),
                "mosh" => Some(vec!["mosh-client".into(), "mosh".into()]),
                "agent" => Some(vec!["ssh-agent".into()]),
                _ => None,
            },
            move |answer| out_tx.send(answer).is_ok(),
        )
        .unwrap();
        for (pane, local) in [
            ("zsh", true),
            ("ssh", false),
            ("mosh", false),
            ("agent", true),
            ("gone", false),
        ] {
            tx.send(ask(pane)).unwrap();
            let answer = out_rx.recv().unwrap();
            assert_eq!(answer.ask, ask(pane));
            assert_eq!(answer.local, local, "{pane}");
        }
    }

    #[test]
    fn offer_drops_a_question_while_busy_and_reports_a_gone_thread() {
        let (tx, rx) = sync_channel(1);
        assert_eq!(offer(&tx, ask("a")), Offer::Sent);
        assert_eq!(offer(&tx, ask("b")), Offer::Busy);
        assert_eq!(rx.try_recv().unwrap(), ask("a"));
        drop(rx);
        assert_eq!(offer(&tx, ask("c")), Offer::Gone);
    }
}
