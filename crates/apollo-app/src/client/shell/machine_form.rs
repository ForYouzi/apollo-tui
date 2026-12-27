//! The fields of a machine's address: for a new machine, or to change a saved one.
use super::*;
use crate::remote::{Address, BadPart, SshDefaults, TypedMachine};

pub(super) const HOST: usize = 0;
pub(super) const USER: usize = 1;
pub(super) const PORT: usize = 2;
pub(super) const NAME: usize = 3;
pub(super) const LABELS: [&str; 4] = ["Host", "User", "Port", "Name"];

/// The saved machine that the form changes.
#[derive(Clone, Debug)]
pub(super) struct Edited {
    pub(super) id: ClientEndpointId,
    pub(super) target: String,
    pub(super) label: String,
}

#[derive(Debug, Default)]
pub(super) struct Form {
    pub(super) edited: Option<Edited>,
    pub(super) fields: [TextEditor; 4],
    pub(super) on: usize,
    /// Enter was refused, so an empty field is a mistake too.
    pub(super) tried: bool,
    defaults: Option<SshDefaults>,
}

/// What a correct form asks for. `None` leaves the name to Apollo.
#[derive(Debug, PartialEq)]
pub(super) struct Filled {
    pub(super) address: Address,
    pub(super) target: String,
    pub(super) label: Option<String>,
}

/// A field and what is wrong with it.
pub(super) type Mistake = (usize, &'static str);

impl Form {
    pub(super) fn new(target: &str, label: &str, edited: Option<Edited>) -> Self {
        let mut form = Self {
            edited,
            ..Self::default()
        };
        match Address::parse(target) {
            Ok(address) => form.fill(&address),
            Err(_) => form.fields[HOST] = target.into(),
        }
        form.fields[NAME] = label.into();
        // A known host needs only its user checked.
        form.on = if target.is_empty() { HOST } else { USER };
        form
    }

    fn fill(&mut self, address: &Address) {
        self.fields[HOST] = address.host.as_str().into();
        if let Some(user) = &address.user {
            self.fields[USER] = user.as_str().into();
        }
        if let Some(port) = address.port {
            self.fields[PORT] = port.to_string().as_str().into();
        }
    }

    /// Spreads `you@host:2222` or an `ssh` command in the host field over the fields.
    pub(super) fn spread_host(&mut self) {
        if let TypedMachine::Target(target) = crate::remote::typed_machine(&self.fields[HOST]) {
            if let Ok(address) = Address::parse(&target) {
                self.fill(&address);
            }
        }
    }

    /// The host whose SSH settings the form still needs.
    pub(super) fn wants_defaults(&self) -> Option<&str> {
        let host = self.fields[HOST].trim();
        (!host.is_empty() && self.defaults().is_none()).then_some(host)
    }

    pub(super) fn set_defaults(&mut self, defaults: SshDefaults) -> bool {
        let wanted = defaults.host == self.fields[HOST].trim();
        if wanted {
            self.defaults = Some(defaults);
        }
        wanted
    }

    /// What SSH uses for this host by itself, when that is known.
    pub(super) fn defaults(&self) -> Option<&SshDefaults> {
        let host = self.fields[HOST].trim();
        self.defaults.as_ref().filter(|defaults| defaults.host == host)
    }

    fn address(&self) -> Result<Address, Mistake> {
        let mut parts = [HOST, USER, PORT].map(|field| self.fields[field].trim().to_owned());
        match crate::remote::typed_machine(&parts[HOST]) {
            TypedMachine::Refused(reason) => return Err((HOST, reason)),
            TypedMachine::Target(target) => {
                let address = Address::parse(&target).map_err(|reason| (HOST, reason))?;
                parts[HOST] = address.host;
                parts[USER] = address.user.unwrap_or(std::mem::take(&mut parts[USER]));
                if let Some(port) = address.port {
                    parts[PORT] = port.to_string();
                }
            }
            TypedMachine::None => {}
        }
        let [host, user, port] = &parts;
        Address::from_parts(host, user, port).map_err(|wrong| match wrong {
            BadPart::Host(reason) => (HOST, reason),
            BadPart::User(reason) => (USER, reason),
            BadPart::Port(reason) => (PORT, reason),
        })
    }

    pub(super) fn filled(&self) -> Result<Filled, Mistake> {
        let address = self.address()?;
        let target = address.target().map_err(|reason| (PORT, reason))?;
        let label = self.fields[NAME].trim();
        if label.len() > crate::client::endpoint::MAX_LABEL_BYTES {
            return Err((NAME, "This name is too long"));
        }
        if label.is_empty() && self.edited.is_some() {
            return Err((NAME, "Give it a name"));
        }
        Ok(Filled {
            address,
            target,
            label: (!label.is_empty()).then(|| label.to_owned()),
        })
    }

    /// Whether saving needs a new connection.
    pub(super) fn moves(&self, filled: &Filled) -> bool {
        self.edited
            .as_ref()
            .is_none_or(|edited| !crate::remote::same_target(&edited.target, &filled.target))
    }

    /// A mistake to show now; an empty field is one only after Enter.
    pub(super) fn shown_mistake(&self, checked: &Result<Filled, Mistake>) -> Option<Mistake> {
        let (field, reason) = *checked.as_ref().err()?;
        (self.tried || !self.fields[field].trim().is_empty()).then_some((field, reason))
    }

    pub(super) fn step(&mut self, back: bool) {
        let last = LABELS.len();
        self.on = (self.on + if back { last - 1 } else { 1 }) % last;
    }
}
