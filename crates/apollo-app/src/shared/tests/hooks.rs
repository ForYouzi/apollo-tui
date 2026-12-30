use super::*;
use crate::api::schema::{EventData, EventEnvelope, EventKind};
use crate::shared::hooks::{self, Waiting};

fn waiting(fake: &Fake, owner: &str, teller: &str, layout: Option<u64>) -> Waiting {
    Waiting {
        owner: owner.into(),
        teller: teller.into(),
        since_ms: fake.now_ms(),
        layout,
        event: Some(EventEnvelope {
            event: EventKind::WorkspaceFocused,
            data: EventData::WorkspaceFocused {
                workspace_id: "w1".into(),
            },
        }),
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
    assert!(hooks::start(&*fake, &*fake, "1", "a").unwrap());
    assert!(!hooks::start(&*fake, &*fake, "2", "b").unwrap());
    assert!(hooks::is_started(&*fake));
    assert!(taken(&fake, "b", &["a", "b"], false).is_empty());
    assert_eq!(taken(&fake, "b", &["b"], false), ["1"]);
    assert!(hooks::has(&*fake, "1", "b") && !hooks::has(&*fake, "1", "a"));
    // They ran.
    hooks::put(&*fake, &*fake, &["1".into()], &[]).unwrap();
    assert!(!hooks::has(&*fake, "1", "b"));
    assert!(taken(&fake, "c", &["c"], true).is_empty());
    assert!(!hooks::start(&*fake, &*fake, "3", "c").unwrap());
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

#[test]
fn what_hooks_know_about_agents_stays_for_the_next() {
    let fake = Fake::new();
    assert_eq!(hooks::agents(&*fake), None);
    let agents = hooks::Agents::default();
    hooks::note_agents(&*fake, &*fake, Some(&agents)).unwrap();
    assert_eq!(hooks::agents(&*fake), Some(agents));
    let version = fake.doc(hooks::AGENTS).1;
    hooks::note_agents(&*fake, &*fake, Some(&Default::default())).unwrap();
    assert_eq!(
        fake.doc(hooks::AGENTS).1,
        version,
        "nothing new, no write"
    );
}

#[test]
fn who_notes_the_state_of_an_agent_first_runs_its_hooks() {
    use crate::api::schema::AgentStatus::{Blocked, Working};
    use crate::shared::hooks::News::{Agent, Status};
    let fake = Fake::new();
    let claim = |news| hooks::claim(&*fake, &*fake, "t1", news).unwrap();
    assert!(claim(Agent(Some("claude"))) && claim(Status(Working)));
    assert!(claim(Status(Working)), "a title can be news too");
    // The script on another machine wrote this.
    fake.put(
        hooks::AGENTS,
        json!({"t1": {"agent": "claude", "status": "blocked", "by": "script"},
               "exit w1:p2": {"by": "script"}}),
    );
    assert!(!claim(Status(Blocked)) && !claim(Agent(Some("claude"))));
    assert!(claim(Status(Working)) && claim(Status(Blocked)));
    assert!(claim(Agent(None)));
    assert!(!claim(Agent(None)), "it is gone for all");
    assert!(hooks::heard_exit(&*fake, "w1:p2") && !hooks::heard_exit(&*fake, "w1:p1"));
    hooks::note_agents(&*fake, &*fake, Some(&Default::default())).unwrap();
    assert!(hooks::heard_exit(&*fake, "w1:p2"), "this stays");
    assert_eq!(hooks::agents(&*fake), Some(Default::default()));
}
