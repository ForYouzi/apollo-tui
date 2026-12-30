//! Many random actions, each cut short at a random step, with a repair by somebody else after it.
//! No program ends that nobody closed, each that runs has one place, and all that was begun is
//! finished.

use std::collections::{BTreeMap, BTreeSet};

use apollo_layout::{
    label_changes, repair, start_labels, Intent, Layout, LiveTerminal, Pane, Seen, Split, Spot,
    What, Writer,
};

/// Numbers that are the same in each run.
struct Dice(u64);

impl Dice {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit.max(1) as u64) as usize
    }

    fn one_of<T: Clone>(&mut self, all: &[T]) -> Option<T> {
        (!all.is_empty()).then(|| all[self.below(all.len())].clone())
    }
}

/// Core: the document and the programs.
#[derive(Default)]
struct World {
    layout: Layout,
    live: BTreeMap<String, LiveTerminal>,
    now_ms: u64,
    next: usize,
    /// What a person closed or gave back.
    closed: BTreeSet<String>,
    writers: u32,
}

/// The step after which the process dies.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Dies {
    AfterWrite,
    AfterCall,
    Never,
}

impl World {
    fn writer(&mut self) -> Writer {
        self.writers += 1;
        Writer {
            computer: "here".into(),
            pid: self.writers,
            started_ms: 1,
        }
    }

    fn write(&mut self, layout: Layout) {
        let text = serde_json::to_value(&layout).unwrap();
        assert_eq!(
            Layout::read(text).unwrap(),
            layout,
            "nothing in it is tidied away"
        );
        for (terminal, labels) in label_changes(&self.layout, &layout) {
            if let Some(terminal) = self.live.get_mut(&terminal) {
                for (name, value) in labels {
                    match value {
                        Some(value) => terminal.labels.insert(name.into(), value),
                        None => terminal.labels.remove(name),
                    };
                }
            }
        }
        self.layout = layout;
    }

    fn start(&mut self, labels: BTreeMap<String, String>) -> String {
        self.next += 1;
        let id = format!("t{}", self.next);
        let terminal = LiveTerminal {
            id: id.clone(),
            created_ms: self.now_ms,
            cwd: "/there".into(),
            labels,
        };
        self.live.insert(id.clone(), terminal);
        id
    }

    fn end(&mut self, kill: Vec<String>) {
        for terminal in &kill {
            assert!(self.closed.contains(terminal), "{terminal} was not closed");
            self.live.remove(terminal);
        }
        let gone = Intent::Gone { terminals: kill };
        let done = self.layout.apply(&gone).unwrap();
        self.write(done.layout);
    }

    fn spot(&mut self, dice: &mut Dice) -> Spot {
        let layout = &self.layout;
        let panes: Vec<_> = layout.panes().map(|(_, _, id, _)| id.to_owned()).collect();
        let spaces: Vec<_> = layout
            .workspaces
            .iter()
            .map(|space| space.id.clone())
            .collect();
        match (dice.below(5), dice.one_of(&panes), dice.one_of(&spaces)) {
            (0, _, Some(workspace)) => Spot::NewTab {
                workspace,
                name: None,
                automatic: false,
                asked_for: None,
                at: Some(dice.below(4)),
            },
            (1..=3, Some(pane), _) => Spot::Beside {
                pane,
                split: [Split::Right, Split::Down][dice.below(2)],
                ratio: dice.below(100) as f32 / 100.0,
                before: dice.below(2) == 0,
            },
            _ => Spot::NewWorkspace {
                cwd: "/new".into(),
                name: None,
                tab_name: None,
                worktree: None,
                asked_for: None,
                tab_asked_for: None,
                at: Some(dice.below(3)),
            },
        }
    }

    /// Starts a program as a client does, up to the step where that dies.
    fn open(&mut self, dice: &mut Dice, dies: Dies) {
        let (op, by) = (format!("op-{}", self.next), self.writer());
        let panes: Vec<_> = self
            .layout
            .panes()
            .map(|(_, _, id, _)| id.to_owned())
            .collect();
        let to = match dice.one_of(&panes) {
            Some(pane) if dice.below(6) == 0 => {
                // The old program ends, as the person wants another one there.
                let old = self.layout.panes().find(|(_, _, id, _)| *id == pane);
                self.closed
                    .extend(old.and_then(|(_, _, _, pane)| pane.terminal.clone()));
                Spot::Again { pane }
            }
            _ => self.spot(dice),
        };
        let content = Pane {
            terminal: None,
            ..Pane::new(String::new())
        };
        let begin = Intent::Begin {
            op: op.clone(),
            content: Box::new(content),
            to,
            by,
            now_ms: self.now_ms,
        };
        let done = self.layout.apply(&begin).unwrap();
        self.write(done.layout);
        if dies == Dies::AfterWrite {
            return;
        }
        let labels = start_labels(&self.layout, &op);
        assert!(labels.contains_key("apollo.pane-name"));
        let terminal = self.start(labels);
        if dies == Dies::AfterCall {
            return;
        }
        let now_ms = self.now_ms;
        let started = Intent::Started {
            op,
            terminal,
            now_ms,
        };
        let done = self.layout.apply(&started).unwrap();
        self.write(done.layout);
        self.end(done.kill);
    }

    fn close(&mut self, dice: &mut Dice, dies: Dies) {
        let layout = &self.layout;
        let panes: Vec<_> = layout.panes().map(|(_, _, id, _)| id.to_owned()).collect();
        let tabs = layout.workspaces.iter().flat_map(|space| &space.tabs);
        let tabs: Vec<_> = tabs.map(|tab| tab.id.clone()).collect();
        let detached: Vec<_> = layout
            .detached
            .iter()
            .map(|one| one.terminal.clone())
            .collect();
        let what = match dice.below(8) {
            0 => tabs.first().cloned().map(What::Tab),
            1 => layout
                .workspaces
                .last()
                .map(|space| What::Workspace(space.id.clone())),
            2 => dice.one_of(&detached).map(What::Detached),
            _ => dice.one_of(&panes).map(What::Pane),
        };
        let Some(what) = what else { return };
        let close = Intent::Close {
            what,
            layout: None,
            by: self.writer(),
            now_ms: self.now_ms,
        };
        let done = self.layout.apply(&close).unwrap();
        self.closed.extend(done.kill.iter().cloned());
        self.write(done.layout);
        if dies == Dies::AfterWrite {
            return;
        }
        if dies == Dies::AfterCall {
            done.kill.iter().for_each(|one| drop(self.live.remove(one)));
            return;
        }
        self.end(done.kill);
    }

    /// Something in one step.
    fn change(&mut self, dice: &mut Dice) {
        let panes = self.layout.panes();
        let panes: Vec<_> = panes.map(|(_, _, id, _)| id.to_owned()).collect();
        let (Some(pane), Some(other)) = (dice.one_of(&panes), dice.one_of(&panes)) else {
            return;
        };
        let now_ms = self.now_ms;
        let detached: Vec<_> = self
            .layout
            .detached
            .iter()
            .map(|one| one.terminal.clone())
            .collect();
        let intent = match dice.below(7) {
            0 => Intent::Detach { pane, now_ms },
            1 => match dice.one_of(&detached) {
                Some(terminal) => Intent::Attach {
                    terminal,
                    to: self.spot(dice),
                    now_ms,
                },
                None => return,
            },
            2 => Intent::Swap { one: pane, other },
            3 => Intent::MoveWorkspace {
                workspace: self.layout.workspaces[0].id.clone(),
                at: 1,
            },
            4 => Intent::Resize {
                first: pane,
                second: other,
                ratio: 0.3,
            },
            _ => Intent::MovePane {
                pane,
                to: self.spot(dice),
            },
        };
        // Beside itself, or a swap between two workspaces: refused, and nothing changes.
        if let Ok(done) = self.layout.apply(&intent) {
            assert!(done.kill.is_empty(), "{intent:?}");
            self.write(done.layout);
        }
    }

    /// Programs end by themselves, as at a shutdown, and core gives them back.
    fn shut_down(&mut self) {
        let all = std::mem::take(&mut self.live);
        for terminal in all.keys() {
            let ended = Intent::Ended {
                terminal: terminal.clone(),
                kept: true,
                layout: None,
                by: self.writer(),
                now_ms: self.now_ms,
            };
            let done = self.layout.apply(&ended).unwrap();
            assert!(done.kill.is_empty());
            self.write(done.layout);
        }
        assert!(self.layout.workspaces.is_empty());
        self.live = all;
        self.now_ms += 86_400_000;
    }

    /// Somebody else repairs, now or a minute later.
    fn repair(&mut self, late: bool) {
        self.now_ms += if late { 61_000 } else { 10 };
        let pending = self
            .layout
            .pending
            .values()
            .filter_map(|entry| entry.by.clone());
        let closing = self
            .layout
            .closing
            .values()
            .filter_map(|entry| entry.by.clone());
        let seen = Seen {
            live: self.live.values().cloned().collect(),
            now_ms: self.now_ms,
            gone: pending.chain(closing).collect(),
        };
        let repaired = repair(&self.layout, &seen);
        self.write(repaired.layout);
        self.end(repaired.kill);
    }

    fn check(&self, about: &str) {
        let named: Vec<_> = self
            .layout
            .panes()
            .filter_map(|(_, _, _, pane)| pane.terminal.clone())
            .chain(self.layout.detached.iter().map(|one| one.terminal.clone()))
            .collect();
        let once: BTreeSet<_> = named.iter().cloned().collect();
        assert_eq!(once.len(), named.len(), "{about}: a program is shown twice");
        let live: BTreeSet<_> = self.live.keys().cloned().collect();
        assert_eq!(once, live, "{about}: {:#?}", self.layout);
        for space in &self.layout.workspaces {
            let numbers = space.tabs.iter().flat_map(|tab| tab.panes.values());
            let numbers: Vec<_> = numbers.map(|pane| pane.number).collect();
            let once: BTreeSet<_> = numbers.iter().collect();
            assert!(
                once.len() == numbers.len() && !once.contains(&0),
                "{numbers:?}"
            );
        }
        for (_, _, id, pane) in self.layout.panes() {
            let terminal = &self.live[pane.terminal.as_deref().unwrap()];
            assert_eq!(terminal.labels["apollo.pane"], id, "{about}");
        }
    }
}

#[test]
fn no_program_is_ended_or_lost_wherever_an_action_is_cut_short() {
    for seed in 1..=100 {
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(seed));
        let mut world = World {
            now_ms: 1_000_000,
            ..World::default()
        };
        for step in 0..60 {
            let dies = [Dies::AfterWrite, Dies::AfterCall, Dies::Never, Dies::Never][dice.below(4)];
            match dice.below(10) {
                0..=3 => world.open(&mut dice, dies),
                4 | 5 => world.close(&mut dice, dies),
                6 if dice.below(5) == 0 => world.shut_down(),
                _ => world.change(&mut dice),
            }
            world.repair(false);
            if !world.layout.pending.is_empty() || dice.below(4) == 0 {
                // A start whose program never came is given up after a minute.
                world.repair(true);
                world.repair(true);
            }
            assert!(world.layout.pending.is_empty() && world.layout.closing.is_empty());
            world.check(&format!("seed {seed}, step {step}"));
        }
    }
}
