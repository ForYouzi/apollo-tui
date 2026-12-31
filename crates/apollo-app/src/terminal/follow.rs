//! The state of an agent as all processes on core see it: from core's record of the terminal, the
//! document about the agent, and the names. Whoever changes it writes these, and never only the
//! state.

use std::collections::BTreeMap;
use std::time::Instant;

use super::{
    AgentMetadataReport, AgentNameOwner, HookAuthority, ManagedAgent, ManagedAgentPhase,
    RecentAgentProcessExit, StaleFullLifecycleHookSession, SuppressedFullLifecycleHookReport,
    TerminalState, TerminalStateMutation,
};
use crate::agent_resume::{AgentSessionRef, PersistedAgentSession, ReportedAgentResume};
use crate::detect::{agent_label, parse_agent_label, AgentState, ProgramStatus};
use crate::events::AppEvent;
use crate::detect::Agent as Kind;
use crate::shared::agents::{Agent, Ended, Hook, Resume, Session};
use crate::shared::clock;
use crate::shared::given_names::Names;
use crate::shared::metadata::Metadata;
use crate::shared::names::part;
use crate::shared::records::{Record, BY_PROGRAM, BY_SCREEN};

/// How old core's word about what is in front can be.
const CORE_LOOKS_WITHIN_MS: u64 = 1_000;

/// What decides whether a report of a hook counts: the last order of each source, reports that
/// wait for their process, and conversations that are over.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HookMemory {
    #[serde(default)]
    order: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    suppressed: BTreeMap<String, SuppressedFullLifecycleHookReport>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    over: BTreeMap<String, Vec<StaleFullLifecycleHookSession>>,
}

impl HookMemory {
    pub(crate) fn take_order(&mut self, other: &Self) {
        self.order.clone_from(&other.order);
    }
}

/// An agent that Apollo started, until its first prompt is there and after.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Launch {
    kind: String,
    phase: ManagedAgentPhase,
    /// The conversation that its command names. It isn't open before the agent says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<Session>,
}

impl Launch {
    /// Whether it is not known yet how the start ends.
    pub(crate) fn is_pending(&self) -> bool {
        self.phase != ManagedAgentPhase::Active
    }
}

/// Everything that is known about the agent in one terminal.
#[derive(Clone, Copy)]
pub(crate) struct Facts<'a> {
    pub agent: &'a Agent,
    pub record: &'a Record,
    pub names: &'a Names,
    pub metadata: &'a Metadata,
    pub now_ms: u64,
}

impl Facts<'_> {
    /// Whether the shell is back, and what ran before is over.
    pub(crate) fn is_over(&self) -> bool {
        let record = self.record;
        let is_the_agent = self
            .agent
            .owner
            .is_some_and(|owner| Some(owner.pid) == record.pid);
        // Core looks twice a second who is in front: it may not have seen a new agent yet.
        let is_new = self
            .agent
            .owner
            .is_some_and(|owner| self.now_ms < owner.started_ms + CORE_LOOKS_WITHIN_MS);
        record.status.is_none()
            && !record.suspended
            && record.shell_in_front()
            && !is_new
            && !(is_the_agent && record.pid.is_some())
    }

    /// The hook that has the word now.
    fn hook(&self) -> Option<HookAuthority> {
        let status = self.record.status.as_ref();
        let hook = self.agent.hook.as_ref();
        let by = self.record.status_by.as_deref();
        // What the hook said while the shell was in front. It stays until it is taken back, until
        // an agent ran there and is over, or until the terminal has another program.
        let kept = || {
            let hook = hook.filter(|hook| {
                hook.program == self.record.pid && (self.agent.kind.is_none() || !self.is_over())
            })?;
            Some((hook.source.clone(), hook.agent.clone(), hook.state?))
        };
        let (source, agent, state) = match (by, hook) {
            (Some(BY_PROGRAM | BY_SCREEN), _) => return None,
            (None, _) => kept()?,
            (Some(by), Some(hook)) if part(&hook.source) == by => {
                (hook.source.clone(), hook.agent.clone(), status?.state)
            }
            (Some(by), _) => {
                let agent = status?.app.clone().or_else(|| self.agent.kind.clone());
                let agent = agent.map_or("agent".to_owned(), |agent| {
                    parse_agent_label(&agent)
                        .map(|agent| agent_label(agent).to_owned())
                        .unwrap_or(agent)
                });
                let source = crate::agent_resume::source_of_hook(by);
                (
                    source.unwrap_or_else(|| by.to_owned()),
                    agent,
                    status?.state,
                )
            }
        };
        let session_ref = self
            .agent
            .session
            .as_ref()
            .filter(|session| session.source == source && session.agent == agent)
            .map(session_ref);
        Some(HookAuthority {
            source,
            agent_label: agent,
            state,
            message: status.and_then(|status| status.message.clone()),
            reported_at: Instant::now(),
            session_ref,
        })
    }
}

fn session_ref(session: &Session) -> AgentSessionRef {
    AgentSessionRef {
        kind: session.kind,
        value: session.value.clone(),
    }
}

fn persisted(session: &Session) -> PersistedAgentSession {
    PersistedAgentSession {
        source: session.source.clone(),
        agent: session.agent.clone(),
        session_ref: session_ref(session),
    }
}

impl TerminalState {
    /// Takes over what was observed or reported about the agent. None when it doesn't count.
    pub(crate) fn hear(&mut self, event: AppEvent) -> Option<TerminalStateMutation> {
        match event {
            AppEvent::StateChanged {
                agent,
                state,
                visible_blocker,
                visible_working,
                process_exited,
                observed_at,
                ..
            } => (!self.program_status_active()).then(|| {
                self.set_detected_state_with_screen_signals_at(
                    agent,
                    state,
                    visible_blocker,
                    false,
                    visible_working,
                    process_exited,
                    observed_at,
                )
            }),
            AppEvent::HookStateReported {
                source,
                agent_label,
                state,
                message,
                seq,
                session_ref,
                ..
            } => {
                if crate::agent_resume::is_reserved_native_state_source(&source, &agent_label) {
                    self.set_agent_session_ref(source, agent_label, session_ref, seq)
                } else {
                    self.set_hook_authority_with_session_ref(
                        source,
                        agent_label,
                        state,
                        message,
                        session_ref,
                        seq,
                    )
                }
            }
            AppEvent::AgentSessionReported {
                source,
                agent_label,
                seq,
                session_ref,
                session_start_source,
                ..
            } => self.set_agent_session_ref_for_session_start(
                source,
                agent_label,
                session_ref,
                seq,
                session_start_source,
            ),
            AppEvent::AgentResumeReported {
                source,
                agent_label,
                seq,
                argv,
                ..
            } => {
                self.record_reported_resume(&source, &agent_label, seq, argv);
                None
            }
            AppEvent::HookAuthorityCleared { source, seq, .. } => {
                let before = self.effective_agent_label().map(str::to_owned);
                let cleared = self.clear_hook_authority_with_mutation(source.as_deref(), seq);
                if self.effective_agent_label().is_none() && before.is_some() {
                    self.unclear_agent = before;
                }
                cleared
            }
            AppEvent::HookAgentReleased {
                source,
                agent_label,
                seq,
                ..
            } => {
                if crate::agent_resume::is_official_agent_source(&source, &agent_label) {
                    return None;
                }
                self.unclear_agent = None;
                let released = self.release_agent_with_mutation(&source, &agent_label, seq)?;
                // Whoever gave the command, it was for this agent.
                self.reported_resume
                    .take_if(|resume| resume.agent == agent_label);
                Some(released)
            }
            AppEvent::HookMetadataReported {
                source,
                agent_label,
                applies_to_source,
                title,
                display_agent,
                state_labels,
                clear_title,
                clear_display_agent,
                clear_state_labels,
                seq,
                ttl,
                ..
            } => self.set_agent_metadata(AgentMetadataReport {
                source,
                agent_label,
                applies_to_source,
                title,
                display_agent,
                state_labels,
                clear_title,
                clear_display_agent,
                clear_state_labels,
                ttl,
                seq,
            }),
            _ => None,
        }
    }

    /// Takes over what is known now.
    pub(crate) fn follow(&mut self, facts: &Facts<'_>) -> TerminalStateMutation {
        let now = Instant::now();
        let previous_label = self.effective_agent_label().map(str::to_owned);
        let previous_known = self.effective_known_agent();
        let previous_state = self.state;
        let previous_presentation = self.effective_presentation_for_state_at(previous_state, now);
        let previous_session = self.current_session_identity_for_persistence();
        let previous_agent = self.detected_agent;

        let over = facts.is_over();
        let doc = facts.agent;
        let by = facts.record.status_by.as_deref();
        self.recent_agent_process_exit = doc
            .ended
            .as_ref()
            .filter(|_| doc.kind.is_none())
            .and_then(|ended| {
                Some(RecentAgentProcessExit {
                    agent: parse_agent_label(&ended.kind)?,
                    observed_at: clock::instant(ended.at_ms),
                })
            },
        );
        self.detected_agent = doc
            .kind
            .as_deref()
            .filter(|_| !over)
            .and_then(parse_agent_label);

        let status = facts.record.status.as_ref();
        self.program_status = status
            .filter(|_| by == Some(BY_PROGRAM))
            .map(|status| ProgramStatus {
                state: status.state,
                agent: status.app.as_deref().and_then(parse_agent_label),
            });
        self.program_status_fallback_agent_label =
            self.program_status.and(doc.kind.clone());
        self.fallback_visible_blocker = false;
        self.fallback_state = status
            .filter(|_| by == Some(BY_SCREEN) && self.detected_agent.is_some())
            .map_or(AgentState::Unknown, |status| status.state);

        let mut hook = facts.hook();
        if let (Some(new), Some(old)) = (&mut hook, &self.hook_authority) {
            if new.source == old.source && new.state == old.state {
                new.reported_at = old.reported_at;
            }
        }
        self.hook_authority = hook;
        let session = doc.session.as_ref().filter(|_| !over);
        self.persisted_agent_session = session
            .filter(|_| {
                self.hook_authority
                    .as_ref()
                    .is_none_or(|hook| hook.session_ref.is_none())
            })
            .map(persisted);
        let launch = doc.launch.as_ref().and_then(|launch| {
            let kind = parse_agent_label(&launch.kind)?;
            Some((launch, ManagedAgent { kind, phase: launch.phase }))
        });
        self.managed_agent = launch.map(|(_, managed)| managed);
        self.managed_agent_launch_session = launch
            .and_then(|(launch, _)| launch.session.as_ref())
            .map(persisted);
        self.codex_prompt_ready = doc.ready && self.detected_agent.is_some();
        self.agent_incarnation = doc.incarnation;
        self.live_name_owner = session
            .filter(|session| {
                self.managed_agent_launch_session.as_ref() != Some(&persisted(session))
            })
            .map(|session| AgentNameOwner {
                agent_label: session.agent.clone(),
                session_ref: Some(session_ref(session)),
            });
        if self.native_session_name != doc.name {
            self.revision = self.revision.wrapping_add(1);
        }
        self.native_session_name.clone_from(&doc.name);
        self.native_session_name_seq = doc.name_seq;
        self.reported_resume = doc.resume.as_ref().map(|resume| ReportedAgentResume {
            source: self
                .hook_authority
                .as_ref()
                .map(|hook| hook.source.clone())
                .unwrap_or_default(),
            agent: resume.agent.clone(),
            argv: resume.argv.clone(),
        });
        self.hook_report_sequences = doc.reports.order.clone().into_iter().collect();
        self.suppressed_full_lifecycle_hook_reports =
            doc.reports.suppressed.clone().into_iter().collect();
        self.stale_full_lifecycle_hook_sessions = doc.reports.over.clone().into_iter().collect();

        self.unclear_agent = doc
            .unclear
            .clone()
            .filter(|_| self.effective_agent_label().is_none() && doc.ended.is_none());
        let label = self.named_kind().map(str::to_owned);
        self.agent_name = facts
            .names
            .shown(
                self.id.as_str(),
                label.as_deref(),
                session.map(|session| session.value.as_str()),
                facts.now_ms,
            )
            .map(str::to_owned);
        self.agent_name_owner = self.agent_name.as_ref().and(label.clone()).map(|label| {
            AgentNameOwner {
                agent_label: label,
                session_ref: session.map(session_ref),
            }
        });

        self.names.clone_from(&facts.record.names);
        // Taken back in this process, or by another one. A name that two agents have is shown on
        // both, as core tells it.
        let cleared = facts.names.cleared.get(self.id.as_str()).cloned();
        let hidden = cleared.into_iter().filter(|_| self.agent_name.is_none());
        let told = self.names.as_ref().filter(|names| names.given);
        let mut gone = hidden.chain(self.taken_back.take());
        self.taken_back = gone.find(|gone| told.is_some_and(|names| names.agent == *gone));
        self.follow_metadata(facts.metadata, now);
        let effective_state_change = self.recompute_effective_state(
            previous_label.clone(),
            previous_known,
            previous_state,
            previous_presentation,
            now,
        );
        if self.detected_agent.is_some()
            && self.detected_agent != previous_agent
            && self.program_status.is_none()
        {
            // The first `idle` after a start is no work that got done.
            self.agent_process_acquisition_pending = true;
        }
        if self.state == AgentState::Working {
            self.agent_process_acquisition_pending = false;
        }
        TerminalStateMutation {
            effective_state_change,
            session_ref_changed: previous_session
                != self.current_session_identity_for_persistence(),
            agent_released: previous_label.is_some() && label.is_none(),
        }
    }

    /// This agent was found in the terminal.
    pub(crate) fn see_agent(&mut self, agent: Kind) {
        if self.program_status_active() {
            self.detected_agent = Some(agent);
        } else {
            self.set_detected_agent_process_at(agent, Instant::now(), true);
        }
    }

    /// The agent of the terminal ended. What its hooks still say doesn't count any more.
    pub(crate) fn end_agent(&mut self) {
        let agent = self.detected_agent.or_else(|| self.effective_known_agent());
        let exit = |terminal: &mut Self, agent, state, exited| {
            terminal.set_detected_state_with_screen_signals_at(
                agent,
                state,
                false,
                exited,
                false,
                exited,
                Instant::now(),
            );
        };
        exit(self, agent, AgentState::Idle, true);
        exit(self, None, AgentState::Unknown, false);
        self.unclear_agent = None;
        self.managed_agent = None;
        self.managed_agent_launch_session = None;
    }

    /// Looks how far the start of an agent is. True when it failed, or a person has to answer
    /// first: then the agent loses the name it got for the start.
    pub(crate) fn settle_launch(&mut self) -> bool {
        self.reconcile_managed_agent_at(Instant::now(), false);
        if self
            .managed_agent
            .is_some_and(|managed| managed.phase == ManagedAgentPhase::Blocked)
        {
            self.clear_agent_name();
        }
        self.managed_agent.is_none()
    }

    pub(crate) fn prompt_ready(&mut self, ready: bool) {
        self.codex_prompt_ready = ready;
    }

    /// The order of the last report of a hook that counted.
    pub(crate) fn report_order(&self, source: &str) -> Option<u64> {
        self.hook_report_sequences.get(source).copied()
    }

    /// The kind of agent here that can have a name.
    pub(crate) fn named_kind(&self) -> Option<&str> {
        self.effective_agent_label()
            .or(self.unclear_agent.as_deref())
    }

    /// The kind of agent that the name belongs to.
    pub(crate) fn name_owner(&self) -> Option<&str> {
        self.agent_name_owner
            .as_ref()
            .map(|owner| owner.agent_label.as_str())
    }

    /// Until when an agent that is being started keeps its name.
    pub(crate) fn starting_until_ms(&self) -> Option<u64> {
        let super::ManagedAgentPhase::Pending { deadline, .. } = self.managed_agent?.phase else {
            return None;
        };
        Some(crate::shared::clock::ms(deadline))
    }

    /// The conversation that the agent has open.
    pub(crate) fn session_value(&self) -> Option<&str> {
        self.hook_authority
            .as_ref()
            .and_then(|hook| hook.session_ref.as_ref())
            .or_else(|| {
                self.persisted_agent_session
                    .as_ref()
                    .map(|session| &session.session_ref)
            })
            .map(|session| session.value.as_str())
    }

    /// The same after a hook said something about the terminal of `record`. Core has the state, if
    /// it can keep it.
    pub(crate) fn agent_document_after_report(&self, before: &Agent, record: &Record) -> Agent {
        let mut next = self.agent_document(before);
        if let (Some(hook), Some(said)) = (&mut next.hook, &self.hook_authority) {
            // Core needs a moment to see what is in front of a new terminal.
            let in_shell = record.front.is_none() || record.shell_in_front();
            let keep = said.state == AgentState::Unknown || in_shell;
            hook.state = keep.then_some(said.state);
            hook.program = record.pid.filter(|_| keep);
        }
        next
    }

    /// The document that says what this state says. What it doesn't know comes from `before`.
    pub(crate) fn agent_document(&self, before: &Agent) -> Agent {
        let mut next = before.clone();
        next.terminal = self.id.to_string();
        next.kind = self
            .live_detected_agent()
            .map(|agent| agent_label(agent).to_owned());
        if next.kind != before.kind {
            next.owner = None;
        }
        next.ended = self.recent_agent_process_exit.map(|exit| {
            let known = before.ended.as_ref().filter(|_| before.kind.is_none());
            known.cloned().unwrap_or_else(|| Ended {
                kind: agent_label(exit.agent).to_owned(),
                at_ms: clock::ms(exit.observed_at),
            })
        });
        next.unclear = self
            .unclear_agent
            .clone()
            .filter(|_| self.effective_agent_label().is_none());
        next.ready = self.codex_prompt_ready;
        next.incarnation = self.agent_incarnation;
        next.session = self.current_session_identity_for_persistence().map(
            |(source, agent, kind, value)| Session {
                kind,
                value,
                source,
                agent,
            },
        );
        next.launch = self.managed_agent.map(|managed| Launch {
            kind: agent_label(managed.kind).to_owned(),
            phase: managed.phase,
            session: self.managed_agent_launch_session.as_ref().map(|session| Session {
                kind: session.session_ref.kind,
                value: session.session_ref.value.clone(),
                source: session.source.clone(),
                agent: session.agent.clone(),
            }),
        });
        next.name.clone_from(&self.native_session_name);
        next.name_seq = self.native_session_name_seq;
        next.hook = self.hook_authority.as_ref().map(|hook| {
            let same = before.hook.as_ref().filter(|before| before.source == hook.source);
            Hook {
                source: hook.source.clone(),
                agent: hook.agent_label.clone(),
                state: same.and_then(|before| before.state),
                program: same.and_then(|before| before.program),
            }
        });
        next.resume = self.reported_resume.as_ref().map(|resume| Resume {
            agent: resume.agent.clone(),
            argv: resume.argv.clone(),
        });
        next.reports = HookMemory {
            order: self.hook_report_sequences.clone().into_iter().collect(),
            suppressed: self
                .suppressed_full_lifecycle_hook_reports
                .clone()
                .into_iter()
                .collect(),
            over: self
                .stale_full_lifecycle_hook_sessions
                .clone()
                .into_iter()
                .collect(),
        };
        next
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;
    use crate::shared::agents::Owner;
    use crate::shared::given_names::Running;
    use crate::terminal::TerminalId;

    const SHELL: u32 = 10;
    const AGENT: u32 = 20;

    struct World {
        terminal: TerminalState,
        agent: Agent,
        record: Record,
        names: Names,
        metadata: Metadata,
    }

    impl World {
        /// `kind` runs in front of its shell, and says nothing.
        fn with(kind: &str) -> Self {
            let mut world = Self {
                terminal: TerminalState::new(TerminalId::of_core("t1"), "/tmp".into()),
                agent: Agent {
                    kind: Some(kind.into()),
                    owner: Some(Owner {
                        pid: AGENT,
                        started_ms: 5,
                        group: Some(AGENT),
                    }),
                    ..Agent::default()
                },
                record: Record::default(),
                names: Names::default(),
                metadata: Metadata::default(),
            };
            world.core(json!({"pid": SHELL, "foreground": {"pid": AGENT, "name": kind}}));
            world
        }

        fn core(&mut self, record: Value) -> TerminalStateMutation {
            self.record = Record::read(&record);
            self.follow()
        }

        fn says(&mut self, state: &str, by: &str) -> TerminalStateMutation {
            self.core(json!({"pid": SHELL, "foreground": {"pid": AGENT, "name": "x"},
                             "status": {"state": state}, "status_by": by}))
        }

        fn follow(&mut self) -> TerminalStateMutation {
            self.terminal.follow(&Facts {
                agent: &self.agent,
                record: &self.record,
                names: &self.names,
                metadata: &self.metadata,
                now_ms: 5_000,
            })
        }

        /// What a process does that hears a hook: it tells core and writes the document.
        fn hook(&mut self, event: AppEvent) -> bool {
            let counts = self.terminal.hear(event).is_some();
            let before = self.agent.clone();
            self.agent = self.terminal.agent_document_after_report(&before, &self.record);
            self.metadata = self.terminal.metadata_document(&self.metadata);
            counts
        }

        fn shown(&self) -> (Option<&str>, AgentState) {
            (self.terminal.effective_agent_label(), self.terminal.state)
        }
    }

    fn session(source: &str, agent: &str, value: &str, seq: u64) -> AppEvent {
        AppEvent::AgentSessionReported {
            pane_id: crate::layout::PaneId::from_raw(1),
            source: source.into(),
            agent_label: agent.into(),
            seq: Some(seq),
            session_ref: AgentSessionRef::id(value),
            session_start_source: Some("startup".into()),
        }
    }

    fn state(source: &str, agent: &str, state: AgentState, seq: u64) -> AppEvent {
        AppEvent::HookStateReported {
            pane_id: crate::layout::PaneId::from_raw(1),
            source: source.into(),
            agent_label: agent.into(),
            state,
            message: None,
            seq: Some(seq),
            session_ref: AgentSessionRef::id("s1"),
        }
    }

    #[test]
    fn every_way_to_tell_a_state_gives_the_same_state() {
        for by in [BY_PROGRAM, BY_SCREEN, "someone"] {
            let mut world = World::with("claude");
            assert_eq!(world.shown(), (Some("claude"), AgentState::Unknown));
            for (word, state) in [
                ("working", AgentState::Working),
                ("blocked", AgentState::Blocked),
                ("idle", AgentState::Idle),
                ("done", AgentState::Idle),
            ] {
                world.says(word, by);
                assert_eq!(world.shown(), (Some("claude"), state), "{by} says {word}");
            }
        }
    }

    #[test]
    fn an_agent_is_over_when_its_shell_is_back() {
        let mut world = World::with("claude");
        world.says("working", BY_SCREEN);
        // Another program in front hides nothing: the agent can run behind it.
        world.core(json!({"pid": SHELL, "foreground": {"pid": 30, "name": "vim"}}));
        assert_eq!(world.shown().0, Some("claude"));
        let end = world.core(json!({"pid": SHELL, "foreground": {"pid": SHELL, "name": "sh"}}));
        assert!(end.agent_released);
        assert_eq!(world.shown(), (None, AgentState::Unknown));
    }

    #[test]
    fn a_suspended_agent_stays_as_it_was() {
        let mut world = World::with("claude");
        world.says("working", "someone");
        let mut record = json!({"pid": SHELL, "foreground": {"pid": SHELL, "name": "sh"},
                                "suspended": true, "status": {"state": "working"},
                                "status_by": "someone"});
        world.core(record.clone());
        assert_eq!(world.shown(), (Some("claude"), AgentState::Working));
        record["suspended"] = json!(false);
        record["status"] = Value::Null;
        world.core(record);
        assert_eq!(world.shown().0, None);
    }

    #[test]
    fn a_new_agent_is_there_before_core_sees_that_the_shell_is_not_in_front() {
        let shell = json!({"pid": SHELL, "foreground": {"pid": SHELL, "name": "sh"}});
        let mut world = World::with("pi");
        world.agent.owner.as_mut().unwrap().started_ms = 4_500;
        world.core(shell.clone());
        assert_eq!(world.shown().0, Some("pi"));
        world.agent.owner.as_mut().unwrap().started_ms = 4_000;
        world.core(shell);
        assert_eq!(world.shown().0, None);
    }

    #[test]
    fn an_agent_that_is_the_program_of_its_terminal_runs() {
        let mut world = World::with("claude");
        world.core(json!({"pid": AGENT, "foreground": {"pid": AGENT, "name": "claude"}}));
        assert_eq!(world.shown().0, Some("claude"));
    }

    #[test]
    fn a_session_outlives_the_window_and_its_name_belongs_to_it() {
        let mut world = World::with("claude");
        assert!(world.hook(session("apollo:claude", "claude", "s1", 5)));
        world.follow();
        let identity = world.terminal.verified_agent_identity("core").unwrap();
        assert_eq!((identity.incarnation, identity.session_value.as_str()), (1, "s1"));

        // Another process starts from the document and the labels.
        let mut other = World::with("claude");
        other.agent = serde_json::from_value(serde_json::to_value(&world.agent).unwrap()).unwrap();
        other.agent.session.clone_from(&world.agent.session);
        other.follow();
        assert_eq!(other.terminal.verified_agent_identity("core"), Some(identity));
        assert_eq!(other.agent, world.agent);

        // An old report changes nothing there either.
        assert!(!other.hook(session("apollo:claude", "claude", "s0", 5)));
        assert_eq!(other.agent, world.agent);
    }

    #[test]
    fn a_report_about_a_plain_shell_stays_until_it_is_taken_back() {
        let shell = json!({"pid": SHELL, "foreground": {"pid": SHELL, "name": "sh"}});
        let mut world = World::with("pi");
        world.agent = Agent::default();
        world.core(shell.clone());
        assert_eq!(world.shown(), (None, AgentState::Unknown));
        assert!(world.hook(state("someone", "pi", AgentState::Working, 1)));
        // Core forgets it at once, as the shell is in front.
        world.core(shell.clone());
        assert_eq!(world.shown(), (Some("pi"), AgentState::Working));
        world.hook(state("someone", "pi", AgentState::Idle, 2));
        world.core(shell.clone());
        assert_eq!(world.shown(), (Some("pi"), AgentState::Idle));
        world.hook(AppEvent::HookAuthorityCleared {
            pane_id: crate::layout::PaneId::from_raw(1),
            source: Some("someone".into()),
            seq: Some(3),
        });
        world.core(shell.clone());
        assert_eq!(world.shown(), (None, AgentState::Unknown));

        // Also one that nobody knows.
        world.hook(state("someone", "my-bot", AgentState::Working, 4));
        world.core(shell);
        assert_eq!(world.shown(), (Some("my-bot"), AgentState::Working));
    }

    #[test]
    fn a_report_ends_with_the_agent_and_with_the_program_of_its_terminal() {
        let shell = |pid: u32| json!({"pid": pid, "foreground": {"pid": pid, "name": "sh"}});
        let reported = || {
            let mut world = World::with("pi");
            world.agent = Agent::default();
            world.core(shell(SHELL));
            world.hook(state("someone", "pi", AgentState::Working, 1));
            world.core(shell(SHELL));
            assert_eq!(world.shown(), (Some("pi"), AgentState::Working));
            world
        };
        // The terminal got another shell.
        let mut world = reported();
        world.core(shell(SHELL + 1));
        assert_eq!(world.shown().0, None);

        // The agent itself runs there now, and crashes.
        let mut world = reported();
        world.agent.kind = Some("pi".into());
        world.core(json!({"pid": SHELL, "foreground": {"pid": AGENT, "name": "pi"}}));
        assert_eq!(world.shown().0, Some("pi"));
        world.core(shell(SHELL));
        assert_eq!(world.shown().0, None);
        world.terminal.end_agent();
        assert_eq!(world.terminal.agent_document(&world.agent).hook, None);

        // A report while it was in front never counts after its end.
        let mut world = World::with("pi");
        world.hook(session("apollo:pi", "pi", "s1", 1));
        world.follow();
        assert!(world.hook(state("apollo:pi", "pi", AgentState::Working, 2)));
        assert_eq!(world.agent.hook.as_ref().unwrap().state, None);
        world.says("working", "apollo_3api");
        world.core(shell(SHELL));
        assert_eq!(world.shown().0, None);
    }

    #[test]
    fn what_core_says_about_an_agent_in_front_wins_over_the_document() {
        for (by, wins) in [(BY_PROGRAM, "terminal"), (BY_SCREEN, "screen"), ("other", "hook")] {
            let mut world = World::with("pi");
            world.agent = Agent::default();
            world.core(json!({"pid": SHELL, "foreground": {"pid": SHELL, "name": "sh"}}));
            world.hook(state("someone", "pi", AgentState::Idle, 1));
            world.agent.kind = Some("pi".into());
            world.says("blocked", by);
            assert_eq!(world.shown(), (Some("pi"), AgentState::Blocked), "{wins}");
        }
    }

    #[test]
    fn a_late_report_of_a_released_hook_does_not_count() {
        let mut world = World::with("pi");
        assert!(world.hook(session("apollo:pi", "pi", "s1", 1)));
        world.follow();
        assert!(world.hook(state("apollo:pi", "pi", AgentState::Working, 2)));
        world.says("working", "apollo_3api");
        assert_eq!(world.shown(), (Some("pi"), AgentState::Working));
        assert_eq!(world.terminal.session_value(), Some("s1"));

        assert!(world.hook(AppEvent::HookAuthorityCleared {
            pane_id: crate::layout::PaneId::from_raw(1),
            source: Some("apollo:pi".into()),
            seq: Some(3),
        }));
        assert_eq!(world.agent.session, None);
        world.core(json!({"pid": SHELL, "foreground": {"pid": AGENT, "name": "pi"}}));
        assert_eq!(world.shown(), (Some("pi"), AgentState::Unknown));
        assert!(!world.hook(state("apollo:pi", "pi", AgentState::Working, 4)));
    }

    #[test]
    fn a_state_alone_needs_no_write() {
        let mut world = World::with("pi");
        world.hook(session("apollo:pi", "pi", "s1", 1));
        world.follow();
        world.hook(state("apollo:pi", "pi", AgentState::Working, 2));
        let before = world.agent.clone();
        world.says("working", "apollo_3api");
        world.hook(state("apollo:pi", "pi", AgentState::Idle, 3));
        assert_ne!(before, world.agent);
        assert!(!before.differs(&world.agent));
    }

    #[test]
    fn the_end_of_an_agent_forgets_its_conversation() {
        let mut world = World::with("claude");
        world.hook(session("apollo:claude", "claude", "s1", 1));
        world.follow();
        world.terminal.end_agent();
        let agent = world.terminal.agent_document(&world.agent);
        assert_eq!((agent.kind, agent.session, agent.owner), (None, None, None));
        assert_eq!(agent.incarnation, 1);
    }

    #[test]
    fn a_name_shows_only_for_its_kind_of_agent() {
        let mut world = World::with("claude");
        let claude = Running {
            terminal: "t1",
            kind: Some("claude"),
            session: None,
            label: None,
        };
        world.names.give("reviewer", claude, None);
        world.follow();
        assert_eq!(world.terminal.agent_name.as_deref(), Some("reviewer"));
        world.agent.kind = Some("codex".into());
        world.follow();
        assert_eq!(world.terminal.agent_name, None);
    }

    #[test]
    fn a_name_that_a_person_took_back_is_gone_at_once_and_one_that_two_have_stays() {
        let mut world = World::with("claude");
        let claude = |terminal| Running { terminal, kind: Some("claude"), session: None, label: None };
        let told = |agent: &str, given| {
            Some(crate::shared::records::Names {
                agent: agent.into(),
                short: agent.into(),
                tab: Some(agent.into()),
                given,
                ..Default::default()
            })
        };
        let shown = |world: &World| world.terminal.shown_names().map(|names| names.agent);
        world.names.give("reviewer", claude("t1"), None);
        world.record.names = told("reviewer", true);
        world.follow();
        assert_eq!(shown(&world).as_deref(), Some("reviewer"));
        // It has the label still: here is what core says, as in its own list.
        world.names.give("reviewer", claude("t2"), None);
        world.follow();
        assert_eq!(world.terminal.agent_name, None);
        assert_eq!(shown(&world).as_deref(), Some("reviewer"));
        assert_eq!(world.terminal.shown_tab(), Some("reviewer"));
        world.names.give("tester", claude("t1"), None);
        world.record.names = told("tester", true);
        world.follow();
        assert_eq!(shown(&world).as_deref(), Some("tester"));

        world.terminal.clear_agent_name();
        assert_eq!(shown(&world), None, "before core knows");
        assert_eq!(world.terminal.shown_tab(), None);
        world.names.clear("t1", Some("tester"));
        world.follow();
        assert_eq!(shown(&world), None);
        world.record.names = told("storefront #1", false);
        world.follow();
        assert_eq!(shown(&world).as_deref(), Some("storefront #1"));

        world.terminal.set_manual_label("Logs".into());
        world.record.names = told("Logs", true);
        world.follow();
        world.terminal.clear_manual_label();
        world.follow();
        assert_eq!(shown(&world), None, "also while core tells the old one again");
        world.terminal.set_manual_label("Logs".into());
        assert_eq!(shown(&world).as_deref(), Some("Logs"));
        world.terminal.clear_manual_label();
        world.record.names = told("storefront #1", false);
        world.follow();
        assert_eq!(shown(&world).as_deref(), Some("storefront #1"));
    }
}
