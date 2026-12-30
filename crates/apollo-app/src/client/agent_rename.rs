//! Stock JSON mutation lane. The pathname only nominates a candidate. Authority comes
//! from the kernel peer of the attached TUI stream and the very stream we write to.
use crate::api::schema::{AgentRenameParams, Method, Request, ResponseResult};
use crate::ipc::LocalStream;
use crate::platform::LocalPeer;
use interprocess::TryClone;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::{atomic::AtomicBool, mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) const UNAVAILABLE: &str = "Requires an active, verified Local agent";
pub(super) const STALE: &str = "Agent or endpoint changed; reopen to rename";
const TIMED_OUT: &str = "Rename timed out; check the current agent name";

pub(super) fn candidate() -> Option<PathBuf> {
    let api = super::host_cwd::paired_api_socket()?;
    if let Some(client) = std::env::var_os(crate::server::socket_paths::CLIENT_SOCKET_PATH_ENV_VAR)
    {
        let explicit_api = PathBuf::from(std::env::var_os(crate::api::SOCKET_PATH_ENV_VAR)?);
        if explicit_api != api
            || std::path::Path::new(&client)
                != crate::server::socket_paths::derive_client_socket_from_api_socket(&api)
        {
            return None;
        }
    }
    Some(api)
}

#[derive(Default, Debug)]
struct Gate {
    tui: Option<Arc<LocalStream>>,
    active: bool,
    epoch: u64,
    pending: Option<u64>,
}

#[derive(Debug)]
pub(super) struct Session {
    peer: LocalPeer,
    api: PathBuf,
    pub generation: u64,
    gate: Mutex<Gate>,
}

impl Session {
    pub(super) fn capture(
        stream: &LocalStream,
        generation: u64,
        local_client: bool,
        candidate: Option<PathBuf>,
    ) -> Option<Arc<Self>> {
        if !local_client {
            return None;
        }
        Some(Arc::new(Self {
            api: candidate?,
            peer: crate::platform::live_local_peer(stream)?,
            generation,
            gate: Mutex::new(Gate {
                tui: Some(Arc::new(stream.try_clone().ok()?)),
                ..Default::default()
            }),
        }))
    }

    /// Drop the attachment even if a retired editor or queued job retains this session.
    pub(super) fn retire(&self) {
        if let Ok(mut g) = self.gate.lock() {
            *g = Gate::default();
        }
    }

    pub(super) fn activate(&self, active: bool) {
        if let Ok(mut g) = self.gate.lock() {
            if g.tui.is_none() {
                return;
            }
            if active && !g.active {
                g.epoch += 1;
            }
            g.active = active;
            if !active {
                g.pending = None;
            }
        }
    }
    pub(super) fn active_epoch(&self) -> Option<u64> {
        self.gate
            .lock()
            .ok()
            .and_then(|g| g.active.then_some(g.epoch))
    }
    pub(super) fn arm(&self, seq: u64, epoch: u64) -> bool {
        self.gate.lock().is_ok_and(|mut g| {
            if !g.active || g.epoch != epoch {
                return false;
            }
            g.pending = Some(seq);
            true
        })
    }
    pub(super) fn cancel(&self, seq: u64) {
        if let Ok(mut g) = self.gate.lock() {
            if g.pending == Some(seq) {
                g.pending = None;
            }
        }
    }
}

pub(super) struct Submission {
    pub session: Arc<Session>,
    pub seq: u64,
    pub target: AgentRenameParams,
    pub stopped: Arc<AtomicBool>,
    pub deadline: Instant,
}

pub(super) fn spawn(
    events: tokio::sync::mpsc::Sender<super::ClientLoopEvent>,
) -> std::io::Result<mpsc::SyncSender<Submission>> {
    let (tx, rx) = mpsc::sync_channel::<Submission>(1);
    crate::thread_spawn::spawn_named("apollo-agent-rename", move || {
        for job in rx {
            let result = execute(&job);
            if events
                .blocking_send(super::ClientLoopEvent::AgentRenamed(job.seq, result))
                .is_err()
            {
                break;
            }
        }
    })?;
    Ok(tx)
}

pub(super) fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(2)
}

fn execute(job: &Submission) -> Result<(), String> {
    let session = &job.session;
    let id = format!("apollo:rename:{}", job.seq);
    let request = Request {
        id: id.clone(),
        method: Method::AgentRename(job.target.clone()),
    };
    let mut line = serde_json::to_vec(&request).map_err(|_| "Cannot encode rename")?;
    line.push(b'\n');
    let mut stream =
        crate::ipc::connect_local_stream_cancellable(&session.api, &job.stopped, job.deadline)
            .map_err(|e| e.to_string())?;
    crate::ipc::set_local_stream_polling(&mut stream, true).map_err(|e| e.to_string())?;
    // Borrow proof only for the peer check, never while awaiting a response.
    // Unbind can retire the gate during inspection; the write rechecks it below.
    let attached_peer = {
        let tui = session
            .gate
            .lock()
            .map_err(|_| STALE)?
            .tui
            .clone()
            .ok_or(STALE)?;
        crate::platform::live_local_peer(&tui)
    };
    if attached_peer != Some(session.peer)
        || crate::platform::live_local_peer(&stream) != Some(session.peer)
    {
        return Err(UNAVAILABLE.into());
    }
    {
        // Linearize the single nonblocking write with prompt cancellation and endpoint
        // retirement. A partial write has no newline; close it, never retry or reconnect.
        let mut gate = session.gate.lock().map_err(|_| UNAVAILABLE)?;
        if !gate.active || gate.pending != Some(job.seq) {
            return Err(STALE.into());
        }
        if Instant::now() >= job.deadline {
            return Err(TIMED_OUT.into());
        }
        gate.pending = None;
        if stream.write(&line).map_err(|e| e.to_string())? != line.len() {
            return Err("Incomplete rename request".into());
        }
    }
    let reader = super::transport::EndpointReader {
        stream: &mut stream,
        stopped: &job.stopped,
        deadline: Some(job.deadline),
    };
    let mut reply = Vec::new();
    BufReader::new(reader.take(256 * 1024))
        .read_until(b'\n', &mut reply)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::TimedOut {
                TIMED_OUT.to_owned()
            } else {
                e.to_string()
            }
        })?;
    if reply.last() != Some(&b'\n') {
        return Err("Incomplete rename response".into());
    }
    let value: serde_json::Value =
        serde_json::from_slice(&reply).map_err(|_| "Invalid rename response")?;
    if value.get("id").and_then(|v| v.as_str()) != Some(&id) {
        return Err("Mismatched rename response ID".into());
    }
    match crate::api::client::parse_response_value(value) {
        Ok(reply) if matches!(reply.result, ResponseResult::AgentInfo { ref agent } if agent.pane_id == job.target.target
            // Without its own name an agent has the one that its starter gave it.
            && (job.target.name.is_none() || agent.name == job.target.name)) => {
            Ok(())
        }
        Err(crate::api::client::ApiClientError::ErrorResponse(reply)) => {
            Err(match reply.error.code.as_str() {
                "agent_name_taken" => "Agent name already in use".into(),
                _ => reply
                    .error
                    .message
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(160)
                    .collect(),
            })
        }
        _ => Err("Unexpected rename result".into()),
    }
}

#[cfg(test)]
#[path = "agent_rename_tests.rs"]
mod tests;
