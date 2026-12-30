//! Somebody else who writes the layout all the time.
#![allow(dead_code)] // Each test file uses a part of it.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::world::World;

/// A line of its own, for many calls.
pub fn connect(world: &World) -> Line {
    let mut child = world
        .command(world.core.join("apollo-core"), &["connect"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    Line {
        input: child.stdin.take().unwrap(),
        output: BufReader::new(child.stdout.take().unwrap()),
        child,
    }
}

/// One connection to core.
pub struct Line {
    child: Child,
    pub input: ChildStdin,
    pub output: BufReader<ChildStdout>,
}

impl Line {
    pub fn call(&mut self, method: &str, params: Value) -> Value {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(self.input, "{request}").unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Writes the layout again and again without asking for the lease, so that changes of others
/// meet a conflict and run again.
pub struct Rogue {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<usize>>,
}

impl Rogue {
    pub fn start(world: &World) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, mut line) = (stop.clone(), connect(world));
        let thread = std::thread::spawn(move || {
            let mut written = 0;
            while !stopped.load(Ordering::Relaxed) {
                let mut doc =
                    line.call("doc.get", json!({"name": "apollo.layout"}))["result"].take();
                doc["value"]["rogue"] = json!(written);
                let write = json!({"name": "apollo.layout", "value": doc["value"], "version": doc["version"]});
                if line.call("doc.set", write)["error"].is_null() {
                    written += 1;
                }
                std::thread::sleep(Duration::from_millis(4));
            }
            written
        });
        Self {
            stop,
            thread: Some(thread),
        }
    }

    pub fn stop(&mut self) -> usize {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap()
    }
}
