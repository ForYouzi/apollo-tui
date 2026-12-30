//! The machines beside this one, as the window shows them, and which one it showed last. The list
//! is core's; the window keeps only the choice.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::ProfileId;
use crate::core::machines::{self, Machine};
use crate::core::Core;

const SELECTION_VERSION: u32 = 1;
const MAX_SELECTION_BYTES: u64 = 64 * 1024;
pub(crate) const MAX_LABEL_BYTES: usize = machines::NAME_LENGTH;
static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SavedSshEndpoint {
    pub(crate) id: ProfileId,
    pub(crate) label: String,
    pub(crate) target: String,
    pub(crate) session: String,
    pub(crate) enabled: bool,
}

impl SavedSshEndpoint {
    #[cfg(test)]
    pub(crate) fn new(
        label: impl Into<String>,
        target: impl Into<String>,
        session: impl Into<String>,
    ) -> Result<Self, String> {
        Ok(Self {
            id: ProfileId::generate(),
            label: label.into(),
            target: target.into(),
            session: session.into(),
            enabled: true,
        })
    }

    /// `None` for a device of a network, which has another kind of id.
    pub(crate) fn of(machine: &Machine) -> Option<Self> {
        Some(Self {
            id: ProfileId::parse(machine.id.as_str()).ok()?,
            label: machine.name.clone(),
            target: machine.target.clone(),
            session: machine
                .session
                .clone()
                .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned()),
            enabled: !machine.paused,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct EndpointCatalog {
    pub(crate) selected_profile: Option<ProfileId>,
    pub(crate) ssh: Vec<SavedSshEndpoint>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EndpointSelection {
    version: u32,
    selected_profile: Option<ProfileId>,
}

impl EndpointCatalog {
    pub(crate) fn load(core: &Core) -> Result<Self, String> {
        let mut catalog = Self {
            selected_profile: None,
            ssh: Self::load_profiles(core)?,
        };
        let path = selection_path();
        match load_selection_from_path(&path) {
            Ok(Some(selection)) => {
                if let Some(selected) = selection.selected_profile {
                    if !catalog.select_ssh(&selected) {
                        tracing::debug!("the machine shown last is gone or off: showing this one");
                    }
                }
            }
            Ok(None) => {}
            Err(_) => tracing::error!(
                "cannot read which machine was shown last: {} is damaged",
                path.display()
            ),
        }
        Ok(catalog)
    }

    pub(crate) fn load_profiles(core: &Core) -> Result<Vec<SavedSshEndpoint>, String> {
        let machines = machines::list(core).map_err(|error| error.message)?;
        Ok(machines.iter().filter_map(SavedSshEndpoint::of).collect())
    }

    pub(in crate::client) fn store_selection_to_path(&self, path: &Path) -> Result<(), String> {
        let content = serde_json::to_vec_pretty(&EndpointSelection {
            version: SELECTION_VERSION,
            selected_profile: self.selected_profile.clone(),
        })
        .map_err(|error| format!("failed to encode endpoint selection: {error}"))?;
        store_private_json(path, &content, "endpoint selection")
    }

    #[cfg(test)]
    pub(crate) fn add_ssh(
        &mut self,
        label: impl Into<String>,
        target: impl Into<String>,
        session: impl Into<String>,
    ) -> Result<ProfileId, String> {
        let profile = SavedSshEndpoint::new(label, target, session)?;
        let id = profile.id.clone();
        self.ssh.push(profile);
        Ok(id)
    }

    pub(crate) fn select_local(&mut self) {
        self.selected_profile = None;
    }

    pub(crate) fn select_endpoint(&mut self, endpoint_id: &super::ClientEndpointId) -> bool {
        match endpoint_id {
            super::ClientEndpointId::Local => {
                self.select_local();
                true
            }
            super::ClientEndpointId::Ssh(profile_id) => self.select_ssh(profile_id),
        }
    }

    pub(crate) fn select_ssh(&mut self, id: &ProfileId) -> bool {
        if !self
            .ssh
            .iter()
            .any(|profile| &profile.id == id && profile.enabled)
        {
            return false;
        }
        self.selected_profile = Some(id.clone());
        true
    }

    pub(crate) fn has_enabled_ssh(&self) -> bool {
        self.ssh.iter().any(|profile| profile.enabled)
    }
}

fn load_selection_from_path(path: &Path) -> Result<Option<EndpointSelection>, String> {
    let content = match std::fs::read(path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("failed to read endpoint selection: {error}")),
    };
    if content.len() as u64 > MAX_SELECTION_BYTES {
        return Err("endpoint selection exceeds the storage limit".into());
    }
    let selection: EndpointSelection = serde_json::from_slice(&content)
        .map_err(|error| format!("stored endpoint selection is invalid: {error}"))?;
    if selection.version != SELECTION_VERSION {
        return Err(format!(
            "unsupported endpoint selection version {}; expected {SELECTION_VERSION}",
            selection.version
        ));
    }
    Ok(Some(selection))
}

pub(super) fn store_private_json(
    path: &Path,
    content: &[u8],
    description: &str,
) -> Result<(), String> {
    if content.len() as u64 > MAX_SELECTION_BYTES {
        return Err(format!("{description} exceeds the storage limit"));
    }
    let parent = path
        .parent()
        .ok_or_else(|| format!("invalid {description} path: {}", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("failed to create {description} directory: {error}"))?;
    if let Ok(metadata) = std::fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(format!(
                "refusing to replace {description} through a non-file path"
            ));
        }
    }

    let sequence = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
    let temp_path = parent.join(format!(".endpoints-{}-{sequence}.tmp", std::process::id()));
    let mut temp = crate::platform::create_private_state_file(&temp_path)
        .map_err(|error| format!("failed to create {description}: {error}"))?;
    if let Err(error) = temp.write_all(content).and_then(|()| temp.sync_all()) {
        drop(temp);
        let _ = std::fs::remove_file(&temp_path);
        return Err(format!("failed to write {description}: {error}"));
    }
    drop(temp);
    if let Err(error) = crate::platform::replace_file(&temp_path, path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(format!("failed to activate {description}: {error}"));
    }
    crate::platform::sync_parent_directory(parent)
        .map_err(|error| format!("failed to persist {description} directory: {error}"))
}

pub(in crate::client) fn selection_path() -> PathBuf {
    crate::config::state_dir()
        .join("client")
        .join("endpoint-selection.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_of_core_becomes_a_row_of_the_window() {
        let machine = Machine {
            id: "0123456789abcdef0123456789abcdef".into(),
            name: "box".into(),
            target: "you@box".into(),
            paused: true,
            ..Machine::default()
        };
        let row = SavedSshEndpoint::of(&machine).unwrap();
        assert_eq!((row.label.as_str(), row.session.as_str()), ("box", "default"));
        assert!(!row.enabled);
        let device = Machine {
            id: "not one of ours".into(),
            ..machine
        };
        assert_eq!(SavedSshEndpoint::of(&device), None);
    }

    #[test]
    fn the_choice_of_a_machine_is_kept_and_a_broken_file_is_none() {
        let folder = std::env::temp_dir().join(format!("apollo-choice-{}", std::process::id()));
        let path = folder.join("selection.json");
        let mut catalog = EndpointCatalog::default();
        let id = catalog.add_ssh("Build", "build", "agents").unwrap();
        assert!(catalog.select_ssh(&id));
        catalog.store_selection_to_path(&path).unwrap();
        let kept = load_selection_from_path(&path).unwrap().unwrap();
        assert_eq!(kept.selected_profile, Some(id.clone()));

        catalog.ssh[0].enabled = false;
        assert!(!catalog.select_ssh(&id), "it is off");
        std::fs::write(&path, b"not json").unwrap();
        assert!(load_selection_from_path(&path).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
