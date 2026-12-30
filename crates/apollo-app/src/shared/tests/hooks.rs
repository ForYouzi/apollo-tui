use super::*;
use crate::api::schema::{EventData, EventEnvelope, EventKind};
use crate::shared::hooks::{self, Waiting};

fn waiting(fake: &Fake, owner: &str, teller: &str, layout: Option<u64>) -> Waiting {
    Waiting {
        owner: owner.into(),
        teller: teller.into(),
        since_ms: fake.now_ms(),
        layout,
        event: serde_json::to_value(EventEnvelope {
            event: EventKind::WorkspaceFocused,
            data: EventData::WorkspaceFocused {
                workspace_id: "w1".into(),
            },
        })
        .ok(),
    }
}

/// The hooks that `me` takes over, when the processes in `alive` run.
fn taken(fake: &Fake, me: &str, alive: &[&str], missed: bool) -> Vec<String> {
    let lives = |name: &str| alive.contains(&name);
    let taken = hooks::take_over(fake, fake, me, lives, missed).unwrap();
    taken.into_iter().map(|(id, _)| id).collect()
}

#[test]
fn start_hooks_belong_to_the_first_and_to_the_next_when_it_dies() {
    let fake = Fake::new();
    assert!(!hooks::is_started(&*fake));
    let begins = || Ok(true);
    assert!(hooks::start(&*fake, &*fake, "1", "a", begins).unwrap());
    assert!(!hooks::start(&*fake, &*fake, "2", "b", begins).unwrap());
    assert!(hooks::is_started(&*fake));
    assert!(taken(&fake, "b", &["a", "b"], false).is_empty());
    assert_eq!(taken(&fake, "b", &["b"], false), ["1"]);
    assert!(hooks::has(&*fake, "1", "b") && !hooks::has(&*fake, "1", "a"));
    // They ran.
    hooks::put(&*fake, &*fake, &["1".into()], &[]).unwrap();
    assert!(!hooks::has(&*fake, "1", "b"));
    assert!(taken(&fake, "c", &["c"], true).is_empty());
    assert!(!hooks::start(&*fake, &*fake, "3", "c", begins).unwrap());
}

#[test]
fn a_hook_waits_for_its_process_and_then_goes_to_one_other() {
    let fake = Fake::new();
    let new = [
        ("2".into(), waiting(&fake, "helper", "a", None)),
        ("1".into(), waiting(&fake, "helper", "a", None)),
    ];
    hooks::put(&*fake, &*fake, &[], &new).unwrap();
    let all = ["helper", "b", "c"];
    assert!(taken(&fake, "b", &all, false).is_empty());
    // News of it were lost, or are late.
    assert_eq!(taken(&fake, "helper", &all, true), ["1", "2"]);
    assert!(taken(&fake, "helper", &all, false).is_empty());
    fake.sleep_ms(10_000);
    assert_eq!(taken(&fake, "helper", &all, false), ["1", "2"]);
    // It is there and does nothing.
    fake.sleep_ms(59_000);
    assert!(taken(&fake, "b", &all, false).is_empty());
    fake.sleep_ms(1_000);
    assert_eq!(taken(&fake, "b", &all, false), ["1", "2"]);
    assert!(taken(&fake, "c", &all, false).is_empty());
    assert!(!hooks::has(&*fake, "1", "helper"));
}

#[test]
fn a_hook_of_a_change_that_never_happened_does_not_run() {
    let fake = Fake::new();
    fake.put(DOCUMENT, json!(null));
    let version = fake.doc(DOCUMENT).1;
    let new = [
        ("1".into(), waiting(&fake, "a", "a", Some(version))),
        ("2".into(), waiting(&fake, "a", "a", Some(version + 1))),
    ];
    hooks::put(&*fake, &*fake, &[], &new).unwrap();
    // Core can still be at it.
    assert_eq!(taken(&fake, "b", &["b"], false), ["1"]);
    assert!(hooks::has(&*fake, "2", "a"));
    fake.sleep_ms(10_000);
    assert!(taken(&fake, "c", &["b", "c"], false).is_empty());
    assert!(!hooks::has(&*fake, "2", "a"));
}

#[test]
fn hooks_run_when_nobody_can_say_whether_they_did() {
    let fake = Fake::new();
    fake.fail_at(&[(0, Fault::Fails)], |_| {});
    assert!(hooks::has(&*fake, "1", "a"));
}

/// Core restarted, and the programs lived on.
#[test]
fn start_hooks_do_not_run_when_nothing_begins() {
    let fake = Fake::new();
    let unknown = || Err("lost".to_owned());
    assert!(hooks::start(&*fake, &*fake, "1", "a", unknown).is_err());
    assert!(!hooks::is_started(&*fake), "the next one finds out");
    assert!(!hooks::start(&*fake, &*fake, "2", "a", || Ok(false)).unwrap());
    assert!(hooks::is_started(&*fake) && !hooks::wait(&*fake));
    let begins = || panic!("it is known");
    assert!(!hooks::start(&*fake, &*fake, "3", "b", begins).unwrap());
}

/// A newer client noted it, or the script for one.
#[test]
fn what_is_not_known_here_stays_for_others() {
    let fake = Fake::new();
    let later = json!({"owner": "b", "teller": "b", "since_ms": 1, "event": {"event": "later"}});
    let doc = json!({"started": true, "waiting": {"1": later}, "agents": null,
                     "exits": {"w1:p1": true}, "more": [1]});
    fake.put(hooks::DOCUMENT, doc.clone());
    assert!(taken(&fake, "c", &["c"], true).is_empty());
    let new = [("2".into(), waiting(&fake, "c", "c", None))];
    hooks::put(&*fake, &*fake, &[], &new).unwrap();
    hooks::put(&*fake, &*fake, &["2".into()], &[]).unwrap();
    assert_eq!(fake.doc(hooks::DOCUMENT).0, doc);
}

fn note(fake: &Fake, now: Option<&hooks::Agents>) {
    let here = |terminal: &str| terminal != "t9";
    let ended = |pane: &str| pane != "w1:p9";
    hooks::note_agents(fake, fake, now, here, ended).unwrap();
}

#[test]
fn what_hooks_know_about_agents_stays_for_the_next() {
    use crate::api::schema::AgentStatus::{Blocked, Working};
    let fake = Fake::new();
    assert_eq!(hooks::agents(&*fake), None);
    let agents = |list: &[(&str, _)]| -> hooks::Agents {
        let agents = list.iter();
        agents
            .map(|(id, status)| ((*id).to_owned(), hooks::Heard::new("a", *status)))
            .collect()
    };
    let known = agents(&[("t1", Working), ("t9", Working)]);
    note(&fake, Some(&known));
    assert_eq!(hooks::agents(&*fake), Some(known));
    // This is news, and hooks have to hear it first.
    note(&fake, Some(&agents(&[("t1", Blocked), ("t2", Working)])));
    assert_eq!(hooks::agents(&*fake), Some(agents(&[("t1", Working)])));
    let version = fake.doc(hooks::DOCUMENT).1;
    note(&fake, Some(&agents(&[])));
    let now = fake.doc(hooks::DOCUMENT).1;
    assert_eq!(now, version, "nothing new, no write");
    note(&fake, None);
    assert_eq!(hooks::agents(&*fake), None);
}

#[test]
fn who_notes_the_state_of_an_agent_first_runs_its_hooks() {
    use crate::api::schema::AgentStatus::{Blocked, Working};
    use crate::shared::hooks::News::{Agent, Status};
    let fake = Fake::new();
    let claim = |id: &str, news| {
        let hook = waiting(&fake, "a", "a", None);
        let mine = hooks::claim(&*fake, &*fake, "t1", news, id, &hook).unwrap();
        // They wait since the same step, or never.
        assert_eq!(hooks::has(&*fake, id, "a"), mine);
        mine
    };
    assert!(claim("1", Agent(Some("claude"))) && claim("2", Status(Working)));
    assert!(claim("3", Status(Working)), "a title can be news too");
    // The script on another machine wrote this.
    fake.put(
        hooks::DOCUMENT,
        json!({"started": true, "waiting": {}, "exits": {"w1:p2": true, "w1:p9": true},
               "agents": {"t1": {"agent": "claude", "status": "blocked", "by": "script"}}}),
    );
    assert!(!claim("4", Status(Blocked)));
    assert!(claim("5", Status(Working)) && claim("6", Status(Blocked)));
    assert!(claim("7", Agent(None)));
    assert!(!claim("8", Agent(None)), "it is gone for all");
    assert!(hooks::heard_exit(&*fake, "w1:p2") && !hooks::heard_exit(&*fake, "w1:p1"));
    note(&fake, Some(&Default::default()));
    assert!(hooks::heard_exit(&*fake, "w1:p2"), "this stays");
    assert!(!hooks::heard_exit(&*fake, "w1:p9"), "its program runs again");
}
