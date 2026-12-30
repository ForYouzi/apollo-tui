//! The list of machines: saved ones with their state, and hosts SSH knows.
use super::machine_box::{Ask, MachineBox};
use super::*;
use crate::remote::TypedMachine;

/// What a row stands for. It stays selected while the rows around it change.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Choice {
    Add,
    /// This computer, while another machine is on screen.
    Local,
    Typed(String),
    Refused,
    Saved(ClientEndpointId),
    Host(String),
}

#[derive(Debug)]
pub(super) struct ListRow {
    pub(super) choice: Choice,
    pub(super) name: String,
    pub(super) address: String,
    pub(super) glyph: &'static str,
    /// Always in words too, so nothing depends on the color.
    pub(super) state: String,
    pub(super) color: ratatui::style::Color,
    /// What Enter does.
    pub(super) enter: &'static str,
    /// Whether it can be turned off.
    pub(super) on: bool,
}

pub(super) const THIS_COMPUTER: &str = "this computer";

impl ClientShellState {
    /// The machine this window runs on, while another one is on screen.
    pub(super) fn local_to_return_to(&self) -> Option<&ClientShellEndpoint> {
        let local = &ClientEndpointId::Local;
        let away = &self.active_endpoint_id != local && self.endpoint_is_online(local);
        let mut endpoints = self.endpoints.iter();
        endpoints.find(|endpoint| away && &endpoint.endpoint_id == local)
    }

    pub(super) fn machine_list(&self, view: &MachineBox) -> Vec<ListRow> {
        let query = view.query.trim().to_lowercase();
        let matches = |text: &str| {
            let text = text.to_lowercase();
            query.split_whitespace().all(|word| text.contains(word))
        };
        let palette = &self.config.palette;
        let plain = |choice, glyph, name: String, state: &str, enter| ListRow {
            choice,
            name,
            address: String::new(),
            glyph,
            state: state.into(),
            color: if glyph == "+" { palette.accent } else { palette.red },
            enter,
            on: false,
        };
        let mut rows = Vec::new();
        for endpoint in self.endpoints.iter().filter(|e| !e.endpoint_id.is_local()) {
            let Some(target) = self.machine_targets.get(&endpoint.endpoint_id) else {
                continue;
            };
            let address = crate::remote::shown_target(target);
            if matches(&format!("{} {address}", endpoint.label)) {
                rows.push(self.saved_row(endpoint, address));
            }
        }
        if let Some(ask) = view.asks {
            let could = self.machines_for(ask);
            rows.retain(|row| match &row.choice {
                Choice::Saved(id) => could.contains(id),
                _ => false,
            });
            let local = self.endpoints.iter().find(|e| e.endpoint_id.is_local());
            if let Some(local) = local.filter(|_| ask == Ask::Update) {
                if matches(&format!("{} {THIS_COMPUTER}", local.label)) {
                    let row = self.saved_row(local, THIS_COMPUTER.to_owned());
                    rows.insert(
                        0,
                        ListRow {
                            choice: Choice::Local,
                            ..row
                        },
                    );
                }
            }
            return rows;
        }
        if let Some(endpoint) = self.local_to_return_to() {
            if matches(&format!("{} {THIS_COMPUTER}", endpoint.label)) {
                let row = self.saved_row(endpoint, THIS_COMPUTER.to_owned());
                rows.insert(0, ListRow { choice: Choice::Local, ..row });
            }
        }
        let unsaved = |target: &str| {
            !self
                .machine_targets
                .values()
                .any(|saved| crate::remote::same_machine(target, saved))
        };
        // Typed text that already is a machine in the list needs no row of its own.
        let (typed, bare) = match crate::remote::typed_machine(&view.query) {
            TypedMachine::None => {
                let bare = crate::remote::typed_machine(&format!("ssh {}", view.query.trim()));
                (bare, true)
            }
            typed => (typed, false),
        };
        let typed_row = match typed {
            _ if query.is_empty() => {
                let label = "Add new remote machine".to_owned();
                Some(plain(Choice::Add, "+", label, "", "add"))
            }
            TypedMachine::Target(target) if unsaved(&target) => {
                let name = format!("connect to {}", crate::remote::shown_target(&target));
                Some(plain(Choice::Typed(target), "+", name, "new", "connect"))
            }
            TypedMachine::Target(_) if bare => None,
            TypedMachine::Target(target) => {
                // The address of a saved machine finds it, however it was typed.
                rows = self
                    .endpoints
                    .iter()
                    .filter_map(|endpoint| {
                        let saved = self.machine_targets.get(&endpoint.endpoint_id)?;
                        crate::remote::same_machine(&target, saved)
                            .then(|| self.saved_row(endpoint, crate::remote::shown_target(saved)))
                    })
                    .collect();
                None
            }
            TypedMachine::Refused(reason) if !bare => {
                Some(plain(Choice::Refused, "!", reason.to_owned(), "", ""))
            }
            _ => None,
        };
        for host in self.ssh_hosts.iter().filter(|host| unsaved(host)) {
            let shown = crate::remote::shown_target(host);
            if matches(&shown) {
                rows.push(plain(Choice::Host(host.clone()), " ", shown, "", "set up"));
            }
        }
        if let Some(row) = typed_row {
            // An unfinished name should find a machine first, not add a new one.
            let known = rows.iter().any(|known| match &known.choice {
                Choice::Host(host) => row.choice == Choice::Typed(host.clone()),
                _ => false,
            });
            if !bare || query.is_empty() {
                rows.insert(0, row);
            } else if !known {
                rows.push(row);
            }
        }
        rows
    }

    fn saved_row(&self, endpoint: &ClientShellEndpoint, address: String) -> ListRow {
        let id = &endpoint.endpoint_id;
        let (glyph, state, color) =
            super::endpoints::endpoint_status_presentation(endpoint.status, &self.config.palette);
        let (state, enter) = match endpoint.status {
            ClientEndpointStatus::Online => {
                let agents = endpoint.snapshot.as_ref().map_or(0, |s| s.agents.len());
                let (place, enter) = if id == &self.active_endpoint_id {
                    ("you are here", "stay here")
                } else {
                    (state, "go there")
                };
                let state = match agents {
                    0 => place.to_owned(),
                    1 => format!("1 agent · {place}"),
                    agents => format!("{agents} agents · {place}"),
                };
                (state, enter)
            }
            ClientEndpointStatus::Attention if self.machine_diagnostics.required_for(endpoint) => {
                ("sign in".to_owned(), "sign in")
            }
            ClientEndpointStatus::Attention => ("not connected".to_owned(), "reconnect"),
            // It may wait for an answer that only a person can give.
            ClientEndpointStatus::Connecting | ClientEndpointStatus::Reconnecting => {
                (state.to_owned(), "reconnect")
            }
            ClientEndpointStatus::Disabled => ("off".to_owned(), "turn on"),
        };
        ListRow {
            choice: Choice::Saved(id.clone()),
            name: endpoint.label.clone(),
            address,
            glyph,
            state,
            color,
            enter,
            on: endpoint.status != ClientEndpointStatus::Disabled,
        }
    }
}

/// The selected row: the chosen one, or the most likely one.
pub(super) fn selected_row(view: &MachineBox, rows: &[ListRow]) -> usize {
    let chosen = view.chosen.as_ref();
    chosen
        .and_then(|chosen| rows.iter().position(|row| &row.choice == chosen))
        .or_else(|| {
            let saved = |row: &ListRow| matches!(row.choice, Choice::Saved(_));
            view.query.is_empty().then(|| rows.iter().position(saved))?
        })
        .unwrap_or(0)
}
