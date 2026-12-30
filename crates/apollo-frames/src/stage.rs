//! What a scene can do: use the keyboard and mouse, run commands, wait, and record a frame.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::frame::Frame;
use crate::host::{Button, Host, HostLook};
use crate::world::World;

pub type Done = Result<(), String>;

/// What changes by itself from run to run. Everything else must be the same.
/// The colors and the place of these cells are still compared.
const MOVING: [(&str, &str); 3] = [
    (r"\b\d\d:\d\d\b", "the clock"),
    (r"≥?\b\d+m\b", "minutes since an agent changed"),
    (r"\b\d+s\b", "seconds a command ran"),
];

pub struct Stage {
    // Before the world: the window closes first, then its server.
    pub host: Host,
    pub world: World,
    look: HostLook,
    frames: Vec<(String, String)>,
}

impl Stage {
    pub fn open(world: World, look: HostLook, args: &[&str]) -> Result<Self, String> {
        let host = Host::start(world.client(args), look)?;
        Ok(Self {
            host,
            world,
            look,
            frames: Vec::new(),
        })
    }

    /// Waits until the window is gone, then opens a new one.
    pub fn reopen(&mut self, args: &[&str]) -> Done {
        self.host.wait_for_end()?;
        self.host = Host::start(self.world.client(args), self.look)?;
        Ok(())
    }

    pub fn finish(self) -> Vec<(String, String)> {
        self.frames
    }

    /// Records the screen under `name` once it rests. `shows` must be on it, so that a frame of
    /// the wrong moment is an error and not a reference.
    pub fn frame(&mut self, name: &str, shows: &str) -> Done {
        self.see(shows)?;
        let frame = self.host.still()?;
        if !frame.text().contains(shows) {
            return Err(format!("{name}: {shows:?} went away:\n{}", frame.text()));
        }
        let encoded = self.fixed(frame).encode();
        self.record(name, encoded);
        Ok(())
    }

    /// Records something else than a screen, such as the bytes a program received.
    pub fn record(&mut self, name: &str, mut content: String) {
        for (from, to) in self.world.build().into_iter().chain(self.world.names()) {
            content = content.replace(&from, &to);
        }
        self.frames.push((name.to_owned(), content));
    }

    fn fixed(&self, mut frame: Frame) -> Frame {
        static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
        let patterns = PATTERNS.get_or_init(|| {
            MOVING
                .iter()
                .map(|(pattern, _)| Regex::new(pattern).expect("a valid pattern"))
                .collect()
        });
        for pattern in patterns {
            frame.mask(pattern);
        }
        for (from, to) in self.world.names() {
            frame.replace(&from, &to);
        }
        frame
    }

    pub fn see(&mut self, text: &str) -> Result<Frame, String> {
        self.host
            .wait(&format!("{text:?}"), |frame| frame.text().contains(text))
    }

    pub fn gone(&mut self, text: &str) -> Done {
        self.host
            .wait(&format!("screen without {text:?}"), |frame| {
                !frame.text().contains(text)
            })
            .map(drop)
    }

    /// Presses keys one after the other, separated by spaces: `ctrl+q p`.
    pub fn keys(&mut self, names: &str) -> Done {
        for name in names.split(' ') {
            self.host.key(name)?;
            // A person needs longer; a lone Escape must not join the next key.
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        Ok(())
    }

    /// Types text key by key.
    pub fn typed(&mut self, text: &str) -> Done {
        for c in text.chars() {
            self.host.key(&if c == ' ' {
                "space".to_owned()
            } else {
                c.to_string()
            })?;
        }
        Ok(())
    }

    /// A command in control mode, and back to typing.
    pub fn command(&mut self, keys: &str) -> Done {
        self.keys("ctrl+q")?;
        self.keys(keys)?;
        self.keys("esc")
    }

    pub fn at(&mut self, text: &str) -> Result<(u16, u16), String> {
        let frame = self.see(text)?;
        frame.find(text).ok_or_else(|| format!("{text:?} moved"))
    }

    pub fn click(&mut self, at: (u16, u16), button: Button, mods: &str) -> Done {
        self.host.mouse_move(at, mods)?;
        self.host.mouse_down(button, at, mods)?;
        self.host.mouse_up(at, mods)
    }

    pub fn click_on(&mut self, text: &str) -> Done {
        let at = self.at(text)?;
        self.click(at, Button::Left, "")
    }

    pub fn right_click_on(&mut self, text: &str) -> Done {
        let at = self.at(text)?;
        self.click(at, Button::Right, "")
    }

    pub fn drag(&mut self, from: (u16, u16), to: (u16, u16)) -> Done {
        self.host.mouse_down(Button::Left, from, "")?;
        let middle = ((from.0 + to.0) / 2, (from.1 + to.1) / 2);
        for at in [middle, to] {
            self.host.mouse_move(at, "")?;
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        self.host.mouse_up(to, "")
    }

    pub fn cli(&self, args: &[&str]) -> Result<Value, String> {
        self.world.cli(args)
    }

    /// Runs a command line in a pane and waits until its output shows `prints`.
    pub fn run(&self, pane: &str, line: &str, prints: &str) -> Done {
        self.cli(&["pane", "run", pane, line])?;
        self.cli(&[
            "pane",
            "wait-output",
            pane,
            "--match",
            prints,
            "--timeout",
            "15000",
        ])
        .map(drop)
    }

    /// Starts a scripted agent in a pane.
    pub fn agent(&self, pane: &str, kind: &str) -> Done {
        self.run(pane, &format!("~/bin/{kind}"), "is ready")?;
        self.status(pane, "idle")
    }

    /// Tells a scripted agent its new state.
    pub fn becomes(&self, pane: &str, state: &str, title: &str) -> Done {
        self.run(
            pane,
            &format!("{state} {title}"),
            &format!("{state}: {title}"),
        )?;
        self.status(pane, state)
    }

    fn status(&self, pane: &str, state: &str) -> Done {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            let agent = self.cli(&["agent", "get", pane]);
            let now = agent
                .as_ref()
                .ok()
                .and_then(|agent| agent["result"]["agent"]["agent_status"].as_str());
            // An agent that finishes while nobody looks is `done`.
            if now == Some(state) || (state == "idle" && now == Some("done")) {
                return Ok(());
            }
            if std::time::Instant::now() > end {
                return Err(format!("{pane} is not {state}: {agent:?}"));
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

/// The text at a path of a JSON answer, such as `result.tab.tab_id`.
pub fn field(value: &Value, path: &str) -> Result<String, String> {
    path.split('.')
        .try_fold(value, |value, key| match key.parse::<usize>() {
            Ok(index) => value.get(index),
            Err(_) => value.get(key),
        })
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("no {path} in {value}"))
}
