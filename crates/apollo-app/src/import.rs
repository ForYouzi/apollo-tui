//! `apollo import`: makes the workspaces of the old Apollo server on core, from its saved files.
//! The files and the old server stay as they are.

mod make;
mod plan;
#[cfg(test)]
mod tests;

use apollo_agents::resume;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::api::client::{ApiClient, ApiClientError, ConnectionTarget};
use crate::api::schema::{EmptyParams, Method, PaneProcessInfoParams, PingParams, Request};
use crate::app::on_core::Documents;
use crate::config::Config;
use crate::core::{Attach, Core};
use crate::pane::{PaneLaunchEnv, PaneShellConfig};
use crate::shared::layout::Layout;
use crate::shared::sync::{Clock, Emit, SetError, Store, SystemClock};
pub(crate) use make::RUN_LABEL;
use make::{change, imported, layout, Host, Maker};
use plan::{plan, CommandLine, NewTerminal, Plan};

/// `{sessions: {<old session>: {told_ms}}}`
const NOTE: &str = "tui.import";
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
    crate::platform::begin_cli_output();
    let saved = OldSession::named(from);
    let load = crate::persist::read_saved(&saved.folder);
    if let Some(diagnostic) = &load.diagnostic {
        eprintln!("{diagnostic}");
    }
    let core = match &load.snapshot {
        Some(_) => Some(crate::core::connect()?),
        None => None,
    };
    // All sessions share the plugins, so they come also without a saved session.
    print!("{}", plugins(only_check));
    let (Some(snapshot), Some(core)) = (load.snapshot, core) else {
        eprintln!(
            "No session of the old Apollo server is saved in {}.",
            saved.folder.display()
        );
        eprint!("{}", other_sessions(&saved));
        return Ok(1);
    };

    let host = OnCore::new(core, Config::load().config);
    let old = saved.ask();
    let title = saved.title();
    let command_lines = CommandLines::new(&old);
    let planned = |layout: &Layout| {
        plan(
            &snapshot,
            layout,
            &imported(layout, title),
            Path::is_dir,
            |agent, pane| command_lines.of(agent, pane),
        )
    };
    let (now, _) = layout(&host).map_err(io::Error::other)?;
    let first = planned(&now);
    let nothing_new = || println!("Everything of session {title} is here already.");
    if !first.is_empty() {
        print!("{}", not_brought(&saved, &old, &first));
    }
    if only_check {
        if first.is_empty() {
            nothing_new();
        } else {
            println!("\nWould make: {}", summary(&first));
        }
        print!("{}", other_sessions(&saved));
        return Ok(0);
    }

    let me = format!("{}-{:x}", std::process::id(), SystemClock.random());
    let resumes = matches!(old, OldServer::None);
    let maker = Maker::new(&host, title, resumes, &me).map_err(io::Error::other)?;
    let (made, was_empty) = maker.make(planned).map_err(io::Error::other)?;
    if made.is_empty() {
        nothing_new();
    } else {
        if was_empty {
            crate::app::save_view(&made.view);
        }
        print!("{}", report(&old, &made));
    }
    // What is left of imports that were cut short.
    let left = maker.label_panes().and_then(|()| maker.left_behind());
    match left {
        Ok(left) => print!("{}", left_behind(&left)),
        Err(_) => tracing::debug!("imports from before are not looked at"),
    }
    print!("{}", other_sessions(&saved));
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

/// Brings the plugins that the old server had. All sessions share them.
fn plugins(only_check: bool) -> String {
    use crate::persist::plugin_registry::{add_from, file_of_before};
    let file = file_of_before();
    let added = add_from(&file, only_check).unwrap_or_else(|error| {
        eprintln!("cannot bring the plugins of {}: {error}", file.display());
        Vec::new()
    });
    if added.is_empty() {
        return String::new();
    }
    let what = if only_check { "Would add" } else { "Added" };
    let number = count(added.len(), "plugin");
    format!("{what} {number}: {}\n\n", added.join(", "))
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

/// The old server of a session.
enum OldServer {
    None,
    Runs {
        version: String,
        socket: PathBuf,
    },
    /// Something has the socket but doesn't answer as it should.
    Silent,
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

    fn ask(&self) -> OldServer {
        let mut answer = OldServer::None;
        for socket in self.sockets() {
            match call(&socket, Method::Ping(PingParams::default())) {
                Ok(pong) => {
                    if let Some(version) = pong["version"].as_str() {
                        return OldServer::Runs {
                            version: version.to_owned(),
                            socket,
                        };
                    }
                    answer = OldServer::Silent;
                }
                Err(error) if is_nobody(&error) => {}
                Err(error) => {
                    tracing::debug!(
                        "the old server doesn't answer: {}",
                        crate::logging::known(&error)
                    );
                    answer = OldServer::Silent;
                }
            }
        }
        answer
    }
}

/// Whether no server has the socket.
fn is_nobody(error: &ApiClientError) -> bool {
    matches!(error, ApiClientError::Io(error)
        if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused))
}

/// Calls a method that only looks.
fn call(socket: &Path, method: Method) -> Result<Value, ApiClientError> {
    let request = Request {
        id: "import".into(),
        method,
    };
    let mut answer = ApiClient::for_target(ConnectionTarget::SocketPath(socket.to_owned()))
        .request_value_with_timeout(&request, PATIENCE)?;
    Ok(answer["result"].take())
}

/// How agents run in the panes of an old server. It is asked once for each pane.
struct CommandLines {
    socket: Option<PathBuf>,
    known: RefCell<HashMap<String, Value>>,
}

impl CommandLines {
    fn new(old: &OldServer) -> Self {
        let socket = match old {
            OldServer::Runs { socket, .. } => Some(socket.clone()),
            _ => None,
        };
        Self {
            socket,
            known: RefCell::default(),
        }
    }

    fn of(&self, agent: &str, pane: &str) -> Option<CommandLine> {
        let socket = self.socket.as_ref()?;
        let mut known = self.known.borrow_mut();
        let answer = known.entry(pane.to_owned()).or_insert_with(|| {
            let pane_id = Some(pane.to_owned());
            call(
                socket,
                Method::PaneProcessInfo(PaneProcessInfoParams { pane_id }),
            )
            .unwrap_or_default()
        });
        let agent = apollo_agents::Agent::from_label(agent)?;
        let processes = answer["process_info"]["foreground_processes"].as_array()?;
        processes.iter().find_map(|process| {
            let argv: Vec<String> = serde_json::from_value(process["argv"].clone()).ok()?;
            if !resume::runs(agent, &argv) {
                return None;
            }
            let pid = process["pid"].as_u64()?.try_into().ok()?;
            let folder = resume::folder_variable(agent)
                .and_then(|variable| crate::platform::process_variable(pid, variable));
            Some((argv, folder))
        })
    }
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

/// The real core.
struct OnCore {
    core: Arc<Core>,
    documents: Documents,
    config: Config,
}

impl OnCore {
    fn new(core: Arc<Core>, config: Config) -> Self {
        Self {
            documents: Documents::new(core.clone()),
            core,
            config,
        }
    }

    fn ask(&self, method: &str, params: Value) -> Result<Value, String> {
        self.core
            .call(method, params)
            .map_err(|error| error.to_string())
    }
}

impl Store for OnCore {
    fn get(&self, name: &str) -> Result<(Value, u64), String> {
        self.documents.get(name)
    }

    fn set(&self, name: &str, value: Value, version: u64, emit: &[Emit]) -> Result<u64, SetError> {
        self.documents.set(name, value, version, emit)
    }
}

impl Clock for OnCore {
    fn now_ms(&self) -> u64 {
        SystemClock.now_ms()
    }

    fn random(&self) -> u64 {
        SystemClock.random()
    }

    fn sleep_ms(&self, ms: u64) {
        SystemClock.sleep_ms(ms);
    }
}

impl Host for OnCore {
    fn run(
        &self,
        new: &NewTerminal,
        labels: BTreeMap<&'static str, String>,
    ) -> Result<String, String> {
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
        crate::kitty_graphics::set_enabled(self.config.kitty_graphics_enabled());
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
            labels
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
        .map_err(|error| error.to_string())?;
        let terminal = record["address"].as_str();
        terminal
            .map(str::to_owned)
            .ok_or_else(|| "apollo-core gave no terminal".into())
    }

    fn park(&self, terminals: &[&str]) -> Result<(), String> {
        self.ask("terminal.park", json!({"terminals": terminals}))
            .map(drop)
    }

    fn label(&self, terminal: &str, labels: BTreeMap<&'static str, String>) -> Result<(), String> {
        let params = json!({"terminal": terminal, "labels": labels});
        self.ask("terminal.label", params).map(drop)
    }

    fn list(&self) -> Result<Vec<Value>, String> {
        let mut list = self.ask("terminal.list", json!({}))?;
        serde_json::from_value(list["terminals"].take()).map_err(|error| error.to_string())
    }

    fn end(&self, terminal: &str) {
        let terminal = json!({"terminal": terminal});
        // It may wait, or be over.
        let _ = self.core.call("terminal.kill", terminal.clone());
        if let Err(error) = self.core.call("terminal.rm", terminal) {
            tracing::error!(
                "a terminal of this import is left: {}",
                crate::logging::known(&error)
            );
        }
    }
}

fn not_brought(saved: &OldSession, old: &OldServer, plan: &Plan) -> String {
    let mut text = format!(
        "Import of session {} from {}\n\nWhat does not come along:\n",
        saved.title(),
        saved.folder.display()
    );
    text.push_str("  what the panes show, and their history\n");
    text.push_str(match old {
        OldServer::None => "  the programs: they ended with the old server\n",
        OldServer::Runs { .. } => {
            "  the programs: they go on in the old server, and every pane here gets a new shell\n"
        }
        OldServer::Silent => {
            "  the programs: the old server does not answer, so they may still run there. Every pane here gets a new shell\n"
        }
    });
    for line in &plan.missing {
        text.push_str(&format!("  {line}\n"));
    }
    text
}

fn report(old: &OldServer, made: &Plan) -> String {
    let mut text = format!("\nMade: {}\n", summary(made));
    for space in &made.spaces {
        let name = space
            .name
            .clone()
            .unwrap_or_else(|| crate::workspace::fallback_label_from_cwd(Path::new(&space.cwd)));
        text.push_str(&format!("  {}  {name}\n", space.id));
    }
    let (as_before, unknown): (Vec<_>, Vec<_>) = made
        .terminals
        .iter()
        .filter_map(|new| Some((new, new.command()?)))
        .partition(|(new, _)| new.agent().is_some());
    let mut tell = |agents: Vec<(&NewTerminal, Vec<String>)>, head: &str| {
        if !agents.is_empty() {
            text.push_str(&format!("\n{head}\n"));
        }
        for (new, argv) in agents {
            text.push_str(&format!("  {}  {}\n", new.pane, argv.join(" ")));
        }
    };
    tell(
        as_before,
        match old {
            OldServer::None => {
                "These agents go on with their conversation in the next Apollo window:"
            }
            OldServer::Runs { .. } => {
                "These agents still run in the old server. Stop them there, then go on here with:"
            }
            OldServer::Silent => {
                "The old server does not answer, so these agents may still run there. None was started here. Make sure that they have ended, then go on here with:"
            }
        },
    );
    tell(
        unknown,
        match old {
            OldServer::None => {
                "How these agents were started could not be read, so none was started here: it could have more rights than before. To go on, start them in their pane:"
            }
            _ => {
                "How these agents were started could not be read, and they may still run in the old server. None was started here. Make sure that they have ended, and mind that they could have more rights with:"
            }
        },
    );
    text.push_str("\nThe old files are unchanged.\n");
    text
}

/// What to do about terminals that nothing shows.
fn left_behind(terminals: &[(String, bool)]) -> String {
    if terminals.is_empty() {
        return String::new();
    }
    let mut text = "\nAn import that was cut short left these terminals. No pane shows them. To remove them:\n".to_owned();
    for (terminal, runs) in terminals {
        let how = if *runs { "kill" } else { "rm" };
        text.push_str(&format!("  apollo-core {how} {terminal}\n"));
    }
    text
}

/// Says once that an old server runs, what is in it, and how to go on, before the window opens.
pub(crate) fn tell_about_old_server(core: &Arc<Core>) {
    // Whoever can't press Enter isn't told, and hears of it in the next window.
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return;
    }
    let saved = OldSession::named(crate::session::active_name());
    let OldServer::Runs { version, socket } = saved.ask() else {
        return;
    };
    let host = OnCore::new(core.clone(), Config::default());
    let title = saved.title();
    let (Ok((note, _)), Ok((now, _))) = (host.get(NOTE), layout(&host)) else {
        return;
    };
    if !note["sessions"][title]["told_ms"].is_null() || !imported(&now, title).is_empty() {
        return;
    }
    // Before the wait: a start that ends there must not ask again.
    let told = change(&host, NOTE, |value| {
        value["sessions"][title]["told_ms"] = json!(SystemClock.now_ms());
    });
    let mut out = io::stdout().lock();
    let _ = write!(out, "{}", notice(&saved, &version, &socket));
    if told.is_err() {
        tracing::debug!("the notice about the old server comes again: it was not noted");
        return;
    }
    // The window covers it at once.
    let _ = write!(out, "\nPress Enter to open Apollo. ");
    let _ = out.flush();
    let _ = io::stdin().read_line(&mut String::new());
}

fn notice(saved: &OldSession, version: &str, socket: &Path) -> String {
    let list = |method, name: &str| {
        let answer = call(socket, method).unwrap_or_default();
        answer[name].as_array().cloned().unwrap_or_default()
    };
    let workspaces = list(Method::WorkspaceList(EmptyParams::default()), "workspaces");
    let agents = list(Method::AgentList(EmptyParams::default()), "agents");
    let word = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let mut text = format!(
        "The old Apollo server {} still runs, with {} and {}:\n",
        version,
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
    match old_program(version) {
        Some(program) => text.push_str(&format!("  {}{session}\n", program.display())),
        None => text.push_str(&format!(
            "  apollo{session}, from https://github.com/apollo-dev-tools/apollo-tui/releases/tag/v{version}\n"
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
