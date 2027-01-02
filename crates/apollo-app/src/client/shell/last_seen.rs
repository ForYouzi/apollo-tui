//! The last that this window saw of each machine, so that it can show that after a start while the
//! machine is away. It is only shown: [`ClientShellEndpoint::reach`] has such a machine as away.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::endpoints::ClientShellEndpoint;
use super::*;
use crate::client::endpoint::{ProfileId, SavedSshEndpoint};
use crate::protocol::endpoint::{EndpointSnapshot, SessionFacts};

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 8 << 20;
/// What changes meanwhile waits for so long.
const PAUSE: Duration = Duration::from_secs(60);

#[derive(Serialize, Deserialize)]
struct Kept {
    version: u32,
    seen_ms: u64,
    target: String,
    session: String,
    snapshot: EndpointSnapshot,
}

/// A machine as it was.
pub(super) struct Seen {
    pub(super) at: Instant,
    pub(super) snapshot: Box<ClientShellSnapshot>,
    pub(super) facts: Option<SessionFacts>,
}

#[derive(Default)]
pub(super) struct LastSeen {
    /// When each was written, and whether it was there then.
    written: HashMap<ClientEndpointId, (Instant, bool)>,
}

/// Each local server has machines of its own, so each has a folder.
fn folder(preferences: &Path) -> PathBuf {
    preferences.with_extension("machines")
}

fn file(preferences: &Path, id: &ProfileId) -> PathBuf {
    folder(preferences).join(format!("{id}.json"))
}

/// None for a file that is damaged, or about another computer: it is as if there was none.
pub(super) fn read(preferences: &Path, profile: &SavedSshEndpoint) -> Option<Seen> {
    let path = file(preferences, &profile.id);
    let about = std::fs::metadata(&path).ok()?;
    if !about.is_file() || about.len() > MAX_BYTES {
        return None;
    }
    let kept: Kept = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    if kept.version != VERSION || kept.target != profile.target || kept.session != profile.session {
        return None;
    }
    let ago = crate::app::local_unix_ms().saturating_sub(kept.seen_ms);
    let now = Instant::now();
    Some(Seen {
        // Some systems have no time before their start.
        at: now.checked_sub(Duration::from_millis(ago)).unwrap_or(now),
        snapshot: Box::new(kept.snapshot.core),
        facts: kept.snapshot.session_facts,
    })
}

/// Whole or not at all. What is lost when the power goes is a damaged file, so nobody waits for the
/// disk.
fn write(path: &Path, kept: &Kept) -> std::io::Result<()> {
    let content = serde_json::to_vec(kept)?;
    if content.len() as u64 > MAX_BYTES {
        return Err(std::io::ErrorKind::FileTooLarge.into());
    }
    let parent = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(parent)?;
    let beside = path.with_extension(format!("{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&beside);
    let written = crate::platform::create_private_state_file(&beside)
        .and_then(|mut file| file.write_all(&content))
        .and_then(|()| crate::platform::replace_file(&beside, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    written
}

impl ClientShellState {
    /// Writes what is new, seldom, and what it was when a machine goes away or the window ends.
    pub(crate) fn keep_last_seen(&mut self, now: Instant, ends: bool) {
        let Some(preferences) = self.config.preferences_path.as_deref() else {
            return;
        };
        for endpoint in &mut self.endpoints {
            let ClientEndpointId::Ssh(id) = &endpoint.endpoint_id else {
                continue;
            };
            if endpoint.is_remembered || endpoint.status == ClientEndpointStatus::Disabled {
                continue;
            }
            let (Some(snapshot), Some(target)) =
                (endpoint.snapshot.as_deref(), self.machine_targets.get(&endpoint.endpoint_id))
            else {
                continue;
            };
            let is_there = endpoint.reach() == ClientEndpointStatus::Online;
            let is_due = match self.last_seen.written.get(&endpoint.endpoint_id) {
                None => true,
                Some((_, true)) if !is_there || ends => true,
                Some((at, _)) => is_there && endpoint.is_news && now.saturating_duration_since(*at) >= PAUSE,
            };
            if !is_due {
                continue;
            }
            let ago = endpoint.away_since.map_or(Duration::ZERO, |since| since.elapsed());
            let kept = Kept {
                version: VERSION,
                seen_ms: crate::app::local_unix_ms().saturating_sub(ago.as_millis() as u64),
                target: target.clone(),
                session: endpoint.session.clone().unwrap_or_default(),
                snapshot: shown(snapshot, endpoint),
            };
            if let Err(error) = write(&file(preferences, id), &kept) {
                tracing::debug!("what a machine showed last is not kept: {:?}", error.kind());
            }
            endpoint.is_news = false;
            self.last_seen.written.insert(endpoint.endpoint_id.clone(), (now, is_there));
        }
    }

    pub(crate) fn forget_removed_machines(&self, machines: &[SavedSshEndpoint]) {
        self.config.forget_removed_machines(machines);
    }
}

impl ClientShellConfig {
    /// Only for a list that core gave: one that could not be read says nothing about what is gone.
    pub(crate) fn forget_removed_machines(&self, machines: &[SavedSshEndpoint]) {
        let Some(preferences) = self.preferences_path.as_deref() else {
            return;
        };
        let known: Vec<_> = machines.iter().map(|machine| machine.id.to_string()).collect();
        for file in std::fs::read_dir(folder(preferences)).into_iter().flatten().flatten() {
            let name = file.file_name();
            let name = name.to_string_lossy();
            if !known.iter().any(|id| name.starts_with(id.as_str())) {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
}

/// Without what only counts while the machine is there.
fn shown(snapshot: &ClientShellSnapshot, endpoint: &ClientShellEndpoint) -> EndpointSnapshot {
    let core = ClientShellSnapshot {
        config_diagnostic: None,
        server_keybindings_toml: None,
        commands: Vec::new(),
        ..snapshot.clone()
    };
    let facts = endpoint.facts.as_deref().map(|facts| SessionFacts {
        notice: None,
        installed_agents: None,
        line_lost: false,
        ..facts.clone()
    });
    EndpointSnapshot { core, session_facts: facts }
}
