//! `apollo import`: makes the workspaces of the old Apollo server on core, from its saved files.
//! The files and the old server stay as they are.

mod plan;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::api::client::{ApiClient, ConnectionTarget};
use crate::api::schema::{EmptyParams, Method, PingParams, Request};
use crate::app::on_core::Documents;
use crate::config::Config;
use crate::core::{Attach, Core};
use crate::pane::{PaneLaunchEnv, PaneShellConfig};
use crate::shared::conversation;
use crate::shared::layout::{Layout, DOCUMENT as LAYOUT};
use crate::shared::repair::{DETACHED_LABEL, PANE_LABEL};
use crate::shared::sync::{Clock, SetError, Store, SystemClock};
use plan::{plan, NewTerminal, Plan};

/// `{sessions: {<old session>: {made: {<old id>: <new id>}, told_ms}}}`
const NOTE: &str = "tui.import";
/// One import at a time.
const LEASE: &str = "tui.lease.import";
const LEASE_MS: u64 = 60_000;
/// Which workspace or agent of which old session a terminal was made for.
const LABEL: &str = "tui.import";
const NAMES: &str = "tui.names";
const TRIES: usize = 8;
/// How long the old server may take to answer.
const PATIENCE: Duration = Duration::from_secs(2);
const USAGE: &str = "usage: apollo import [--from <old-session>] [--check]";

/// Runs the command and gives its exit code.
pub(crate) fn run(args: &[String]) -> io::Result<i32> {
    let mut from = None;
    let mut only_check = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match (arg.as_str(), arg.strip_prefix("--from=")) {
            ("--check", _) => only_check = true,
            ("--from", _) => match args.next() {
                Some(name) => from = Some(name.clone()),
                None => return usage(),
            },
            (_, Some(name)) => from = Some(name.to_owned()),
            _ => return usage(),
        }
    }
    let from = match from {
        Some(name) => {
            // The old server had other rules for a name than core.
            if let Err(error) = crate::session::validate_name(&name) {
                eprintln!("{error}");
                return Ok(2);
            }
            Some(name).filter(|name| name != crate::session::DEFAULT_SESSION_NAME)
        }
        None => crate::session::active_name(),
    };
    let saved = OldSession::named(from);
    let load = crate::persist::read_saved(&saved.folder);
    if let Some(diagnostic) = &load.diagnostic {
        eprintln!("{diagnostic}");
    }
    let Some(snapshot) = load.snapshot else {
        eprintln!(
            "No session of the old Apollo server is saved in {}.",
            saved.folder.display()
        );
        eprint!("{}", other_sessions(&saved));
        return Ok(1);
    };
    crate::platform::begin_cli_output();

    let core = crate::core::connect()?;
    let import = Import {
        store: Documents::new(core.clone()),
        core,
        config: Config::load().config,
        runs: saved.ask().is_some(),
        saved,
    };
    // A look changes nothing.
    let _lease = if only_check {
        None
    } else {
        Some(import.lease()?)
    };
    let (layout, _) = import.layout()?;
    let known = import.known(&layout)?;
    let is_folder = |path: &Path| path.is_dir();
    let plan = plan(&snapshot, &layout, &known, is_folder);
    if plan.is_empty() {
        println!(
            "Everything of session {} is here already.",
            import.saved.title()
        );
        print!("{}", other_sessions(&import.saved));
        return Ok(0);
    }
    print!("{}", import.not_brought(&plan));
    if only_check {
        println!("\nWould make: {}", summary(&plan));
        return Ok(0);
    }
    let made = import.make(&snapshot, plan)?;
    print!("{}", import.report(&made));
    print!("{}", other_sessions(&import.saved));
    Ok(0)
}

/// What to do about `--session NAME import` with a name that core refuses.
pub(crate) fn rename_hint(args: &[String]) -> Option<String> {
    if !args.iter().any(|arg| arg == "import") {
        return None;
    }
    let mut names = args.iter().skip_while(|arg| !arg.starts_with("--session"));
    let first = names.next()?;
    let name = first
        .strip_prefix("--session=")
        .or_else(|| names.next().map(String::as_str))?;
    Some(format!(
        "give the old session a new name: apollo --session <new-name> import --from {name}"
    ))
}

fn usage() -> io::Result<i32> {
    eprintln!("{USAGE}");
    Ok(2)
}

/// A session of the old server.
struct OldSession {
    /// `None` for the default one.
    name: Option<String>,
    folder: PathBuf,
}

/// What an old server that answers says about itself.
struct OldServer {
    version: String,
    socket: PathBuf,
}

impl OldSession {
    fn named(name: Option<String>) -> Self {
        let folder = crate::session::data_dir_for(name.as_deref());
        Self { name, folder }
    }

    fn title(&self) -> &str {
        self.name
            .as_deref()
            .unwrap_or(crate::session::DEFAULT_SESSION_NAME)
    }

    fn sockets(&self) -> Vec<PathBuf> {
        // A server can have been started with a socket of its own.
        let own = std::env::var_os(crate::api::SOCKET_PATH_ENV_VAR)
            .filter(|_| self.name == crate::session::active_name())
            .map(PathBuf::from);
        own.into_iter()
            .chain([crate::session::api_socket_path_for(self.name.as_deref())])
            .collect()
    }

    /// The old server of this session, if it runs.
    fn ask(&self) -> Option<OldServer> {
        self.sockets().into_iter().find_map(|socket| {
            let answer = call(&socket, Method::Ping(PingParams::default()))?;
            Some(OldServer {
                version: answer["version"].as_str()?.to_owned(),
                socket,
            })
        })
    }
}

/// Calls a method that only looks.
fn call(socket: &Path, method: Method) -> Option<Value> {
    let request = Request {
        id: "import".into(),
        method,
    };
    let mut answer = ApiClient::for_target(ConnectionTarget::SocketPath(socket.to_owned()))
        .request_value_with_timeout(&request, PATIENCE)
        .ok()?;
    Some(answer["result"].take()).filter(|result| !result.is_null())
}

/// The other saved sessions, and how to import them.
fn other_sessions(this: &OldSession) -> String {
    let folder = crate::config::config_dir().join("sessions");
    let mut others: Vec<Option<String>> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .map(Some)
        .chain([None])
        .filter(|name| {
            *name != this.name
                && crate::session::data_dir_for(name.as_deref())
                    .join("session.json")
                    .is_file()
        })
        .collect();
    others.sort();
    if others.is_empty() {
        return String::new();
    }
    let mut text = "\nOther saved sessions of the old server:\n".to_owned();
    for name in others {
        let command = match &name {
            None => "apollo --session default import".to_owned(),
            Some(name) if crate::session::parse_target_name(name).is_ok() => {
                format!("apollo --session {name} import")
            }
            // Core has other rules for a name.
            Some(name) => format!("apollo --session <new-name> import --from {name}"),
        };
        text.push_str(&format!("  {command}\n"));
    }
    text
}

fn count(number: usize, what: &str) -> String {
    format!("{number} {what}{}", if number == 1 { "" } else { "s" })
}

fn summary(plan: &Plan) -> String {
    let panes = plan.terminals.len() - plan.detached.len();
    let mut text = format!(
        "{} with {}",
        count(plan.spaces.len(), "workspace"),
        count(panes, "pane")
    );
    if !plan.detached.is_empty() {
        text.push_str(&format!(
            ", {}",
            count(plan.detached.len(), "background agent")
        ));
    }
    text
}

struct Import {
    core: Arc<Core>,
    store: Documents,
    config: Config,
    saved: OldSession,
    /// The old server runs, and with it the programs of the session.
    runs: bool,
}

impl Import {
    fn layout(&self) -> io::Result<(Layout, u64)> {
        let (value, version) = self.store.get(LAYOUT).map_err(io::Error::other)?;
        let layout = Layout::read(value).map_err(|error| io::Error::other(error.to_string()))?;
        Ok((layout, version))
    }

    /// Changes a document until nobody else wrote in between.
    fn change(&self, name: &str, change: impl Fn(&mut Value)) -> io::Result<()> {
        for _ in 0..TRIES {
            let (mut value, version) = self.store.get(name).map_err(io::Error::other)?;
            if !value.is_object() {
                value = json!({});
            }
            change(&mut value);
            match self.store.set(name, value, version, &[]) {
                Ok(_) => return Ok(()),
                Err(SetError::Conflict) => SystemClock.sleep_ms(20),
                Err(SetError::Failed(why)) => return Err(io::Error::other(why)),
            }
        }
        Err(io::Error::other(format!(
            "{name} is being changed by others; try again"
        )))
    }

    fn lease(&self) -> io::Result<Lease<'_>> {
        let (value, version) = self.store.get(LEASE).map_err(io::Error::other)?;
        let now = SystemClock.now_ms();
        let taken = value["expires_ms"]
            .as_u64()
            .is_some_and(|expires| expires > now);
        let mine = json!({"holder": std::process::id(), "expires_ms": now + LEASE_MS});
        if taken || self.store.set(LEASE, mine, version, &[]).is_err() {
            return Err(io::Error::other(
                "another import is running; try again in a minute",
            ));
        }
        Ok(Lease(self))
    }

    fn label(&self, from: &str) -> String {
        format!("{}/{from}", self.saved.title())
    }

    /// What imports before this one made of this session. Core also lists the terminals of other
    /// machines and of other imports, so none is ended here.
    fn known(&self, layout: &Layout) -> io::Result<HashSet<String>> {
        let (note, _) = self.store.get(NOTE).map_err(io::Error::other)?;
        let made = &note["sessions"][self.saved.title()]["made"];
        let mut known: HashSet<String> = made
            .as_object()
            .into_iter()
            .flat_map(|made| made.keys().cloned())
            .collect();
        let named = layout.terminals();
        let list = self.core.call("terminal.list", json!({}))?;
        for record in list["terminals"].as_array().into_iter().flatten() {
            let (Some(label), Some(terminal)) =
                (record["labels"][LABEL].as_str(), record["address"].as_str())
            else {
                continue;
            };
            if let Some(from) = label
                .strip_prefix(&self.label(""))
                .filter(|_| named.contains(terminal))
            {
                known.insert(from.to_owned());
            }
        }
        Ok(known)
    }

    fn end(&self, terminal: &str) {
        let terminal = json!({"terminal": terminal});
        if self.core.call("terminal.kill", terminal.clone()).is_ok() {
            let _ = self.core.call("terminal.rm", terminal);
        }
    }

    fn not_brought(&self, plan: &Plan) -> String {
        let mut text = format!(
            "Import of session {} from {}\n\nWhat does not come along:\n",
            self.saved.title(),
            self.saved.folder.display()
        );
        text.push_str("  what the panes show, and their history\n");
        text.push_str(if self.runs {
            "  the programs: they go on in the old server, and every pane here gets a new shell\n"
        } else {
            "  the programs: they ended with the old server\n"
        });
        for line in &plan.missing {
            text.push_str(&format!("  {line}\n"));
        }
        text
    }

    /// Starts the terminals, writes what is known about their agents, and then puts everything
    /// into the layout at once.
    fn make(&self, snapshot: &crate::persist::SessionSnapshot, first: Plan) -> io::Result<Plan> {
        let mut now = first;
        for _ in 0..TRIES {
            let terminals = self.start(&now)?;
            let written = self.place(&now, &terminals);
            match written {
                Ok(true) => {
                    self.finish(&now, &terminals)?;
                    return Ok(now);
                }
                Ok(false) => {}
                Err(error) => {
                    terminals.values().for_each(|terminal| self.end(terminal));
                    return Err(error);
                }
            }
            // Somebody made a workspace meanwhile, so the ids are other ones.
            terminals.values().for_each(|terminal| self.end(terminal));
            let (layout, _) = self.layout()?;
            let known = self.known(&layout)?;
            now = plan(snapshot, &layout, &known, |path: &Path| path.is_dir());
        }
        Err(io::Error::other(
            "the layout is being changed by others; try again",
        ))
    }

    fn start(&self, plan: &Plan) -> io::Result<HashMap<String, String>> {
        crate::kitty_graphics::set_enabled(self.config.kitty_graphics_enabled());
        let mut terminals = HashMap::new();
        for new in &plan.terminals {
            match self.start_one(new) {
                Ok(terminal) => drop(terminals.insert(new.key.clone(), terminal)),
                Err(error) => {
                    terminals.values().for_each(|terminal| self.end(terminal));
                    return Err(error);
                }
            }
        }
        Ok(terminals)
    }

    fn start_one(&self, new: &NewTerminal) -> io::Result<String> {
        // It waits for its folder; until then core has to start it somewhere.
        let home = || std::env::home_dir().unwrap_or_else(std::env::temp_dir);
        let cwd = if new.cwd.is_dir() {
            new.cwd.clone()
        } else {
            home()
        };
        let env = PaneLaunchEnv::from_extra(Vec::new()).with_identity(
            new.workspace.clone(),
            new.tab.clone(),
            new.pane.clone(),
        );
        let (cols, rows) = self.config.headless_size();
        let record = crate::pane::run_shell_on_core(
            &self.core,
            &cwd,
            PaneShellConfig::new(
                &self.config.terminal.default_shell,
                self.config.terminal.shell_mode,
            ),
            &env,
            self.config.advanced.scrollback_limit_bytes,
            &Attach {
                cols,
                rows,
                cell: (0, 0),
                theme: Default::default(),
                appearance: None,
            },
            BTreeMap::from([(LABEL, self.label(&new.from))]),
        )?;
        let terminal = record["address"]
            .as_str()
            .ok_or_else(|| io::Error::other("apollo-core gave no terminal"))?
            .to_owned();
        self.tell_about_agent(&terminal, new)
            .inspect_err(|_| self.end(&terminal))?;
        Ok(terminal)
    }

    /// What is known about the agent of a pane, as the agent itself would have told it.
    fn tell_about_agent(&self, terminal: &str, new: &NewTerminal) -> io::Result<()> {
        if new.session.is_some() || new.resume.is_some() {
            self.change(&conversation::document(terminal), |value| {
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
            })?;
        }
        if let Some(name) = &new.name {
            // It is there again as soon as such an agent runs in the pane.
            self.change(NAMES, |value| {
                let mut entry = json!({"name": name.name, "kind": name.kind});
                if let Some(session) = &name.session {
                    entry["session"] = json!(session);
                }
                value["dormant"][terminal] = entry;
            })?;
        }
        Ok(())
    }

    /// Writes the layout. False when the ids of the plan are taken by now.
    fn place(&self, plan: &Plan, terminals: &HashMap<String, String>) -> io::Result<bool> {
        for _ in 0..TRIES {
            let (mut layout, version) = self.layout()?;
            let free = |id: &String| {
                crate::workspace::public_workspace_number(id)
                    .is_none_or(|number| number >= layout.next_ws)
            };
            if !plan.spaces.iter().all(|space| free(&space.id)) {
                return Ok(false);
            }
            let first = layout.workspaces.is_empty();
            plan.put_into(&mut layout, terminals);
            let value = serde_json::to_value(&layout)?;
            match self.store.set(LAYOUT, value, version, &[]) {
                Ok(_) => {
                    if first {
                        crate::app::save_view(&plan.view);
                    }
                    return Ok(true);
                }
                Err(SetError::Conflict) => SystemClock.sleep_ms(20),
                Err(SetError::Failed(why)) => return Err(io::Error::other(why)),
            }
        }
        Err(io::Error::other(
            "the layout is being changed by others; try again",
        ))
    }

    fn finish(&self, plan: &Plan, terminals: &HashMap<String, String>) -> io::Result<()> {
        self.change(NOTE, |value| {
            let session = &mut value["sessions"][self.saved.title()];
            for (from, id) in &plan.made {
                session["made"][from] = json!(id);
            }
        })?;
        for new in &plan.terminals {
            let mut labels = json!({PANE_LABEL: new.pane});
            if plan.detached.iter().any(|agent| agent.terminal == new.key) {
                labels[DETACHED_LABEL] = json!("1");
            }
            let terminal = &terminals[&new.key];
            self.core.call(
                "terminal.label",
                json!({"terminal": terminal, "labels": labels}),
            )?;
        }
        // The next window brings them back as after a restart: with their conversation, or with
        // word of a missing folder. While the old server runs, the agents are still there.
        let waiting: Vec<&String> = plan
            .terminals
            .iter()
            .filter(|new| !self.runs || !new.cwd.is_dir())
            .map(|new| &terminals[&new.key])
            .collect();
        if !waiting.is_empty() {
            self.core
                .call("terminal.park", json!({"terminals": waiting}))?;
        }
        Ok(())
    }

    fn report(&self, made: &Plan) -> String {
        let mut text = format!("\nMade: {}\n", summary(made));
        for space in &made.spaces {
            let name = space.name.clone().unwrap_or_else(|| {
                crate::workspace::fallback_label_from_cwd(Path::new(&space.cwd))
            });
            text.push_str(&format!("  {}  {name}\n", space.id));
        }
        let agents: Vec<String> = made
            .terminals
            .iter()
            .filter_map(|new| {
                let plan = match (&new.resume, &new.session) {
                    (Some(resume), _) => resume.plan(&new.cwd),
                    (None, Some(session)) => crate::agent_resume::plan(
                        &session.source,
                        &session.agent,
                        &session.session_ref,
                    )?,
                    (None, None) => return None,
                };
                Some(format!("  {}  {}\n", new.pane, plan.argv.join(" ")))
            })
            .collect();
        if !agents.is_empty() {
            text.push_str(if self.runs {
                "\nThese agents still run in the old server. Stop them there, then go on here with:\n"
            } else {
                "\nThese agents go on with their conversation in the next Apollo window:\n"
            });
            agents.iter().for_each(|line| text.push_str(line));
        }
        text.push_str("\nThe old files are unchanged.\n");
        text
    }
}

struct Lease<'a>(&'a Import);

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let _ = self.0.change(LEASE, |value| value["expires_ms"] = json!(0));
    }
}

/// Says once that an old server runs, what is in it, and how to go on, before the window opens.
pub(crate) fn tell_about_old_server(core: &Arc<Core>) {
    let saved = OldSession::named(crate::session::active_name());
    let Some(server) = saved.ask() else {
        return;
    };
    let store = Documents::new(core.clone());
    let Ok((note, _)) = store.get(NOTE) else {
        return;
    };
    let session = &note["sessions"][saved.title()];
    if !session["told_ms"].is_null() || !session["made"].is_null() {
        return;
    }
    let mut out = io::stdout().lock();
    let _ = write!(out, "{}", notice(&saved, &server));
    let import = Import {
        core: core.clone(),
        store,
        config: Config::default(),
        saved,
        runs: true,
    };
    let told = import.change(NOTE, |value| {
        value["sessions"][import.saved.title()]["told_ms"] = json!(SystemClock.now_ms());
    });
    if let Err(error) = told {
        tracing::debug!(
            "the notice about the old server comes again: {}",
            crate::logging::known(&error)
        );
    }
    // The window covers it at once.
    if io::stdin().is_terminal() && out.is_terminal() {
        let _ = write!(out, "\nPress Enter to open Apollo. ");
        let _ = out.flush();
        let _ = io::stdin().read_line(&mut String::new());
    }
}

fn notice(saved: &OldSession, server: &OldServer) -> String {
    let list = |method, name: &str| {
        let answer = call(&server.socket, method).unwrap_or_default();
        answer[name].as_array().cloned().unwrap_or_default()
    };
    let workspaces = list(Method::WorkspaceList(EmptyParams::default()), "workspaces");
    let agents = list(Method::AgentList(EmptyParams::default()), "agents");
    let word = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let mut text = format!(
        "The old Apollo server {} still runs, with {} and {}:\n",
        server.version,
        count(workspaces.len(), "workspace"),
        count(agents.len(), "agent")
    );
    for workspace in &workspaces {
        let here: Vec<String> = agents
            .iter()
            .filter(|agent| agent["workspace_id"] == workspace["workspace_id"])
            .map(|agent| match agent["name"].as_str() {
                Some(name) => format!("{} ({name})", word(&agent["agent"])),
                None => word(&agent["agent"]),
            })
            .collect();
        let panes = workspace["pane_count"].as_u64().unwrap_or(0) as usize;
        text.push_str(&format!(
            "  {}: {}",
            word(&workspace["label"]),
            count(panes, "pane")
        ));
        if !here.is_empty() {
            text.push_str(&format!(", {}", here.join(", ")));
        }
        text.push('\n');
    }
    let session = saved
        .name
        .as_ref()
        .map(|name| format!(" --session {name}"))
        .unwrap_or_default();
    text.push_str("\nThey stay there. To open them, run the old version:\n");
    match old_program(&server.version) {
        Some(program) => text.push_str(&format!("  {}{session}\n", program.display())),
        None => text.push_str(&format!(
            "  apollo{session}, from https://github.com/ForYouzi/apollo-tui/releases/tag/v{}\n",
            server.version
        )),
    }
    text.push_str("To make the same workspaces here:\n");
    text.push_str(&format!("  apollo{session} import\n"));
    text
}

/// The old version where the installer puts it.
fn old_program(version: &str) -> Option<PathBuf> {
    let folder = std::env::home_dir()?.join(".local/opt");
    std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.strip_prefix("apollo-")
                .and_then(|name| name.strip_prefix(version))
                .is_some_and(|commit| commit.starts_with('-'))
        })
        .map(|entry| {
            entry
                .path()
                .join(format!("apollo{}", std::env::consts::EXE_SUFFIX))
        })
        .find(|program| program.is_file())
}
