//! What a process that goes on does for the hooks of plugins beside its main loop, one after the
//! other: core can need seconds for it right after it started, and a person types meanwhile.

use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use apollo_hooks::{Error, Event, Table};
use serde_json::{json, Value};

use crate::api::schema::InstalledPluginInfo;
use crate::core::{Core, Seen};
use crate::events::{AppEvent, CoreNews};
use crate::plugin_hooks::{Plugins, CLIENT};

/// How long a message of this process has for the way back from core. After that core is asked.
const WAY_BACK: Duration = Duration::from_secs(3);
/// How long the end of this process waits for what is left.
const LAST: Duration = Duration::from_secs(5);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// What happened, for hooks that hear it only now.
pub(super) struct Late {
    pub(super) events: Vec<Event>,
    /// What this process knew when it took these events for ones that no hook is for. `None`: it
    /// did not know.
    pub(super) seen: Option<Seen>,
    /// The message that told all others.
    pub(super) sent: u64,
    /// The version that the layout has if it happened, when that is not known.
    pub(super) unclear: Option<u64>,
}

pub(super) enum Job {
    /// The script gets the hooks of these plugins.
    Set(Vec<InstalledPluginInfo>),
    Note(Late),
    /// How the agent of a terminal is shown, and what hooks hear about that.
    Show(String, Value, Option<Event>),
}

#[derive(Default)]
struct Left {
    jobs: usize,
    sets: usize,
}

#[derive(Default)]
struct State {
    left: Mutex<Left>,
    less: Condvar,
}

impl State {
    fn left(&self) -> MutexGuard<'_, Left> {
        self.left.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn count(&self, job: &Job, more: bool) {
        let mut left = self.left();
        let next = |count: usize| if more { count + 1 } else { count - 1 };
        left.jobs = next(left.jobs);
        if matches!(job, Job::Set(_)) {
            left.sets = next(left.sets);
        }
        self.less.notify_all();
    }

    /// Waits until nothing is left. Without core that would never be.
    fn finish(&self, core: &Core) {
        let end = Instant::now() + LAST;
        let mut left = self.left();
        while left.jobs > 0 && Instant::now() < end && !core.is_away() {
            let waited = self.less.wait_timeout(left, LOOK_AGAIN);
            left = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

pub(super) struct Beside {
    jobs: Sender<Job>,
    state: Arc<State>,
}

impl Beside {
    pub(super) fn start(
        core: &Arc<Core>,
        me: &str,
        events: tokio::sync::mpsc::Sender<AppEvent>,
    ) -> std::io::Result<Self> {
        let (jobs, received) = channel();
        let state = Arc::<State>::default();
        let (counts, on, me) = (state.clone(), core.clone(), me.to_owned());
        crate::thread_spawn::spawn_named("apollo-hooks", move || {
            for job in received {
                let is_set = perform(&on, &me, &job);
                counts.count(&job, false);
                if !is_set {
                    let _ = events.blocking_send(AppEvent::Core(CoreNews::HooksNotSet));
                }
            }
        })?;
        let (left, core) = (state.clone(), core.clone());
        crate::engine::at_exit(move || left.finish(&core));
        Ok(Self { jobs, state })
    }

    pub(super) fn add(&self, job: Job) {
        self.state.count(&job, true);
        // The thread ends only with this.
        let _ = self.jobs.send(job);
    }

    /// Whether the script does not have the hooks of now yet.
    pub(super) fn sets(&self) -> bool {
        self.state.left().sets > 0
    }

    pub(super) fn is_busy(&self) -> bool {
        self.state.left().jobs > 0
    }
}

/// False when the script did not get its hooks.
fn perform(core: &Arc<Core>, me: &str, job: &Job) -> bool {
    match job {
        Job::Set(plugins) => {
            return when_core_is_there(core, |script| (set(core, script, plugins), true));
        }
        Job::Note(late) => note_late(core, me, late, true),
        Job::Show(terminal, shown, event) => {
            when_core_is_there(core, |script| {
                let told = show(script, me, terminal, shown, event);
                // As in `note_late`. The next change of this agent says it again.
                (told, !script.wrote_document())
            });
        }
    }
    true
}

/// Does `work`, and again when the line broke meanwhile and it says that it may be done twice. Whether
/// it worked.
fn when_core_is_there(
    core: &Arc<Core>,
    mut work: impl FnMut(&Plugins) -> (Result<(), Error>, bool),
) -> bool {
    loop {
        match work(&Plugins::of(core)) {
            (Ok(()), _) => return true,
            (Err(error), true) if error.kind == "lost" => {}
            (Err(_), _) => return false,
        }
        std::thread::sleep(LOOK_AGAIN);
        while core.is_away() {
            std::thread::sleep(LOOK_AGAIN);
        }
    }
}

/// Makes the script run the hooks of these plugins, if it doesn't yet.
pub(super) fn set(
    core: &Arc<Core>,
    script: &Plugins,
    plugins: &[InstalledPluginInfo],
) -> Result<(), Error> {
    let set = || {
        let table: Table = script.table(plugins);
        let terminal = core.call("terminal.get", json!({"terminal": apollo_hooks::NAME}));
        let terminal = match terminal {
            Ok(record) => record,
            Err(error) if error.kind == "not_found" => Value::Null,
            Err(error) => return Err(Error::new(error.kind, error.message)),
        };
        // Without hooks this process notes that the session began. Else hooks that come later take
        // that moment for the beginning. A session begins once, so an old answer does.
        let is_begun = || {
            let known = core.followed(apollo_hooks::DOCUMENT);
            let known = known.is_some_and(|(doc, _)| doc["value"]["began"][CLIENT] == true);
            if known { Ok(true) } else { script.hooks().is_begun() }
        };
        if script.hooks().is_set(&terminal, &table) && (!table.is_empty() || is_begun()?) {
            return Ok(());
        }
        script.set()
    };
    let result = set();
    match &result {
        Ok(()) => crate::logging::works("hooks of plugins"),
        Err(error) if error.kind == "lost" => {}
        Err(error) => crate::logging::failing!(
            "hooks of plugins",
            "the hooks of plugins do not run: {}",
            crate::plugin_hooks::known(error)
        ),
    }
    result
}

/// Whether none of these events is one that some hook is for, by the document of now.
pub(super) fn nobody_wants(document: &Value, events: &[Event]) -> bool {
    let wants = document["value"]["wants"].as_array();
    // Without it core began since a client looked.
    wants.is_some_and(|wants| events.iter().all(|event| wants.iter().all(|one| *one != event.name())))
}

/// Notes what happened already. Nothing is asked when it is sure that no hook is for it: when what
/// this process knew then is still so, and all came that core told before. A `patient` process waits
/// for a line that broke.
pub(super) fn note_late(core: &Arc<Core>, me: &str, late: &Late, patient: bool) {
    let is_as = |seen: Seen| {
        let now = core.followed(apollo_hooks::DOCUMENT);
        now.is_some_and(|(_, now)| now == seen)
    };
    let sure = |seen: Seen| is_as(seen) && core.heard_back(late.sent, seen, WAY_BACK) && is_as(seen);
    if late.seen.is_some_and(sure) {
        return;
    }
    let note = |script: &Plugins| {
        if let Some(version) = late.unclear {
            let layout = json!({"name": crate::shared::layout::DOCUMENT});
            let layout = core.call("doc.get", layout);
            let layout = layout.map_err(|error| Error::new(error.kind, error.message))?;
            if layout["version"].as_u64().unwrap_or(0) < version {
                return Ok(());
            }
        }
        script.hooks().note(me, &late.events, None).map(drop)
    };
    let noted = when_core_is_there(core, |script| {
        let noted = note(script);
        if let Err(error) = noted.as_ref().map_err(crate::plugin_hooks::known) {
            tracing::debug!("hooks of plugins do not hear what happened yet: {error}");
        }
        // The answer to a write can be lost, and no hook may run twice.
        (noted, patient && !script.wrote_document())
    });
    if !noted {
        tracing::error!("hooks of plugins do not hear what happened");
    }
}

pub(super) fn show(
    script: &Plugins,
    me: &str,
    terminal: &str,
    shown: &Value,
    event: &Option<Event>,
) -> Result<(), Error> {
    let told = script.hooks().show(me, terminal, shown.clone(), event.clone());
    if let Err(error) = &told {
        tracing::debug!(
            "hooks of plugins do not hear how an agent is shown: {}",
            crate::plugin_hooks::known(error)
        );
    }
    told.map(drop)
}
