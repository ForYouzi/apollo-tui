//! Sessions of core, and what Apollo has in one: its terminals, which are those of the shared
//! layout and those with a `tui.` label, and its documents. Other programs can use the same core.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{find, Core, CoreError};

/// Tells every window and command of Apollo on a core that it is about to end.
pub(crate) const STOP_TOPIC: &str = "tui.stop";
const OURS: &str = "tui.";
/// The terminals of the layout, whichever client started them.
const IN_LAYOUT: &str = crate::shared::repair::PANE_LABEL;
const HELPER_LABEL: &str = "tui.helper";
/// Time for windows to leave, so that none takes the end of its programs for a closed pane.
const LEAVE_TIME: Duration = Duration::from_millis(300);
const STOP_TIME: Duration = Duration::from_secs(15);
const LOOK_AGAIN: Duration = Duration::from_millis(50);
/// Terminals and documents can change while they are being ended.
const TRIES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    Running,
    Stopped,
    /// Core can't tell; `why` says the reason.
    #[serde(other)]
    Unknown,
}

/// A line of `apollo-core server ls`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Session {
    #[serde(rename = "session")]
    pub(crate) name: String,
    pub(crate) state: State,
    #[serde(default)]
    pub(crate) socket: Option<String>,
    #[serde(default)]
    pub(crate) why: Option<String>,
    #[serde(default)]
    pub(crate) version: Option<String>,
}

/// Every session of this user. Starts no core.
pub(crate) fn list() -> Result<Vec<Session>, CoreError> {
    let mut answer = find::ask(None, &["server", "ls"])?;
    serde_json::from_value(answer["sessions"].take())
        .map_err(|error| CoreError::unreachable(format!("bad list of sessions: {error}")))
}

/// The session with this name. With a socket chosen by hand there can be two: the one that runs.
fn pick(sessions: Vec<Session>, name: &str) -> Option<Session> {
    let mut same = sessions.into_iter().filter(|session| session.name == name);
    let first = same.next()?;
    if first.state == State::Running {
        return Some(first);
    }
    let running = same.find(|session| session.state == State::Running);
    Some(running.unwrap_or(first))
}

fn named(session: Option<&str>) -> String {
    session.map_or_else(crate::session::display_name, str::to_owned)
}

/// A session, or that of this process. `None` when no core ever ran in it.
pub(crate) fn look_up(session: Option<&str>) -> Result<Option<Session>, CoreError> {
    Ok(pick(list()?, &named(session)))
}

pub(crate) fn is_running() -> Result<bool, CoreError> {
    Ok(look_up(None)?.is_some_and(|session| session.state == State::Running))
}

/// What the core of this process's session says about itself.
pub(crate) struct Status {
    pub(crate) version: Option<String>,
    pub(crate) socket: Option<String>,
    /// Its answer to `hello`, unless Apollo can't work with it.
    pub(crate) hello: Option<Value>,
    /// The program on disk is another version than the core that runs.
    pub(crate) replaced: bool,
}

/// Looks without starting a core: `None` when none runs. The socket is where it was or is.
pub(crate) fn status() -> Result<Result<Status, Option<String>>, CoreError> {
    let Some(session) = look_up(None)? else {
        return Ok(Err(None));
    };
    match session.state {
        State::Running => {}
        State::Stopped => return Ok(Err(session.socket)),
        State::Unknown => return Err(unsure(&session)),
    }
    let hello = match Core::connect(find::command(None)?) {
        Ok(core) => Some(core.hello().clone()),
        Err(error) if matches!(error.kind.as_str(), "needs_update" | "too_new") => None,
        Err(error) => return Err(error),
    };
    Ok(Ok(Status {
        replaced: session.version != find::installed_version(),
        version: session.version,
        socket: session.socket,
        hello,
    }))
}

/// What the core that this process is connected to says about itself.
pub(crate) fn status_there() -> Result<Status, CoreError> {
    let hello = super::connect()?.hello().clone();
    Ok(Status {
        version: hello["version"].as_str().map(str::to_owned),
        socket: None,
        hello: Some(hello),
        replaced: false,
    })
}

/// Ends what is Apollo's in the core that this process is connected to, on another machine. That
/// core goes on: others use it too.
pub(crate) fn stop_there() -> Result<(), CoreError> {
    let core = super::connect()?;
    core.call("events.emit", json!({"topic": STOP_TOPIC}))?;
    std::thread::sleep(LEAVE_TIME);
    park_ours(&core)
}

fn unsure(session: &Session) -> CoreError {
    let why = session.why.as_deref().unwrap_or("no reason given");
    CoreError::unreachable(format!(
        "cannot tell whether session {} runs: {why}",
        session.name
    ))
}

/// The terminals of a core that have a program, or wait for one.
#[derive(Default)]
struct Terminals {
    ours: Vec<Value>,
    others: Vec<Value>,
}

fn has_label(terminal: &Value, prefix: &str) -> bool {
    let labels = terminal["labels"].as_object();
    labels.is_some_and(|labels| labels.keys().any(|label| label.starts_with(prefix)))
}

fn text<'a>(terminal: &'a Value, field: &str) -> &'a str {
    terminal[field].as_str().unwrap_or_default()
}

/// Ours are the terminals in the layout or with a `tui.` label, and what a program in one of them
/// started.
fn split(all: Vec<Value>) -> Terminals {
    let by_address: HashMap<_, _> = all
        .iter()
        .map(|terminal| (text(terminal, "address"), terminal))
        .collect();
    let is_ours = |terminal: &Value| {
        let mut next = Some(terminal);
        // A chain is never longer than the list.
        (0..all.len()).any(|_| {
            let Some(terminal) = next else { return false };
            next = by_address.get(text(terminal, "parent")).copied();
            has_label(terminal, OURS) || terminal["labels"][IN_LAYOUT].is_string()
        })
    };
    let ours: Vec<bool> = all.iter().map(is_ours).collect();
    let mut found = Terminals::default();
    for (terminal, ours) in all.into_iter().zip(ours) {
        match (text(&terminal, "state") == "live", ours) {
            (true, true) => found.ours.push(terminal),
            (true, false) => found.others.push(terminal),
            (false, _) => {}
        }
    }
    found
}

fn is_our_document(name: &str) -> bool {
    name.starts_with(OURS) || name == crate::shared::layout::DOCUMENT
}

/// The list of a core has the terminals of its machines too. They belong to the sessions there.
fn only_here(all: Vec<Value>) -> Vec<Value> {
    all.into_iter()
        .filter(|terminal| !text(terminal, "address").contains('/'))
        .collect()
}

fn terminals(core: &Core) -> Result<Terminals, CoreError> {
    let mut answer = core.call("terminal.list", json!({"all": true}))?;
    let all = match answer["terminals"].take() {
        Value::Array(all) => all,
        _ => Vec::new(),
    };
    Ok(split(only_here(all)))
}

/// One terminal in words: `t3 (claude) in /src/app`.
fn in_words(terminal: &Value) -> String {
    const LONGEST: usize = 60;
    let argv = terminal["argv"].as_array().into_iter().flatten();
    let command = argv.filter_map(Value::as_str).collect::<Vec<_>>().join(" ");
    let command: String = command
        .chars()
        .map(|letter| if letter.is_control() { ' ' } else { letter })
        .take(LONGEST)
        .collect();
    format!(
        "{} ({command}) in {}",
        text(terminal, "address"),
        text(terminal, "cwd")
    )
}

/// Ends terminals. Those that core keeps wait to come back with `park`.
fn end(core: &Core, terminals: &[Value], park: bool) -> Result<(), CoreError> {
    // The helper doesn't come back by itself: the next window that needs it starts one.
    let (parked, killed): (Vec<_>, Vec<_>) = terminals.iter().partition(|terminal| {
        park && terminal["keep"] == true && !has_label(terminal, HELPER_LABEL)
    });
    for terminal in killed {
        let terminal = json!({"terminal": terminal["address"]});
        match core.call("terminal.kill", terminal.clone()) {
            Err(error) if !matches!(error.kind.as_str(), "not_found" | "finished") => {
                return Err(error);
            }
            _ => drop(core.call("terminal.rm", terminal)),
        }
    }
    if parked.is_empty() {
        return Ok(());
    }
    let parked: Vec<_> = parked.iter().map(|terminal| &terminal["address"]).collect();
    core.call("terminal.park", json!({"terminals": parked}))
        .map(drop)
}

/// Ends everything of ours for now, also what starts or changes meanwhile. It comes back with the
/// next start.
fn park_ours(core: &Core) -> Result<(), CoreError> {
    let mut last = None;
    for _ in 0..TRIES {
        let ours: Vec<_> = terminals(core)?
            .ours
            .into_iter()
            .filter(|terminal| terminal["waiting"] != true)
            .collect();
        if ours.is_empty() {
            return Ok(());
        }
        match end(core, &ours, true) {
            // One is just being started, or has ended by itself: core touched none.
            Err(error) if matches!(error.kind.as_str(), "refused" | "not_found") => {
                std::thread::sleep(LOOK_AGAIN);
                last = Some(error);
            }
            done => done?,
        }
    }
    Err(last.unwrap_or_else(|| CoreError::new("refused", "new terminals start all the time")))
}

/// Whether a program of a person runs in it.
fn runs(terminal: &Value) -> bool {
    terminal["waiting"] != true && !has_label(terminal, HELPER_LABEL)
}

/// Whether this one came after the core started: such a terminal doesn't live through a stop.
fn is_new(terminal: &Value) -> bool {
    terminal["keep"] != true
}

/// Ends the terminals of ours that wait to come back. Refuses when one runs, also one that
/// starts meanwhile.
fn end_waiting(core: &Core, session: &str) -> Result<(), CoreError> {
    for _ in 0..TRIES {
        let ours = terminals(core)?.ours;
        if ours.iter().any(runs) {
            return Err(CoreError::new(
                "refused",
                format!("session {session} is running; stop it before deleting"),
            ));
        }
        if ours.is_empty() {
            return Ok(());
        }
        end(core, &ours, false)?;
    }
    Err(CoreError::new(
        "refused",
        "new terminals start all the time",
    ))
}

/// Deletes the documents of Apollo.
fn forget(core: &Core) -> Result<(), CoreError> {
    let mut last = None;
    for _ in 0..TRIES {
        let answer = core.call("doc.list", json!({}))?;
        let all = answer["docs"].as_array().into_iter().flatten();
        let docs: Vec<_> = all.filter(|doc| is_our_document(text(doc, "name"))).collect();
        if docs.is_empty() {
            return Ok(());
        }
        for doc in docs {
            let deleted = core.call(
                "doc.set",
                json!({
                    "name": doc["name"],
                    "value": null,
                    "version": doc["version"],
                    "ephemeral": doc["ephemeral"] == true,
                }),
            );
            match deleted {
                Err(error) if error.kind == "conflict" => last = Some(error),
                done => drop(done?),
            }
        }
    }
    Err(last.unwrap_or_else(|| CoreError::new("conflict", "documents change all the time")))
}

/// Whether a core holds anything that isn't Apollo's.
fn has_others(core: &Core) -> Result<bool, CoreError> {
    if !terminals(core)?.others.is_empty() {
        return Ok(true);
    }
    let docs = core.call("doc.list", json!({}))?;
    let machines = core.call("machine.list", json!({}))?;
    let network = core.call("network.status", json!({}))?;
    let foreign = |doc: &Value| !is_our_document(text(doc, "name"));
    Ok(docs["docs"].as_array().into_iter().flatten().any(foreign)
        || machines["machines"]
            .as_array()
            .is_some_and(|machines| !machines.is_empty())
        || network["joined"] == true)
}

/// Stops a core and waits for its end.
fn stop_core(core: &Core, session: Option<&str>) -> Result<(), CoreError> {
    core.leave();
    match core.call("server.stop", json!({})) {
        Err(error) if error.kind != "lost" => return Err(error),
        _ => {}
    }
    let deadline = Instant::now() + STOP_TIME;
    while look_up(session)?.is_some_and(|session| session.state != State::Stopped) {
        if Instant::now() >= deadline {
            return Err(CoreError::new(
                "timeout",
                format!("apollo-core did not stop within {}s", STOP_TIME.as_secs()),
            ));
        }
        std::thread::sleep(LOOK_AGAIN);
    }
    Ok(())
}

/// A session whose core runs.
pub(crate) struct Running {
    session: Option<String>,
    core: Arc<Core>,
}

impl Running {
    /// A session by name, or that of this process. Starts no core.
    pub(crate) fn open(session: Option<&str>) -> Result<Self, CoreError> {
        match look_up(session)? {
            Some(found) if found.state == State::Running => {}
            Some(found) if found.state == State::Unknown => return Err(unsure(&found)),
            _ => {
                return Err(CoreError::new(
                    "not_running",
                    format!("session {} is not running", named(session)),
                ));
            }
        }
        Ok(Self {
            session: session.map(str::to_owned),
            core: Core::connect(find::command(session)?)?,
        })
    }

    /// The terminals of other programs in this core, in words.
    pub(crate) fn others(&self) -> Result<Vec<String>, CoreError> {
        Ok(terminals(&self.core)?.others.iter().map(in_words).collect())
    }

    /// Ends what is Apollo's. Panes come back at the next start. Core ends with it when nothing
    /// else lives there, or with `all`. Says how many terminals of other programs live on.
    pub(crate) fn stop(self, all: bool) -> Result<usize, CoreError> {
        // A command ends right after it, so the log says it here too.
        tracing::info!("stops session {}", named(self.session.as_deref()));
        let by = crate::logging::own_name();
        self.core.call(
            "events.emit",
            json!({"topic": STOP_TOPIC, "data": {"by": by}}),
        )?;
        std::thread::sleep(LEAVE_TIME);
        park_ours(&self.core)?;
        let others = terminals(&self.core)?.others.len();
        if others > 0 && !all {
            return Ok(others);
        }
        stop_core(&self.core, self.session.as_deref())?;
        Ok(0)
    }
}

/// What a deletion left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Deleted {
    Session,
    /// The session stays, for what other programs have in it.
    Ours,
}

/// Deletes what Apollo has in a session, and the session when nothing else is in it.
pub(crate) fn delete(name: &str) -> Result<Deleted, CoreError> {
    let Some(found) = look_up(Some(name))? else {
        return Ok(Deleted::Session);
    };
    if found.state == State::Unknown {
        return Err(unsure(&found));
    }
    // Only its core can say what is in it, so one that is stopped starts for a moment.
    // Somebody can open it at any time, so what is there now counts, not what was found.
    let core = Core::connect(find::command(Some(name))?)?;
    end_waiting(&core, name)?;
    forget(&core)?;
    if found.state == State::Running {
        return Ok(Deleted::Ours);
    }
    if terminals(&core)?.others.iter().any(is_new) {
        return Ok(Deleted::Ours);
    }
    let others = has_others(&core)?;
    stop_core(&core, Some(name))?;
    if others {
        return Ok(Deleted::Ours);
    }
    match find::ask(None, &["server", "rm", name]) {
        Err(error) if error.kind != "not_found" => Err(error),
        _ => Ok(Deleted::Session),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal(address: &str, parent: Option<&str>, labels: Value) -> Value {
        json!({"address": address, "parent": parent, "labels": labels, "state": "live"})
    }

    fn addresses(terminals: &[Value]) -> Vec<&str> {
        terminals.iter().map(|one| text(one, "address")).collect()
    }

    #[test]
    fn a_session_with_a_running_program_is_not_deleted() {
        let mut waits = terminal("t1", None, json!({"apollo.pane": "w1:p1"}));
        waits["waiting"] = json!(true);
        assert!(!runs(&waits));
        assert!(runs(&terminal("t2", None, json!({"apollo.pane": "w1:p2"}))));
        assert!(!runs(&terminal("t3", None, json!({"tui.helper": "1"}))));
    }

    #[test]
    fn terminals_of_machines_are_not_touched() {
        let ours = json!({"apollo.pane": "w1:p1"});
        let here = only_here(vec![
            terminal("t1", None, ours.clone()),
            terminal("box/t1", None, ours.clone()),
            terminal("box/t2", Some("t1"), json!({})),
            terminal("box/far/t3", None, ours),
        ]);
        assert_eq!(addresses(&here), ["t1"]);
    }

    #[test]
    fn ours_are_labeled_terminals_and_what_their_programs_started() {
        let mut ended = terminal("t2", Some("t1"), json!({}));
        ended["state"] = json!("finished");
        let found = split(vec![
            terminal("t1", None, json!({"apollo.pane": "w1:p1"})),
            ended,
            terminal("t3", Some("t2"), json!({})),
            terminal("t4", None, json!({"apollo.name": "reviewer"})),
            terminal("t5", Some("t4"), json!({})),
            terminal("t6", Some("box/t1"), json!({})),
            terminal("t7", Some("t4"), json!({"tui.popup": "1"})),
            // Two that name each other must not keep it looking forever.
            terminal("t8", Some("t9"), json!({})),
            terminal("t9", Some("t8"), json!({})),
        ]);
        assert_eq!(addresses(&found.ours), ["t1", "t3", "t7"]);
        assert_eq!(addresses(&found.others), ["t4", "t5", "t6", "t8", "t9"]);
    }

    #[test]
    fn a_terminal_is_named_with_its_program_and_folder() {
        let one = json!({"address": "t3", "argv": ["sh", "-c", "a\nb"], "cwd": "/src"});
        assert_eq!(in_words(&one), "t3 (sh -c a b) in /src");
    }

    #[test]
    fn a_session_with_two_sockets_is_the_one_that_runs() {
        let session = |name: &str, state: &str| -> Session {
            serde_json::from_value(json!({"session": name, "state": state, "pid": 1})).unwrap()
        };
        let all = || {
            vec![
                session("a", "stopped"),
                session("b", "running"),
                session("a", "running"),
                session("c", "half gone"),
            ]
        };
        assert_eq!(pick(all(), "a").unwrap().state, State::Running);
        assert_eq!(pick(all(), "c").unwrap().state, State::Unknown);
        assert_eq!(pick(all(), "d"), None);
    }
}
