//! The files of plugins on another machine. They live there and their commands run there, though only
//! apollo-core is there and no Apollo. What runs there is the git of that machine, and small programs
//! of its system.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use apollo_hooks::Places;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use serde_json::{json, Value};

use crate::api::schema::{InstalledPluginInfo, PluginPlatform};
use crate::core::Core;
use crate::place::{Ended, Facts, Place, Run, POWERSHELL};
use crate::plugin_hooks::{folders_of_table, root_of_run, Plugins};

const GIT: Duration = Duration::from_secs(600);
const BUILD: Duration = Duration::from_secs(3600);
/// How long a job may take that only looks at files.
const SHORT: Duration = Duration::from_secs(30);
/// In the folder of an installation while somebody works at it.
const BUILDING: &str = ".building";

/// Prints the real path of the installations, those that nobody has worked at for a day, the
/// commands of plugins that did not end, and the files with the hooks of each client.
const LOOK: &str = r#"
cd -P "$APOLLO_PATH" 2>/dev/null || exit 0
pwd -P
for one in */*/; do
    [ -d "$one/checkout" ] && [ -z "$(find "$one/.building" -mmin -1440 2>/dev/null)" ] && echo "old ${one%/}"
done
cd "$APOLLO_RUNS" 2>/dev/null || exit 0
for one in */going/[0-9]*; do
    run=${one%/going/*}/runs/${one##*/}
    [ ! -e "$one" ] || [ -e "$run/code" ] || echo "runs $run"
done
for one in */tables/*; do [ ! -e "$one" ] || echo "table $one"; done
exit 0
"#;
/// The same for PowerShell, whose output only has plain names.
const LOOK_WINDOWS: &str = r#"
''
if ([System.IO.Directory]::Exists($env:APOLLO_PATH)) {
    Get-ChildItem $env:APOLLO_PATH -Directory | Get-ChildItem -Directory | ForEach-Object {
        $new = Get-Item (Join-Path $_.FullName '.building') -Force -ErrorAction SilentlyContinue
        if ([System.IO.Directory]::Exists("$($_.FullName)\checkout") -and
            -not ($new -and $new.LastWriteTime -gt (Get-Date).AddDays(-1))) { "old $($_.Parent.Name)\$($_.Name)" }
    }
}
if ([System.IO.Directory]::Exists($env:APOLLO_RUNS)) {
    Get-ChildItem $env:APOLLO_RUNS -Directory | ForEach-Object {
        $all = $_; $going = Join-Path $all.FullName 'going'
        if ([System.IO.Directory]::Exists($going)) {
            Get-ChildItem $going -File | Where-Object {
                -not [System.IO.File]::Exists("$($all.FullName)\runs\$($_.Name)\code")
            } | ForEach-Object { "runs $($all.Name)\runs\$($_.Name)" }
        }
        $tables = Join-Path $all.FullName 'tables'
        if ([System.IO.Directory]::Exists($tables)) {
            Get-ChildItem $tables -File | ForEach-Object { "table $($all.Name)\tables\$($_.Name)" }
        }
    }
}
"#;

/// The machine of this process, if it is another one.
#[derive(Clone)]
pub(crate) struct There {
    core: Arc<Core>,
    facts: Facts,
}

static PLACES: OnceLock<Places> = OnceLock::new();

/// The machine whose plugins this process works with, unless it is this computer.
pub(crate) fn there() -> Option<There> {
    match crate::place::place() {
        Place::There { core, facts } => Some(There {
            core: core.clone(),
            facts: facts.clone(),
        }),
        Place::Here(_) => None,
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

impl There {
    fn place(&self) -> Place {
        Place::There {
            core: self.core.clone(),
            facts: self.facts.clone(),
        }
    }

    pub(crate) fn platform(&self) -> PluginPlatform {
        match self.facts.os.as_str() {
            "macos" => PluginPlatform::Macos,
            "windows" => PluginPlatform::Windows,
            _ => PluginPlatform::Linux,
        }
    }

    fn plugins(&self) -> Plugins {
        Plugins::of(&self.core)
    }

    /// The folder of Apollo's settings.
    pub(crate) fn config_dir(&self) -> PathBuf {
        let app = crate::config::app_dir_name();
        self.place().join(&self.facts.config_home, app)
    }

    /// Where things are there. Asks for it once.
    fn places(&self) -> io::Result<&'static Places> {
        if PLACES.get().is_none() {
            self.manifests(&[])?;
        }
        PLACES.get().ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    /// The folder of Apollo's state.
    pub(crate) fn state_dir(&self) -> PathBuf {
        match self.places() {
            Ok(places) => self.place().join(Path::new(&places.state), crate::config::app_dir_name()),
            Err(error) => {
                tracing::debug!(
                    "the state folder is a guess: {}",
                    crate::logging::known(&error)
                );
                let app = format!(".local/state/{}", crate::config::app_dir_name());
                self.place().join(&self.facts.home, &app)
            }
        }
    }

    /// What plugins there get as `APOLLO_BIN_PATH`: it only says that Apollo isn't there.
    pub(crate) fn stand_in(&self) -> io::Result<PathBuf> {
        let name = if self.facts.is_windows() {
            "apollo.cmd"
        } else {
            "apollo"
        };
        let base = Path::new(&self.places()?.base);
        Ok(self.place().join(base, name))
    }

    /// Reads manifests, each given by its path or its folder.
    pub(crate) fn manifests(&self, paths: &[&str]) -> io::Result<Vec<Option<apollo_hooks::Found>>> {
        let (places, manifests) = self.plugins().hooks().manifests(paths).map_err(failed)?;
        let _ = PLACES.set(places);
        Ok(manifests)
    }

    /// Makes folders and those above them.
    pub(crate) fn make_folders(&self, folders: &[&Path]) -> io::Result<()> {
        for folder in folders {
            self.place().make_folder(folder)?;
        }
        Ok(())
    }

    pub(crate) fn read(&self, path: &Path) -> io::Result<String> {
        self.place().read_text(path)
    }

    /// Writes a file that still is `before`; `None` is one that isn't there. Core says `conflict`
    /// when it is not.
    pub(crate) fn replace(
        &self,
        path: &Path,
        before: Option<&str>,
        content: &str,
    ) -> io::Result<()> {
        let mut write = json!({"path": text(path), "data": BASE64.encode(content)});
        match before {
            Some(before) => write["replaces"] = json!(BASE64.encode(before)),
            None => write["create"] = json!(true),
        }
        self.core.call("file.write", write)?;
        Ok(())
    }

    /// A folder in the folder of plugins that nobody else gets.
    fn new_folder(&self, inside: &str, name: Option<&str>) -> io::Result<PathBuf> {
        let place = self.place();
        let mut folder = place.join(&crate::plugin_paths::managed_plugins_dir(), inside);
        if let Some(name) = name {
            folder = place.join(&folder, name);
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let own = format!("{}-{}", std::process::id(), now.unwrap_or_default().as_nanos());
        let folder = place.join(&folder, &own);
        place.make_folder(&folder)?;
        Ok(folder)
    }

    /// Gets a repository into a new folder. Gives that and the commit.
    pub(crate) fn get(&self, url: &str, reference: &str) -> io::Result<(PathBuf, String)> {
        let folder = self.new_folder(".new", None)?;
        let got = self.git(&folder, url, reference);
        if got.is_err() {
            let _ = self.remove(&folder);
        }
        Ok((folder, got?))
    }

    fn git(&self, folder: &Path, url: &str, reference: &str) -> io::Result<String> {
        let place = self.place();
        let run = |args: &[&str]| {
            let ended = place.run(&Run {
                argv: &[&["git"], args].concat(),
                cwd: Some(folder),
                env: &[("GIT_TERMINAL_PROMPT", "0")],
                limit: GIT,
                ..Run::default()
            })?;
            if ended.succeeded() {
                Ok(ended.text())
            } else {
                Err(io::Error::other(format!("git failed: {}", ended.failure("git"))))
            }
        };
        run(&["init"])?;
        run(&["remote", "add", "--", "origin", url])?;
        run(&["fetch", "--depth", "1", "--", "origin", reference])?;
        run(&["checkout", "--detach", "FETCH_HEAD"])?;
        run(&["rev-parse", "HEAD"])
    }

    /// Where a path in this folder leads, if it is a link.
    pub(crate) fn link(&self, folder: &Path, path: &str) -> io::Result<Option<String>> {
        let path = text(&self.place().join(folder, path));
        let found = self.core.call("file.stat", json!({"path": path}))?;
        if found["kind"] != "link" {
            return Ok(None);
        }
        let to = found["to"].as_str().ok_or_else(|| io::Error::other("a link leads nowhere"))?;
        Ok(Some(to.to_owned()))
    }

    /// Moves what `get` made to where plugins stay. Gives the folder of the installation, with the
    /// repository in `checkout`.
    pub(crate) fn place_checkout(&self, plugin_id: &str, checkout: &Path) -> io::Result<PathBuf> {
        let name = crate::api::schema::plugin_managed_path_component(plugin_id);
        let folder = self.new_folder("installations", Some(&name))?;
        let place = self.place();
        place.write(&place.join(&folder, BUILDING), b"")?;
        place.move_folder(checkout, &place.join(&folder, "checkout"))?;
        Ok(folder)
    }

    /// Nobody works at this installation any more.
    pub(crate) fn built(&self, installation: &Path) -> io::Result<()> {
        let place = self.place();
        place.remove_file(&place.join(installation, BUILDING))
    }

    /// Removes what `get` or `place_checkout` made.
    pub(crate) fn remove(&self, folder: &Path) -> io::Result<()> {
        self.place().remove_folder(folder)
    }

    /// Runs a command that builds a plugin, in its folder.
    pub(crate) fn build(&self, folder: &Path, command: &[String]) -> io::Result<Ended> {
        let place = self.place();
        let (program, args) = command
            .split_first()
            .ok_or_else(|| io::Error::other("build command must not be empty"))?;
        let program = text(&place.program(program, folder));
        // It is no program of a pane.
        let (mut argv, mut env) = (Vec::new(), Vec::new());
        for name in ["APC_SESSION", "APC_SOCKET", "APC_TERMINAL_ID"] {
            if self.facts.is_windows() {
                env.push((name, ""));
            } else {
                argv.extend(["-u", name]);
            }
        }
        if !argv.is_empty() {
            argv.insert(0, "env");
        }
        argv.push(&program);
        argv.extend(args.iter().map(String::as_str));
        place.run(&Run {
            argv: &argv,
            cwd: Some(folder),
            env: &env,
            limit: BUILD,
            ..Run::default()
        })
    }

    /// Asks the core of another session there, or any without one.
    fn ask_core(&self, args: &[&str], session: Option<&str>, asks: &[Value]) -> io::Result<Vec<Value>> {
        let place = self.place();
        // Not every PATH has the folder in which core puts itself.
        let own = if self.facts.is_windows() {
            let data = place.variables(&["LOCALAPPDATA"])?.into_values().next().unwrap_or_default();
            place.join(Path::new(&data), r"Programs\apollo-core\apollo-core.exe")
        } else {
            place.join(&self.facts.home, ".local/bin/apollo-core")
        };
        let input: String = asks.iter().map(|ask| format!("{ask}\n")).collect();
        let env: Vec<_> = session.map(|name| ("APC_SESSION", name)).into_iter().chain([("APC_SOCKET", "")]).collect();
        let ask = |program: &str| {
            place.run(&Run {
                argv: &[&[program], args].concat(),
                env: if session.is_some() { &env } else { &[] },
                input: Some(input.as_bytes()),
                limit: SHORT,
                ..Run::default()
            })
        };
        let ended = ask("apollo-core").ok().filter(|ended| ended.code != Some(127));
        let ended = ended.map_or_else(|| ask(&text(&own)), Ok)?;
        if !ended.succeeded() {
            return Err(io::Error::other(ended.failure("apollo-core")));
        }
        let lines = String::from_utf8_lossy(&ended.stdout).into_owned();
        lines.lines().map(|line| serde_json::from_str(line).map_err(io::Error::other)).collect()
    }

    /// The folders that any session there uses: those of its plugins and of its terminals.
    fn folders_in_use(&self) -> io::Result<Vec<String>> {
        let sessions = self.ask_core(&["--json", "server", "ls"], None, &[])?;
        let sessions = sessions.first().and_then(|all| all["sessions"].as_array());
        let sessions = sessions.ok_or_else(|| io::Error::other("core names no sessions"))?;
        let ask = |id: u64, method: &str, params: Value| json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let asks = [
            ask(1, "terminal.list", json!({})),
            ask(2, "doc.get", json!({"name": crate::persist::plugin_registry::DOCUMENT})),
        ];
        let mut used = Vec::new();
        for session in sessions.iter().filter(|session| session["running"] == true) {
            let name = session["session"].as_str().unwrap_or_default();
            let answers = self.ask_core(&["connect"], Some(name), &asks)?;
            let [terminals, plugins] = &answers[..] else {
                return Err(io::Error::other("a session there does not answer"));
            };
            let list = |answer: &Value, at: &str| {
                let all = answer["result"].pointer(at).and_then(Value::as_array).cloned();
                all.unwrap_or_default()
            };
            if !terminals["result"].is_object() || !plugins["result"].is_object() {
                return Err(io::Error::other("a session there does not answer"));
            }
            for terminal in list(terminals, "/terminals") {
                for folder in [&terminal["cwd"], &terminal["foreground"]["cwd"]] {
                    used.extend(folder.as_str().map(str::to_owned));
                }
            }
            for plugin in list(plugins, "/value/plugins") {
                used.extend(plugin["plugin_root"].as_str().map(str::to_owned));
            }
        }
        Ok(used)
    }

    /// Removes installed files that no plugin, no command, no hook and no terminal uses. All stay when
    /// that is not known.
    pub(crate) fn clean(&self, plugins: &[InstalledPluginInfo]) -> io::Result<()> {
        let place = self.place();
        let all = place.join(&crate::plugin_paths::managed_plugins_dir(), "installations");
        let runs = place.join(Path::new(&self.places()?.base), "sessions");
        let argv = if self.facts.is_windows() {
            [&POWERSHELL[..], &[LOOK_WINDOWS]].concat()
        } else {
            vec!["sh", "-c", LOOK]
        };
        let (path, sessions) = (text(&all), text(&runs));
        let ended = place.run(&Run {
            argv: &argv,
            env: &[("APOLLO_PATH", path.as_str()), ("APOLLO_RUNS", sessions.as_str())],
            limit: SHORT,
            ..Run::default()
        })?;
        if !ended.succeeded() {
            return Err(io::Error::other(ended.failure("looking for old plugins")));
        }
        let said = String::from_utf8_lossy(&ended.stdout).into_owned();
        let mut lines = said.lines().map(str::trim_end);
        let real = lines.next().filter(|real| !real.is_empty()).map_or(all, PathBuf::from);
        let (mut old, mut used) = (Vec::new(), Vec::new());
        for line in lines {
            if let Some(name) = line.strip_prefix("old ") {
                old.push(place.join(&real, name));
            } else if let Some(name) = line.strip_prefix("runs ") {
                // It can have ended since.
                let root = place.join(&place.join(&runs, name), "root");
                used.extend(root_of_run(|| place.read_text(&root)));
            } else if let Some(name) = line.strip_prefix("table ") {
                match place.read_text(&place.join(&runs, name)) {
                    Ok(table) => used.extend(folders_of_table(&table)),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
        }
        if old.is_empty() {
            return Ok(());
        }
        used.extend(plugins.iter().map(|plugin| plugin.plugin_root.clone()));
        used.extend(self.folders_in_use()?);
        for folder in old {
            if !used.iter().any(|used| is_inside(used, &text(&folder), self.facts.is_windows())) {
                place.remove_folder(&folder)?;
            }
        }
        Ok(())
    }
}

fn is_inside(path: &str, folder: &str, windows: bool) -> bool {
    let same = |text: &str| {
        let text = text.trim_end_matches(['/', '\\']);
        if windows { text.replace('/', "\\").to_lowercase() } else { text.to_owned() }
    };
    let slash = if windows { "\\" } else { "/" };
    let (path, folder) = (same(path), same(folder));
    path == folder || path.starts_with(&(folder + slash))
}

fn failed(error: apollo_hooks::Error) -> io::Error {
    io::Error::other(error)
}

#[cfg(test)]
mod tests {
    use super::is_inside;

    #[test]
    fn a_folder_is_used_by_what_is_in_it_and_by_nothing_beside_it() {
        assert!(is_inside("/p/a/1", "/p/a/1", false) && is_inside("/p/a/1/checkout/x", "/p/a/1", false));
        assert!(!is_inside("/p/a/10/checkout", "/p/a/1", false) && !is_inside("/p/a", "/p/a/1", false));
        assert!(!is_inside("/P/a/1", "/p/a/1", false) && is_inside(r"c:\P\a/1\x", r"C:\p\a\1", true));
    }
}
