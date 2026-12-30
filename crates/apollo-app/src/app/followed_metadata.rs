//! What programs report about terminals and workspaces. The documents say it, and this process
//! shows it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::App;
use crate::events::AppEvent;
use crate::metadata_tokens::{accept_sequence, sequence_is_fresh, MetadataTokens};
use crate::shared::agents;
use crate::shared::metadata::{self, Metadata};
use crate::shared::sync::{Clock, SetError, SystemClock};
use crate::terminal::{MetadataLimit, TerminalId, TerminalState};

const TRIES: usize = 8;

type Patch = HashMap<String, Option<String>>;

/// Takes over the tokens of a report. None when it is too late, else whether one changed.
fn take_tokens(
    tokens: &mut MetadataTokens,
    sequences: &mut HashMap<String, u64>,
    source: &str,
    seq: Option<u64>,
    patch: &Patch,
    ttl: Option<Duration>,
) -> Result<Option<bool>, MetadataLimit> {
    if !sequence_is_fresh(sequences, source, seq) {
        return Ok(None);
    }
    if tokens.key_count_after_patch(patch) > super::MAX_METADATA_TOKEN_KEYS_PER_RESOURCE {
        return Err(MetadataLimit::Tokens);
    }
    match accept_sequence(sequences, source, seq) {
        Ok(true) => Ok(Some(tokens.patch(patch.clone(), ttl, Instant::now()))),
        Ok(false) => Ok(None),
        Err(()) => Err(MetadataLimit::Sources),
    }
}

impl App {
    /// Takes over a report about a terminal. True when a token changed and the caller has to tell
    /// about it.
    pub(super) fn hear_metadata(
        &mut self,
        id: &TerminalId,
        source: &str,
        take: impl Fn(&mut TerminalState) -> Result<Option<bool>, MetadataLimit>,
        presentation: impl Fn() -> Option<AppEvent>,
    ) -> Result<bool, MetadataLimit> {
        if self.on_core.is_none() {
            let Some(terminal) = self.state.terminals.get_mut(id) else {
                return Ok(false);
            };
            let Some(changed) = take(terminal)? else {
                return Ok(false);
            };
            if let Some(event) = presentation() {
                self.handle_internal_event(event);
            }
            return Ok(changed);
        }
        self.recognize_agent(id);
        self.wait_for_turn(&metadata::of_terminal(id.as_str()), source);
        let mut taken = Ok(None);
        self.change_metadata(id, source, |terminal| {
            taken = take(terminal);
            if let (Ok(Some(_)), Some(event)) = (&taken, presentation()) {
                terminal.hear(event);
            }
        });
        taken.map(|_| false)
    }

    /// The same for a workspace.
    pub(super) fn change_workspace_metadata(
        &mut self,
        index: usize,
        source: &str,
        seq: Option<u64>,
        patch: &Patch,
        ttl: Option<Duration>,
    ) -> Result<bool, MetadataLimit> {
        let Some(workspace) = self.state.workspaces.get_mut(index) else {
            return Ok(false);
        };
        if self.on_core.is_none() {
            return take_tokens(
                &mut workspace.metadata_tokens,
                &mut workspace.metadata_token_sequences,
                source,
                seq,
                patch,
                ttl,
            )
            .map(|changed| changed == Some(true));
        }
        let of = workspace.id.clone();
        let name = metadata::of_workspace(&of);
        self.wait_for_turn(&name, source);
        for round in 0..TRIES {
            if round > 0 {
                SystemClock.sleep_ms(5 + SystemClock.random() % 40);
                self.read_metadata(&name);
            }
            let (mut next, version) = self.metadata(&name);
            next.of.clone_from(&of);
            next.tokens.expire_at(Instant::now());
            let mut sequences = next.seq.into_iter().collect();
            if take_tokens(&mut next.tokens, &mut sequences, source, seq, patch, ttl)?.is_none() {
                break;
            }
            next.seq = sequences.into_iter().collect();
            next.note_write(source, SystemClock.now_ms());
            match self.write_metadata(&name, &next, version) {
                Ok(()) => {
                    crate::logging::works("metadata");
                    break;
                }
                Err(SetError::Conflict) => {}
                Err(SetError::Failed(_)) => {
                    crate::logging::failing!(
                        "metadata",
                        "what a script said about a space or pane was not saved"
                    );
                    break;
                }
            }
        }
        self.follow_workspaces();
        Ok(false)
    }

    /// Lets the source of a report write only so often.
    fn wait_for_turn(&mut self, name: &str, source: &str) {
        for _ in 0..TRIES {
            let wait = self
                .metadata(name)
                .0
                .wait_ms(source, SystemClock.now_ms());
            if wait == 0 {
                return;
            }
            SystemClock.sleep_ms(wait);
            self.read_metadata(name);
        }
    }

    pub(super) fn metadata(&self, name: &str) -> (Metadata, u64) {
        self.on_core
            .as_ref()
            .and_then(|on| on.agents.metadata.get(name).cloned())
            .unwrap_or_default()
    }

    pub(super) fn read_metadata(&mut self, name: &str) -> Option<String> {
        let (value, version) = self.store()?.get(name).ok()?;
        let agents = &mut self.on_core.as_mut()?.agents;
        if value.is_null() {
            return agents.metadata.remove(name).map(|(metadata, _)| metadata.of);
        }
        let metadata: Metadata = agents::read(name, value);
        let of = metadata.of.clone();
        agents.metadata.insert(name.to_owned(), (metadata, version));
        Some(of)
    }

    pub(super) fn write_metadata(
        &mut self,
        name: &str,
        metadata: &Metadata,
        version: u64,
    ) -> Result<(), SetError> {
        let store = self
            .store()
            .ok_or_else(|| SetError::Failed("not on core".into()))?;
        let value = serde_json::to_value(metadata)
            .map_err(|error| SetError::Failed(error.to_string()))?;
        let version = store.set(name, value.clone(), version, &[])?;
        if let Some(on) = &mut self.on_core {
            // As the document has it, so that reading it again changes nothing.
            let written = agents::read(name, value);
            on.agents.metadata.insert(name.to_owned(), (written, version));
        }
        Ok(())
    }

    /// Something else wrote about a terminal or a workspace.
    pub(super) fn hear_metadata_document(&mut self, name: &str) {
        let Some(of) = self.read_metadata(name) else {
            return;
        };
        if name == metadata::of_terminal(&of) {
            self.follow_agent(&TerminalId::of_core(&of));
        } else {
            self.follow_workspaces();
        }
    }

    /// Brings what is known about the workspaces into the state.
    pub(super) fn follow_workspaces(&mut self) {
        let Some(on) = &self.on_core else { return };
        let now = Instant::now();
        let mut changed = Vec::new();
        for (index, workspace) in self.state.workspaces.iter_mut().enumerate() {
            let name = metadata::of_workspace(&workspace.id);
            let nothing = Metadata::default();
            let metadata = on.agents.metadata.get(&name).map_or(&nothing, |(it, _)| it);
            workspace.metadata_token_sequences = metadata.seq.clone().into_iter().collect();
            if workspace.metadata_tokens.follow(&metadata.tokens, now) {
                changed.push(index);
            }
        }
        if changed.is_empty() {
            return;
        }
        self.telling_only_here(|app| {
            for index in changed {
                app.emit_workspace_token_updated(index);
            }
        });
        self.sync_agent_metadata_deadline();
        self.render_dirty.request_generic();
        self.render_notify.notify_one();
    }

    /// Removes the documents about terminals and workspaces that are gone.
    pub(super) fn forget_gone_metadata(&mut self) {
        let (Some(store), Some(on)) = (self.store(), &self.on_core) else {
            return;
        };
        let (layout, _) = on.shared.layout();
        for (name, (metadata, version)) in &on.agents.metadata {
            let exists = if *name == metadata::of_terminal(&metadata.of) {
                on.agents.record(&metadata.of).is_some() || layout.remembers(&metadata.of)
            } else {
                layout.remembers_workspace(&metadata.of)
            };
            if !exists {
                let _ = store.set(name, Value::Null, *version, &[]);
            }
        }
    }
}
