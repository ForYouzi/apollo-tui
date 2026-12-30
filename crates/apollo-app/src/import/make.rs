//! Puts the plan of an import on core.
//!
//! An import can be cut short at each of its calls: it dies, or an answer is lost, or core
//! starts again. These are the states of a terminal that it makes. `tests.rs` cuts every one
//! of them.
//!
//! | From | To | On disk then | Who may go on | Who may end the program |
//! |---|---|---|---|---|
//! | nothing | started | a terminal with `tui.import`, and `tui.import.run` of this import | this import | this import |
//! | started | parked | the same terminal, without a program | this import | this import |
//! | parked | told | the documents of its agent | this import | this import |
//! | told | placed | the layout has the panes and `imported`, in one write | every window | who closes the pane |
//! | placed | labelled | the label `apollo.pane` | every import | who closes the pane |
//!
//! - Nobody sees a terminal before it is placed, and a placed one has no program: a window
//!   brings it back as after a restart. So nothing that a person started is ended here.
//! - Only this import places its terminals, and only this import ends them. It looks into the
//!   layout first, and ends nothing while its own write may still arrive.
//! - When core starts again with an older layout, this import writes it once more. After the
//!   import is over, a repair gives the labelled ones a place, as with every pane.
//! - What `imported` doesn't have is made again. Terminals of an import that was cut short
//!   before that stay, and the next one tells about them.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{json, Value};

use super::plan::{NewTerminal, Plan};
use crate::shared::conversation;
use crate::shared::layout::{Layout, DOCUMENT as LAYOUT};
use crate::shared::lease::{give_back, Holder};
use crate::shared::repair::{self, DETACHED_LABEL, PANE_LABEL};
use crate::shared::sync::{Clock, SetError, Store};

/// Which workspace or agent of which old session a terminal was made for.
const LABEL: &str = "tui.import";
/// The import that made it.
const RUN_LABEL: &str = "tui.import.run";
/// In the layout: `{<old session>: {<old id>: <new id>}}`, also of what was closed since.
const IMPORTED: &str = "imported";
const NAMES: &str = "tui.names";
/// One import at a time.
const LEASE: &str = "import";
const TRIES: usize = 8;
const PAUSE_MS: u64 = 100;
const BUSY: &str = "the layout is being changed by others; try again";

/// Core, as far as an import needs it.
pub(super) trait Host: Store + Clock {
    /// Starts the shell of a pane, and gives its terminal.
    fn run(
        &self,
        new: &NewTerminal,
        labels: BTreeMap<&'static str, String>,
    ) -> Result<String, String>;
    /// Ends the programs. The terminals wait.
    fn park(&self, terminals: &[&str]) -> Result<(), String>;
    /// An empty value takes a label away.
    fn label(&self, terminal: &str, labels: BTreeMap<&'static str, String>) -> Result<(), String>;
    fn list(&self) -> Result<Vec<Value>, String>;
    /// Ends the program, if there is one, and removes the terminal.
    fn end(&self, terminal: &str);
}

/// What imports of this session made before.
pub(super) fn imported(layout: &Layout, session: &str) -> HashSet<String> {
    let made = layout.extra.get(IMPORTED).map(|all| &all[session]);
    made.and_then(Value::as_object)
        .into_iter()
        .flat_map(|made| made.keys().cloned())
        .collect()
}

pub(super) fn layout<H: Host>(host: &H) -> Result<(Layout, u64), String> {
    let (value, version) = host.get(LAYOUT)?;
    let layout = Layout::read(value).map_err(|error| error.to_string())?;
    Ok((layout, version))
}

/// Changes a document until nobody else wrote in between.
pub(super) fn change<H: Host>(
    host: &H,
    name: &str,
    change: impl Fn(&mut Value),
) -> Result<(), String> {
    let mut why = String::new();
    for _ in 0..TRIES {
        let (mut value, version) = host.get(name)?;
        if !value.is_object() {
            value = json!({});
        }
        change(&mut value);
        why = match host.set(name, value, version, &[]) {
            Ok(_) => return Ok(()),
            Err(SetError::Conflict) => format!("{name} is being changed by others; try again"),
            Err(SetError::Failed(why)) => why,
        };
        host.sleep_ms(PAUSE_MS);
    }
    Err(why)
}

enum Place {
    /// The layout has them.
    Here,
    /// Somebody else used the ids or made the same.
    Taken,
}

pub(super) struct Maker<'a, H: Host> {
    host: &'a H,
    session: &'a str,
    /// The old server has ended, so its agents can go on here.
    resumes: bool,
    me: &'a str,
    lease: RefCell<Holder>,
}

impl<H: Host> Drop for Maker<'_, H> {
    fn drop(&mut self) {
        give_back(self.host, self.lease.borrow().document(), self.me);
    }
}

impl<'a, H: Host> Maker<'a, H> {
    /// Fails while another import runs. `me` is a name that no other import has.
    pub(super) fn new(
        host: &'a H,
        session: &'a str,
        resumes: bool,
        me: &'a str,
    ) -> Result<Self, String> {
        let maker = Self {
            host,
            session,
            resumes,
            me,
            lease: RefCell::new(Holder::new(LEASE, me)),
        };
        maker.go_on().map(|()| maker)
    }

    /// Keeps the lease. Whoever lost it, after a long sleep, stops.
    fn go_on(&self) -> Result<(), String> {
        let mut lease = self.lease.borrow_mut();
        for _ in 0..TRIES {
            if lease.keep(self.host, self.host) && lease.may_act(self.host) {
                return Ok(());
            }
            self.host.sleep_ms(PAUSE_MS);
            lease.look_again();
        }
        Err("another import is running; try again in a minute".into())
    }

    /// Makes what `plan` says for the layout at that time, and gives it. The flag tells whether
    /// the layout was empty.
    pub(super) fn make(&self, plan: impl Fn(&Layout) -> Plan) -> Result<(Plan, bool), String> {
        for _ in 0..TRIES {
            let (before, _) = layout(self.host)?;
            let plan = plan(&before);
            if plan.is_empty() {
                return Ok((plan, false));
            }
            let terminals = self.stage(&plan).inspect_err(|_| self.discard())?;
            if self.show(&plan, &terminals)? {
                return Ok((plan, before.workspaces.is_empty()));
            }
            // Somebody made a workspace meanwhile, so the ids are other ones.
            self.discard();
        }
        Err(BUSY.into())
    }

    /// Everything that must be there before the layout names the terminals.
    fn stage(&self, plan: &Plan) -> Result<HashMap<String, String>, String> {
        let mut terminals = HashMap::new();
        for new in &plan.terminals {
            self.go_on()?;
            let labels = BTreeMap::from([
                (LABEL, format!("{}/{}", self.session, new.from)),
                (RUN_LABEL, self.me.to_owned()),
            ]);
            terminals.insert(new.key.clone(), self.host.run(new, labels)?);
        }
        self.go_on()?;
        let all: Vec<&str> = terminals.values().map(String::as_str).collect();
        self.host.park(&all)?;
        for new in &plan.terminals {
            self.go_on()?;
            self.tell_about_agent(&terminals[&new.key], new)?;
        }
        Ok(terminals)
    }

    /// What is known about the agent of a pane, as the agent itself would have told it.
    fn tell_about_agent(&self, terminal: &str, new: &NewTerminal) -> Result<(), String> {
        if self.resumes && (new.session.is_some() || new.resume.is_some()) {
            change(self.host, &conversation::document(terminal), |value| {
                value["terminal"] = json!(terminal);
                value["incarnation"] = json!(0);
                value["session"] = json!(new.session.as_ref().map(|session| json!({
                    "kind": session.session_ref.kind,
                    "value": session.session_ref.value,
                    "source": session.source,
                    "agent": session.agent,
                })));
                if let Some(resume) = &new.resume {
                    value["resume"] = json!({
                        "source": resume.source, "agent": resume.agent, "argv": resume.argv,
                    });
                }
                // Without them no agent comes back.
                conversation::note_options(value, Some(new.start.clone()));
            })?;
        }
        if let Some(name) = &new.name {
            // It is there again as soon as such an agent runs in the pane.
            change(self.host, NAMES, |value| {
                let mut entry = json!({"name": name.name, "kind": name.kind});
                if let Some(session) = &name.session {
                    entry["session"] = json!(session);
                }
                value["dormant"][terminal] = entry;
            })?;
        }
        Ok(())
    }

    /// Puts the terminals into the layout. False when the plan doesn't fit any more.
    fn show(&self, plan: &Plan, terminals: &HashMap<String, String>) -> Result<bool, String> {
        let mut shown = false;
        for _ in 0..TRIES {
            let mut unsure = false;
            match self.place(plan, terminals, &mut unsure) {
                Ok(Place::Here) => {}
                // A person closed them already.
                Ok(Place::Taken) if shown => return Ok(true),
                Ok(Place::Taken) => return Ok(false),
                // They are there, only the last look failed.
                Err(_) if shown => return Ok(true),
                Err(why) => {
                    if !unsure {
                        self.discard();
                    }
                    return Err(why);
                }
            }
            shown = true;
            if let Err(error) = self.label_panes() {
                tracing::warn!(%error, "the next import labels the imported panes");
            }
            // A core that started again can have the layout from before.
            if layout(self.host).is_ok_and(|(now, _)| has_any(&now, terminals)) {
                return Ok(true);
            }
        }
        Err(BUSY.into())
    }

    /// Writes the layout until the outcome is known. `unsure` tells whether a write that got no
    /// answer may still arrive.
    fn place(
        &self,
        plan: &Plan,
        terminals: &HashMap<String, String>,
        unsure: &mut bool,
    ) -> Result<Place, String> {
        let mut why = BUSY.to_owned();
        let mut sent = None;
        for _ in 0..TRIES {
            let (mut layout, version) = layout(self.host)?;
            if sent != Some(version) {
                // A write with an older version can't get in any more.
                *unsure = false;
            }
            if has_any(&layout, terminals) {
                return Ok(Place::Here);
            }
            let made = imported(&layout, self.session);
            let free = |id: &String| {
                crate::workspace::public_workspace_number(id)
                    .is_none_or(|number| number >= layout.next_ws)
            };
            if plan.made.keys().any(|from| made.contains(from))
                || !plan.spaces.iter().all(|space| free(&space.id))
            {
                return Ok(Place::Taken);
            }
            self.go_on()?;
            plan.put_into(&mut layout, terminals);
            let all = layout.extra.entry(IMPORTED).or_insert_with(|| json!({}));
            for (from, id) in &plan.made {
                all[self.session][from] = json!(id);
            }
            let value = serde_json::to_value(&layout).map_err(|error| error.to_string())?;
            match self.host.set(LAYOUT, value, version, &[]) {
                Ok(_) => return Ok(Place::Here),
                Err(SetError::Conflict) => {}
                Err(SetError::Failed(error)) => {
                    *unsure = true;
                    sent = Some(version);
                    why = error;
                }
            }
            self.host.sleep_ms(PAUSE_MS);
        }
        Err(why)
    }

    /// Labels every imported pane that has no label yet, also of an import before this one.
    pub(super) fn label_panes(&self) -> Result<(), String> {
        let (layout, _) = layout(self.host)?;
        let unlabelled: HashSet<String> = self
            .host
            .list()?
            .iter()
            .filter(|record| record["labels"][LABEL].is_string())
            .filter(|record| {
                let labels = &record["labels"];
                labels[PANE_LABEL].is_null() && labels[DETACHED_LABEL].is_null()
            })
            .filter_map(|record| Some(record["address"].as_str()?.to_owned()))
            .collect();
        for (terminal, labels) in repair::label_changes(&Layout::default(), &layout) {
            if unlabelled.contains(terminal.as_str()) {
                let labels = labels
                    .into_iter()
                    .map(|(name, value)| (name, value.unwrap_or_default()));
                self.host.label(terminal.as_str(), labels.collect())?;
            }
        }
        Ok(())
    }

    /// Ends what this import started and nothing shows, also when core's answer was lost.
    fn discard(&self) {
        let ended = self.host.list().and_then(|list| {
            let (layout, _) = layout(self.host)?;
            for record in &list {
                let mine = record["labels"][RUN_LABEL] == self.me;
                let terminal = record["address"].as_str().unwrap_or_default();
                if mine && !is_named(&layout, terminal) {
                    self.host.end(terminal);
                }
            }
            Ok(())
        });
        if let Err(error) = ended {
            tracing::warn!(%error, "terminals of this import are left");
        }
    }

    /// Terminals of imports that were cut short, which nothing shows, and whether each one has a
    /// program. No import runs now, but nobody knows what a person did with them.
    pub(super) fn left_behind(&self) -> Result<Vec<(String, bool)>, String> {
        let list = self.host.list()?;
        let (layout, _) = layout(self.host)?;
        Ok(list
            .iter()
            .filter(|record| {
                record["labels"][LABEL].is_string() && record["labels"][RUN_LABEL] != self.me
            })
            .filter_map(|record| {
                let terminal = record["address"].as_str()?;
                // One of another machine is in the layout there.
                let left = !terminal.contains('/') && !is_named(&layout, terminal);
                left.then(|| (terminal.to_owned(), record["waiting"] != true))
            })
            .collect())
    }
}

fn has_any(layout: &Layout, terminals: &HashMap<String, String>) -> bool {
    let named = layout.terminals();
    terminals
        .values()
        .any(|terminal| named.contains(terminal.as_str()))
}

fn is_named(layout: &Layout, terminal: &str) -> bool {
    layout.terminals().contains(terminal) || layout.closing.contains_key(terminal)
}
