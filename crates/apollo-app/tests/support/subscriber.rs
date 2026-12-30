//! `apollo api subscribe` in a test.
#![allow(dead_code)] // Each test file uses a part of it.

use std::io::{BufRead, BufReader};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::world::World;

/// A subscriber, and what it printed so far.
pub struct Subscriber {
    child: Child,
    lines: Arc<Mutex<Vec<Value>>>,
}

impl Subscriber {
    /// Starts one that hears already when this returns. No subscriptions means all kinds.
    pub fn start(world: &World, subscriptions: &[Value]) -> Self {
        let params = json!({"subscriptions": subscriptions}).to_string();
        let mut args = vec!["api", "subscribe"];
        if !subscriptions.is_empty() {
            args.push(&params);
        }
        let mut child = world.apollo(&args).stdout(Stdio::piped()).spawn().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let first: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(first["result"]["type"], "subscription_started");
        let lines = Arc::<Mutex<Vec<Value>>>::default();
        let heard = lines.clone();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                let event = serde_json::from_str(&line).unwrap();
                heard.lock().unwrap().push(event);
            }
        });
        Self { child, lines }
    }

    /// Takes what was heard until now.
    pub fn take(&self) -> Vec<Value> {
        std::mem::take(&mut self.lines.lock().unwrap())
    }

    pub fn names(&self) -> Vec<String> {
        let lines = self.lines.lock().unwrap();
        lines
            .iter()
            .map(|event| event["event"].as_str().unwrap_or_default().to_owned())
            .collect()
    }
}

impl std::ops::Deref for Subscriber {
    type Target = Child;

    fn deref(&self) -> &Child {
        &self.child
    }
}

impl Drop for Subscriber {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
