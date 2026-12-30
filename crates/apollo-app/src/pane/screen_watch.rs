//! Reads off the screen how an agent is that tells nothing itself. Which agent it is comes from
//! outside, and only the process that reports for all others watches.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, watch, Notify};

use super::agent_detection::{
    decide_detection_screen_read, decide_screen_detection_publish, DetectionPublishDecision,
    DetectionScreenReadDecision, DetectionScreenReadInput, DetectionTextCache,
    PendingIdleConfirmation, ScreenDetectionPublishInput, AGENT_PENDING_IDLE_RECHECK,
    AGENT_STARTUP_GRACE_WINDOW,
};
use super::{publish_codex_prompt_observation, publish_state_changed_event, PaneTerminal};
use crate::detect::{Agent, AgentState};
use crate::events::AppEvent;
use crate::layout::PaneId;
use crate::render_signal::RenderSignal;

const TICK: Duration = Duration::from_millis(300);
const TICK_WITHOUT_AGENT: Duration = Duration::from_millis(500);
const TICK_WITH_FOREIGN_COLORS: Duration = Duration::from_millis(50);

/// The agent whose screen counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Watched {
    pub agent: Agent,
    /// When it was seen first, if that was just now. Its first screens say nothing.
    pub appeared: Option<Instant>,
}

pub(super) struct ScreenWatch {
    pub pane_id: PaneId,
    pub shell_pid: Arc<AtomicU32>,
    pub terminal: Arc<PaneTerminal>,
    pub content_seq: Arc<AtomicU64>,
    pub detection_content_seq: Arc<AtomicU64>,
    pub events: mpsc::Sender<AppEvent>,
    pub render_notify: Arc<Notify>,
    pub render_dirty: Arc<RenderSignal>,
    pub watched: watch::Receiver<Option<Watched>>,
}

/// What was published last, and what it was read from.
struct Reading {
    agent: Agent,
    quiet_until: Option<Instant>,
    state: AgentState,
    visible_idle: bool,
    visible_blocker: bool,
    visible_working: bool,
    refreshed: Option<Instant>,
    text: DetectionTextCache,
    scanned: Option<u64>,
    pending_idle: PendingIdleConfirmation,
}

impl Reading {
    fn new(watched: Watched) -> Self {
        Self {
            agent: watched.agent,
            quiet_until: watched
                .appeared
                .map(|appeared| appeared + AGENT_STARTUP_GRACE_WINDOW),
            state: AgentState::Unknown,
            visible_idle: false,
            visible_blocker: false,
            visible_working: false,
            refreshed: None,
            text: DetectionTextCache::default(),
            scanned: None,
            pending_idle: PendingIdleConfirmation::default(),
        }
    }
}

impl ScreenWatch {
    pub(super) async fn run(mut self) {
        let mut reading: Option<Reading> = None;
        let mut watched = None;
        let mut prompt_ready = false;
        loop {
            let tick = if self.terminal.has_transient_default_color_override() {
                TICK_WITH_FOREIGN_COLORS
            } else {
                match &reading {
                    Some(reading) if reading.pending_idle.active() => AGENT_PENDING_IDLE_RECHECK,
                    Some(_) => TICK,
                    None => TICK_WITHOUT_AGENT,
                }
            };
            let changed = tokio::select! {
                _ = tokio::time::sleep(tick) => false,
                changed = self.watched.changed() => match changed {
                    Ok(()) => true,
                    Err(_) => return,
                }
            };
            let shell_pid = self.shell_pid.load(Ordering::Acquire);
            if shell_pid > 0
                && self
                    .terminal
                    .maybe_restore_host_terminal_theme(self.pane_id, shell_pid)
                && self.render_dirty.request_pty(self.pane_id)
            {
                self.render_notify.notify_one();
            }

            if changed {
                let now_watched = *self.watched.borrow_and_update();
                if watched.is_some() && now_watched != watched {
                    // The next agent must not be judged by the title of the last one.
                    self.terminal.clear_agent_osc_state();
                }
                publish_codex_prompt_observation(
                    &self.events,
                    self.pane_id,
                    Some(Agent::Codex),
                    "",
                    None,
                    false,
                    &mut prompt_ready,
                )
                .await;
                watched = now_watched;
                reading = watched.map(Reading::new);
            }
            if let Some(reading) = &mut reading {
                self.read(reading, &mut prompt_ready).await;
            }
        }
    }

    async fn read(&self, reading: &mut Reading, prompt_ready: &mut bool) {
        let now = Instant::now();
        if let Some(until) = reading.quiet_until {
            reading.pending_idle.clear();
            if now >= until {
                reading.quiet_until = None;
            }
            return;
        }
        let agent = Some(reading.agent);
        let content = Some(self.detection_content_seq.load(Ordering::Relaxed));
        let due = decide_detection_screen_read(DetectionScreenReadInput {
            state: reading.state,
            agent,
            pending_idle_active: reading.pending_idle.active(),
            agent_changed: false,
            process_exited: false,
            current_detection_content_seq: content,
            last_screen_scan_detection_content_seq: reading.scanned,
        });
        if due == DetectionScreenReadDecision::Skip {
            return;
        }
        reading
            .text
            .refresh(&self.content_seq, || self.terminal.detection_text_for_cache());
        reading.scanned = content;
        let detection = reading.text.classify(
            agent,
            &self.terminal.agent_osc_title(),
            &self.terminal.agent_osc_progress(),
            false,
        );
        publish_codex_prompt_observation(
            &self.events,
            self.pane_id,
            agent,
            &reading.text.text,
            detection.as_ref(),
            false,
            prompt_ready,
        )
        .await;
        let Some(screen_detection) = detection else {
            reading.pending_idle.clear();
            return;
        };
        let decision = decide_screen_detection_publish(
            ScreenDetectionPublishInput {
                screen_detection,
                current_state: reading.state,
                last_visible_idle: reading.visible_idle,
                last_visible_blocker: reading.visible_blocker,
                last_visible_working: reading.visible_working,
                last_visible_signal_refresh: reading.refreshed,
                process_exited: false,
                agent_changed: false,
                now,
            },
            &mut reading.pending_idle,
        );
        let DetectionPublishDecision::Publish {
            state,
            visible_idle,
            visible_blocker,
            visible_working,
            ..
        } = decision
        else {
            return;
        };
        let changed = state != reading.state;
        reading.state = state;
        reading.visible_idle = visible_idle;
        reading.visible_blocker = visible_blocker;
        reading.visible_working = visible_working;
        reading.refreshed = (visible_blocker || visible_working).then_some(now);
        if changed {
            publish_state_changed_event(
                self.events.clone(),
                self.pane_id,
                agent,
                state,
                visible_blocker,
                visible_working,
                false,
                now,
            )
            .await;
        }
    }
}
