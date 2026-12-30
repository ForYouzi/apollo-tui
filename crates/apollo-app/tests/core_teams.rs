//! Teams from commands alone, with the real program on a real core and no window open. The agents
//! are scripts in panes, and their hooks are commands of these tests.
#![cfg(unix)]

use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

#[path = "support/world.rs"]
mod world;
use world::{wait_until, World};

/// An agent that says nothing and waits.
const AGENT: &str = "#!/bin/sh\nwhile read -r word; do [ \"$word\" = quit ] && exit; done\n";
const BODY: &str = "synthetic-body-of-a-message";

struct Agent {
    name: String,
    pane: String,
    identity: Value,
    token: PathBuf,
}

/// A core with a team and its members, which run in panes.
struct Team {
    world: World,
    /// The folder with the credentials.
    tokens: PathBuf,
    agents: Vec<Agent>,
}

impl Team {
    fn new(name: &str, agents: &[&str]) -> Option<Self> {
        let world = World::new(name)?;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(world.root.join("tokens"))
            .unwrap();
        // On macOS `/tmp` is a link, which a folder with credentials must not be.
        let tokens = world.root.join("tokens").canonicalize().unwrap();
        let programs = world.root.join("h/bin");
        std::fs::create_dir_all(&programs).unwrap();
        std::fs::write(programs.join("claude"), AGENT).unwrap();
        std::fs::set_permissions(
            programs.join("claude"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        world.json(&["team", "create", "demo"]);
        let mut team = Self {
            world,
            tokens,
            agents: Vec::new(),
        };
        for name in agents {
            let agent = team.start(name);
            let enroll = json!({"team": "demo", "alias": name,
                                "expected_identity": agent.identity});
            let enrolled = team.call("team.enroll", &enroll);
            assert_eq!(enrolled["result"]["member"]["current_alias"], *name);
            let token = enrolled["result"]["credential"].as_str().unwrap();
            save_token(&agent.token, token);
            team.agents.push(agent);
        }
        Some(team)
    }

    /// Runs an agent in a new pane, and gives it a name.
    fn start(&self, name: &str) -> Agent {
        let world = &self.world;
        let folder = world.root.to_str().unwrap();
        let made = world.result(&["workspace", "create", "--cwd", folder]);
        let pane = made["root_pane"]["pane_id"].as_str().unwrap().to_owned();
        self.works(&["pane", "run", &pane, "claude"]);
        wait_until("the agent runs", || {
            world.run(&["agent", "get", &pane]).status.success()
        });
        self.talks(&pane, &format!("session-of-{name}"), "startup");
        self.works(&["agent", "rename", &pane, name]);
        Agent {
            name: name.to_owned(),
            identity: world.result(&["agent", "resolve", name])["identity"].take(),
            token: self.tokens.join(name),
            pane,
        }
    }

    /// The hook of an agent: it has this conversation open now.
    fn talks(&self, pane: &str, session: &str, start: &str) {
        let source = ["--source", "apollo:claude", "--agent", "claude"];
        let session = [
            "--agent-session-id",
            session,
            "--session-start-source",
            start,
        ];
        let hook = ["pane", "report-agent-session", pane];
        self.works(&[&hook[..], &source, &session].concat());
    }

    fn works(&self, args: &[&str]) {
        let output = self.world.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
    }

    fn call(&self, method: &str, params: &Value) -> Value {
        self.world
            .json(&["api", "call", method, &params.to_string()])
    }

    fn token(&self, agent: usize) -> &str {
        self.agents[agent].token.to_str().unwrap()
    }

    fn message(&self, from: usize, to: usize, key: &str, body: &str) -> String {
        let token = std::fs::read_to_string(&self.agents[from].token).unwrap();
        json!({"credential": token.trim(), "to": self.agents[to].name, "idempotency_key": key,
               "expected_identity": self.agents[to].identity, "body": body})
        .to_string()
    }

    fn send(&self, from: usize, to: usize, key: &str, body: &str) -> Value {
        let message = self.message(from, to, key, body);
        self.world.json(&["api", "call", "team.send", &message])["result"]["receipt"].take()
    }

    fn poll(&self, agent: usize) -> Vec<Value> {
        let args = [
            "team",
            "poll",
            "--credential-file",
            self.token(agent),
            "--limit",
            "32",
        ];
        let polled = self.world.result(&args);
        assert_eq!(polled["type"], "team_messages");
        polled["messages"].as_array().unwrap().clone()
    }

    /// The code that a command about the team fails with.
    fn fails(&self, args: &[&str]) -> Value {
        let (code, said) = self.world.fails(args);
        assert_eq!(code, 1, "{said}");
        assert!(!said.contains(BODY), "{said}");
        let error: Value = serde_json::from_str(&said).unwrap();
        error["error"]["code"].clone()
    }
}

fn save_token(file: &Path, token: &str) {
    assert_eq!(token.len(), 64);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)
        .unwrap();
    std::io::Write::write_all(&mut file, format!("{token}\n").as_bytes()).unwrap();
}

/// Every file below `folder` that has one of `texts` in it.
fn files_with(folder: &Path, texts: &[String]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            found.extend(files_with(&path, texts));
        } else if kind.is_file() {
            let mut bytes = Vec::new();
            std::fs::File::open(&path)
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            let bytes = String::from_utf8_lossy(&bytes);
            if texts.iter().any(|text| bytes.contains(text.as_str())) {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn a_team_works_from_commands_and_ends_with_core() {
    let Some(team) = Team::new("team", &["author", "reviewer"]) else {
        return;
    };
    let world = &team.world;
    let members = world.result(&["team", "members", "demo"]);
    assert_eq!(members["members"].as_array().unwrap().len(), 2);
    assert_eq!(members["members"][1]["current_alias"], "reviewer");
    assert_eq!(team.fails(&["team", "create", "demo"]), "already_exists");

    let first = team.send(0, 1, "review-1", BODY);
    let body = team.tokens.join("body");
    std::fs::write(&body, BODY).unwrap();
    let author = team.token(0);
    let retry = |body: &Path| {
        [
            "team",
            "send",
            "--credential-file",
            author,
            "--retry",
            "--id",
            "review-1",
        ]
        .into_iter()
        .chain(["--body-file", body.to_str().unwrap()])
        .map(str::to_owned)
        .collect::<Vec<_>>()
    };
    let args = retry(&body);
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    assert_eq!(world.result(&args)["receipt"], first, "the first answer");
    std::fs::write(&body, "another text").unwrap();
    assert_eq!(team.fails(&args), "idempotency_conflict");
    let mut unknown = args.clone();
    unknown[6] = "review-2";
    assert_eq!(team.fails(&unknown), "not_found");

    for _ in 0..2 {
        let polled = team.poll(1);
        assert_eq!(polled.len(), 1);
        assert_eq!(polled[0]["body"], BODY);
        assert_eq!(polled[0]["sender_alias"], "author");
        assert_eq!(polled[0]["message_id"], first["message_id"]);
    }
    let id = first["message_id"].as_str().unwrap();
    let reviewer = team.token(1);
    assert_eq!(
        team.fails(&["team", "ack", id, "--credential-file", author]),
        "not_found"
    );
    let acked = world.result(&["team", "ack", id, "--credential-file", reviewer]);
    assert_eq!(acked["receipt"]["status"], "acked");
    assert!(team.poll(1).is_empty());

    // Nothing of it is in a file of core or Apollo, only in those that were made here.
    team.send(0, 1, "review-3", BODY);
    let mut secrets = vec![BODY.to_owned()];
    for agent in &team.agents {
        secrets.push(std::fs::read_to_string(&agent.token).unwrap().trim().into());
    }
    let mut found = files_with(&world.root.canonicalize().unwrap(), &secrets);
    found.sort();
    let mut tokens: Vec<_> = team.agents.iter().map(|one| one.token.clone()).collect();
    tokens.sort();
    assert_eq!(found, tokens);

    let member = members["members"][1]["member_id"].as_str().unwrap();
    world.json(&["team", "revoke", "demo", member]);
    assert_eq!(
        team.fails(&["team", "poll", "--credential-file", reviewer]),
        "unauthorized"
    );
    world.json(&["team", "delete", "demo"]);
    assert_eq!(team.fails(&["team", "members", "demo"]), "not_found");
    let left = world.call("doc.list", json!({"prefix": "tui.team."}));
    assert_eq!(left["docs"], json!([]));

    world.json(&["team", "create", "again"]);
    assert!(world.run(&["server", "stop", "--all"]).status.success());
    assert_eq!(team.fails(&["team", "members", "again"]), "not_found");
}

#[test]
fn two_processes_that_send_at_once_lose_and_double_nothing() {
    let Some(team) = Team::new("sends", &["one", "two", "all"]) else {
        return;
    };
    std::thread::scope(|scope| {
        for from in [0, 1] {
            // Two processes for each sender, with the same messages.
            for _ in 0..2 {
                let team = &team;
                scope.spawn(move || {
                    for index in 0..6 {
                        team.send(from, 2, &format!("key-{index}"), &format!("{from} {index}"));
                    }
                });
            }
        }
    });
    let polled = team.poll(2);
    let mut bodies: Vec<_> = polled
        .iter()
        .map(|one| one["body"].as_str().unwrap())
        .collect();
    for from in [0, 1] {
        let own: Vec<_> = bodies
            .iter()
            .filter(|body| body.starts_with(&from.to_string()))
            .collect();
        assert!(own.is_sorted(), "{own:?}");
    }
    bodies.sort();
    let mut sent: Vec<_> = (0..12).map(|at| format!("{} {}", at / 6, at % 6)).collect();
    sent.sort();
    assert_eq!(bodies, sent);
}

#[test]
fn of_two_messages_with_one_key_at_once_one_is_sent() {
    let Some(team) = Team::new("key", &["sender", "one", "two"]) else {
        return;
    };
    for round in 0..5 {
        let key = format!("key-{round}");
        let sends = [1, 2].map(|to| {
            let message = team.message(0, to, &key, BODY);
            let mut send = team.world.apollo(&["api", "call", "team.send", &message]);
            send.stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            send.spawn().unwrap()
        });
        let ends = sends.map(|send| send.wait_with_output().unwrap());
        let refused: Vec<_> = ends.iter().filter(|end| !end.status.success()).collect();
        assert_eq!(refused.len(), 1, "{ends:?}");
        let said: Value = serde_json::from_slice(&refused[0].stderr).unwrap();
        assert_eq!(said["error"]["code"], "idempotency_conflict");
    }
    assert_eq!(team.poll(1).len() + team.poll(2).len(), 5);
}

#[test]
fn an_agent_that_was_replaced_or_ended_is_no_member_any_more() {
    let Some(team) = Team::new("other", &["sender", "changes", "ends"]) else {
        return;
    };
    let world = &team.world;
    for to in [1, 2] {
        team.send(0, to, &format!("to-{to}"), BODY);
        assert_eq!(team.poll(to).len(), 1);
    }
    // The hook of another conversation in the same terminal.
    team.talks(&team.agents[1].pane, "another", "clear");
    // A process that nobody wrote about.
    let ends = team.agents[2].identity["terminal_id"].as_str().unwrap();
    world.call("terminal.kill", json!({"terminal": ends}));

    for (to, state) in [(1, "revoked"), (2, "revoked")] {
        let poll = ["team", "poll", "--credential-file", team.token(to)];
        assert_eq!(team.fails(&poll), "unauthorized");
        let again = team.send(0, to, &format!("to-{to}"), BODY);
        assert_eq!(again["status"], state);
        let message = team.message(0, to, &format!("new-{to}"), BODY);
        assert_eq!(
            team.fails(&["api", "call", "team.send", &message]),
            "recipient_unavailable"
        );
    }
    let members = world.result(&["team", "members", "demo"]);
    assert_eq!(members["members"].as_array().unwrap().len(), 1);
}

#[test]
fn a_mailbox_takes_64_messages_of_4096_bytes() {
    let Some(team) = Team::new("full", &["sender", "receiver"]) else {
        return;
    };
    let body = "é".repeat(2048);
    std::thread::scope(|scope| {
        for part in 0..2 {
            let (team, body) = (&team, &body);
            scope.spawn(move || {
                for index in 0..32 {
                    team.send(0, 1, &format!("key-{part}-{index}"), body);
                }
            });
        }
    });
    let message = team.message(0, 1, "one-more", "small");
    assert_eq!(
        team.fails(&["api", "call", "team.send", &message]),
        "capacity_exceeded"
    );
    let polled = team.poll(1);
    assert_eq!(polled.len(), 32);
    assert_eq!(polled[0]["body"], body);
    let id = polled[0]["message_id"].as_str().unwrap();
    team.world
        .json(&["team", "ack", id, "--credential-file", team.token(1)]);
    team.send(0, 1, "one-more", "small");
}

#[test]
fn enroll_saves_a_credential_and_send_finds_the_recipient_by_name() {
    let Some(mut team) = Team::new("names", &[]) else {
        return;
    };
    for name in ["author", "reviewer"] {
        let agent = team.start(name);
        team.agents.push(agent);
    }
    let world = &team.world;
    for (at, name) in ["author", "reviewer"].into_iter().enumerate() {
        let enroll = [
            "team",
            "enroll",
            "demo",
            name,
            "--credential-file",
            team.token(at),
        ];
        let enrolled = world.json(&enroll);
        assert_eq!(enrolled["result"]["type"], "team_member_enrolled");
        assert_eq!(enrolled["result"]["member"]["current_alias"], name);
        let saved = std::fs::metadata(team.token(at)).unwrap();
        assert_eq!(saved.permissions().mode() & 0o777, 0o600);
        let token = std::fs::read_to_string(team.token(at)).unwrap();
        assert_eq!(token.len(), 65);
        assert!(!enrolled.to_string().contains(token.trim()));
        assert_eq!(team.fails(&enroll), "credential_file_failed", "it is there");
    }
    let body = team.tokens.join("body");
    std::fs::write(&body, BODY).unwrap();
    let send = |to: &str, id: &str| {
        [
            "team",
            "send",
            "--credential-file",
            team.token(0),
            "--to",
            to,
            "--id",
            id,
            "--body-file",
        ]
        .into_iter()
        .chain([body.to_str().unwrap()])
        .map(str::to_owned)
        .collect::<Vec<_>>()
    };
    let args = send("reviewer", "by-name");
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let sent = world.result(&args)["receipt"].take();
    let polled = team.poll(1);
    assert_eq!(polled.len(), 1);
    assert_eq!(polled[0]["message_id"], sent["message_id"]);
    assert_eq!(polled[0]["body"], BODY);
    let args = send("nobody", "to-nobody");
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    assert_eq!(team.fails(&args), "not_found");

    // Nothing stays of a member whose credential can't be saved.
    world.json(&["team", "create", "second"]);
    let file = team.tokens.join("unsaved");
    let path = file.to_str().unwrap();
    let mut enroll = world.apollo(&[
        "team",
        "enroll",
        "second",
        "author",
        "--credential-file",
        path,
    ]);
    // SAFETY: both calls are allowed between fork and exec, and only that process gets the limit.
    unsafe {
        enroll.pre_exec(|| {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            let limit = libc::rlimit {
                rlim_cur: 1,
                rlim_max: 1,
            };
            match libc::setrlimit(libc::RLIMIT_FSIZE, &limit) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            }
        });
    }
    let output = enroll.output().unwrap();
    let said: Value = serde_json::from_slice(&output.stderr)
        .unwrap_or_else(|error| panic!("{error}: {output:?}"));
    assert_eq!(said["error"]["code"], "credential_write_failed");
    assert!(!file.exists());
    let members = world.result(&["team", "members", "second"]);
    assert_eq!(members["members"], json!([]));
}
