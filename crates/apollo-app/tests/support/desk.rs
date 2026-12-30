//! Panes whose programs get lost, on the core of one test, with a fake agent in `PATH`.
#![allow(dead_code)]

use std::os::unix::fs::{symlink, PermissionsExt};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[path = "world.rs"]
pub mod world;
use world::{World, PATIENCE};

/// An agent that notes each start with its arguments and its folder.
const AGENT: &str = r#"#!/bin/sh
echo "$* in $(pwd -P)" >>"$HOME/starts"
echo "agent $*"
exec sleep 300
"#;

pub struct Desk(World);

/// A window that ends before its input closes: that sends ctrl+d, which ends the shell in front.
pub struct Window(world::Window);

impl std::ops::Deref for Window {
    type Target = world::Window;

    fn deref(&self) -> &world::Window {
        &self.0
    }
}

impl Window {
    /// How it ended, when it did.
    pub fn ended(&mut self) -> Option<portable_pty::ExitStatus> {
        self.0.child.try_wait().unwrap()
    }
}

impl std::ops::Deref for Desk {
    type Target = World;

    fn deref(&self) -> &World {
        &self.0
    }
}

impl Desk {
    /// `None` without a core to test with.
    pub fn new(name: &str) -> Option<Self> {
        let mut world = World::new(name)?;
        // One folder with core and the agent is all of `PATH`.
        let programs = world.root.join("bin");
        std::fs::create_dir_all(&programs).unwrap();
        symlink(world.core.join("apollo-core"), programs.join("apollo-core")).unwrap();
        let agent = programs.join("claude");
        std::fs::write(&agent, AGENT).unwrap();
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
        world.core = programs;
        for folder in ["h/one", "h/two"] {
            std::fs::create_dir_all(world.root.join(folder)).unwrap();
        }
        Some(Self(world))
    }

    /// Puts another agent in its place. It runs as npm installs one: a script that a shell runs
    /// under its own name is no `claude` to those who look at the processes.
    pub fn agent(&self, script: &str) {
        let node = self.core.join("node");
        if !node.exists() {
            symlink("/bin/bash", node).unwrap();
        }
        // By its path: the shell of a pane can have a real Node before it in `PATH`.
        let script = format!("#!{}\n{script}", self.core.join("node").display());
        std::fs::write(self.core.join("claude"), script).unwrap();
    }

    /// Types a line into a pane.
    pub fn types(&self, pane: &str, line: &str) {
        let output = self.run(&["pane", "run", pane, line]);
        assert!(output.status.success(), "{line}: {output:?}");
    }

    pub fn window(&self) -> Window {
        Window(world::Window::open(self, &[]))
    }

    pub fn folder(&self, name: &str) -> String {
        let home = std::fs::canonicalize(self.root.join("h")).unwrap();
        home.join(name).display().to_string()
    }

    pub fn layout(&self) -> Value {
        self.call("doc.get", json!({"name": "apollo.layout"}))["value"].clone()
    }

    /// Changes a document. When somebody else wrote it meanwhile, it changes that.
    pub fn change(&self, name: &str, change: impl Fn(&mut Value)) {
        loop {
            let mut document = self.call("doc.get", json!({"name": name}));
            change(&mut document["value"]);
            let params = json!({"name": name, "value": document["value"],
                "version": document["version"]});
            match self.try_call("doc.set", params) {
                Ok(_) => return,
                Err(error) => assert_eq!(error["data"]["kind"], "conflict", "{error}"),
            }
        }
    }

    /// A workspace in a folder; gives the id of its pane.
    pub fn workspace(&self, folder: &str) -> String {
        let created = self.json(&["workspace", "create", "--cwd", &self.folder(folder)]);
        created["result"]["root_pane"]["pane_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{created}"))
            .to_owned()
    }

    pub fn split(&self, pane: &str, folder: &str) -> String {
        let folder = self.folder(folder);
        let args = [
            "pane",
            "split",
            pane,
            "--direction",
            "right",
            "--cwd",
            &folder,
        ];
        let split = self.json(&args);
        split["result"]["pane"]["pane_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{split}"))
            .to_owned()
    }

    pub fn pane(&self, id: &str) -> Value {
        let layout = self.layout();
        let tabs = layout["workspaces"].as_array().into_iter().flatten();
        let mut tabs = tabs.flat_map(|space| space["tabs"].as_array().into_iter().flatten());
        tabs.find_map(|tab| tab["panes"].get(id).cloned())
            .unwrap_or_else(|| panic!("no {id} in {layout}"))
    }

    pub fn terminal(&self, pane: &str) -> String {
        self.pane(pane)["terminal"].as_str().unwrap().to_owned()
    }

    pub fn record(&self, terminal: &str) -> Value {
        self.call("terminal.get", json!({"terminal": terminal}))
    }

    pub fn records(&self) -> Vec<Value> {
        let list = self.call("terminal.list", json!({}));
        let all = list["terminals"].as_array().unwrap();
        // Not the helper.
        let mut own: Vec<_> = all
            .iter()
            .filter(|record| record["labels"]["apollo.pane"].is_string())
            .cloned()
            .collect();
        own.sort_by_key(|record| record["address"].to_string());
        own
    }

    pub fn all_run(&self, count: usize) {
        self.until("every terminal runs", || {
            let records = self.records();
            records.len() == count && records.iter().all(|record| record["pid"].is_u64())
        });
    }

    pub fn text(&self, terminal: &str) -> String {
        self.call("terminal.read", json!({"terminal": terminal}))["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    pub fn starts(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.folder("starts")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    /// What the hook of an agent does. It says that the shell of the pane is one, which started so
    /// much later.
    pub fn conversation(&self, pane: &str, session: &str, started_ms: u64) {
        let terminal = self.terminal(pane);
        let shell = self.record(&terminal)["pid"].clone();
        let known = self.call("terminal.processes", json!({"terminal": terminal}));
        let mut known = known["processes"].as_array().unwrap().iter();
        let started = known.find(|one| one["pid"] == shell).unwrap()["started_ms"].as_u64();
        self.told(pane, session, &shell, started.unwrap() + started_ms);
        let argv = ["claude", "--resume", session];
        let key = format!("claude/{session}");
        self.call(
            "terminal.resume",
            json!({"terminal": terminal, "argv": argv, "key": key}),
        );
    }

    /// The labels of an agent that is this process.
    pub fn told(&self, pane: &str, session: &str, pid: &Value, started_ms: u64) {
        let argv = r#"["claude","--resume","{conversation}"]"#;
        let resume =
            format!(r#"{{"agent":"claude","pid":{pid},"started_ms":{started_ms},"argv":{argv}}}"#);
        let labels = json!({
            "apollo.conversation": format!("claude/{session}"),
            "apollo.conversation-pid": pid.to_string(),
            "apollo.resume": resume,
        });
        let terminal = self.terminal(pane);
        self.call(
            "terminal.label",
            json!({"terminal": terminal, "labels": labels}),
        );
    }

    /// How the agent of a pane starts again, as its label says it.
    pub fn way_back(&self, pane: &str) -> Value {
        let labels = self.record(&self.terminal(pane))["labels"].take();
        serde_json::from_str(labels["apollo.resume"].as_str().unwrap_or("null")).unwrap()
    }

    /// Core, and the processes that hold its programs: after an update the old one stays beside
    /// the new one.
    pub fn processes(&self) -> (i32, Vec<i32>) {
        let status = self.call("server.status", json!({}));
        let pid = |of: &Value| of["pid"].as_i64().unwrap() as i32;
        let holders = status["holders"].as_array().unwrap();
        (pid(&status), holders.iter().map(pid).collect())
    }

    /// Core and the processes that hold its programs end at once, as when the power goes.
    pub fn crash(&self) {
        let (core, holders) = self.processes();
        for pid in [core].into_iter().chain(holders) {
            // SAFETY: only sends a signal.
            assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    pub fn stop(&self) {
        let _ = self
            .command(self.core.join("apollo-core"), &["server", "stop"])
            .output();
    }

    pub fn until(&self, what: &str, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + PATIENCE;
        while !done() {
            if Instant::now() >= end {
                let records = self.records();
                let known = records
                    .iter()
                    .map(|record| self.about_terminal(record["address"].as_str().unwrap()));
                panic!("{what}:\n{}", known.collect::<Vec<_>>().join("\n\n"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
