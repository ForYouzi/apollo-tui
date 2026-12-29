//! Ordered status handoff regressions using a disposable real PTY.
use super::*;
use crate::detect::ProgramStatus;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::time::{Duration, Instant};

struct Fixture(std::path::PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn shell_return_orders_the_next_anonymous_status_after_its_handoff() {
    if !crate::brand::IS_APOLLO_SERVER {
        return;
    }
    let base = std::env::var_os("CLAUDE_JOB_DIR")
        .map(|dir| std::path::PathBuf::from(dir).join("tmp"))
        .unwrap_or_else(std::env::temp_dir);
    let dir = Fixture(base.join(format!(
        "apollo-shell-handoff-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )));
    std::fs::create_dir(&dir.0).unwrap();
    // One long-lived process with no children: the script blocks reading a FIFO
    // that gets no data. A looping `sleep` would start and reap children, and a
    // probe under load could then miss the agent.
    let amp = dir.0.join("amp");
    let fifo = dir.0.join("amp.fifo");
    assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
    std::fs::write(&amp, "#!/bin/sh\nread _ < \"$0.fifo\"\n").unwrap();
    std::fs::set_permissions(&amp, std::fs::Permissions::from_mode(0o755)).unwrap();
    let pane_id = PaneId::from_raw(71);
    let (events, mut rx) = mpsc::channel(16);
    // Drive the real detection functions explicitly so event application can be paused.
    let runtime = PaneRuntime::spawn_shell_command(
        pane_id, 24, 80, dir.0.clone(), "exec /bin/sh -i",
        &PaneLaunchEnv::default(), AgentDetection::Disabled, 0,
        crate::terminal_theme::TerminalTheme::default(), None, events.clone(),
        Arc::new(Notify::new()), Arc::new(RenderSignal::new()),
    ).unwrap();
    let shell = runtime.child_pid().unwrap();
    runtime.try_send_bytes(Bytes::from_static(b"./amp &\r")).unwrap();
    // A writer can open the FIFO once the script reads it. Before that, macOS
    // `/bin/sh` may still replace itself, and a probe could miss the agent.
    // Closing the writer would end the script, so it stays open.
    let mut writer = None;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if writer.is_none() {
                let mut fifo_writer = std::fs::OpenOptions::new();
                fifo_writer.write(true).custom_flags(libc::O_NONBLOCK);
                writer = fifo_writer.open(&fifo).ok();
            }
            if writer.is_some()
                && crate::detect::pane_shell_is_idle(shell)
                && probe_live_background_known_agent(shell, Some(Agent::Amp), None).is_some()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();

    let mut state = crate::terminal::TerminalState::new(
        crate::terminal::TerminalId::alloc(), dir.0.clone(),
    );
    state.set_detected_agent_process_at(Agent::Pi, Instant::now(), true);
    state.set_program_status_at(Some(ProgramStatus {
        state: AgentState::Working, agent: Some(Agent::Amp),
    }), Instant::now());
    state.set_agent_name("background-amp".into());
    runtime.sync_detection_authority(&state);
    let mut batch = ProgramStatusBatchState::default();
    batch.adopt_if_current(&read_synced_expected_agents(&runtime.expected_known_agent));
    assert_eq!(batch.fallback_agent, Some(Agent::Pi));
    let mut tracker = AgentJobTracker::default();
    assert!(report_self_reported_agent_shell_return(
        &runtime.self_reported_agent_active,
        DetectionAuthority::Program as u8,
        &runtime.expected_known_agent,
        &mut tracker, &mut batch,
        shell, Instant::now(), &mut None, &events, pane_id,
    ).await);
    let (bg, observed_at) = loop {
        if let Some(AppEvent::ReportedAgentShellReturned {
            live_background_agent, observed_at, ..
        }) = rx.recv().await {
            break (live_background_agent, observed_at);
        }
    };
    assert_eq!(bg, Some(Agent::Amp));
    assert!(runtime.accept_reported_shell_return(observed_at));

    // Accept the observation, but delay applying it while the next inbox drains.
    runtime.terminal.queue_program_status_reports(vec![
        Some(ProgramStatus { state: AgentState::Working, agent: None }), None,
    ]);
    let consume = async {
        tokio::time::sleep(Duration::from_millis(30)).await;
        state.clear_self_reported_agent_with_background(bg, observed_at);
        runtime.sync_detection_authority(&state);
        for _ in 0..2 {
            let (status, live_background_agent, at) = loop {
                if let Some(AppEvent::ProgramStatusChanged {
                    status, live_background_agent, observed_at, ..
                }) = rx.recv().await {
                    break (status, live_background_agent, observed_at);
                }
            };
            if status.is_none() {
                assert_eq!(live_background_agent, Some(Agent::Amp), "clear must probe Amp, not the pre-return Pi fallback");
            }
            state.set_program_status_with_background_at(status, live_background_agent, at);
            runtime.sync_detection_authority(&state);
        }
    };
    let reset = Notify::new();
    let child = AtomicU32::new(shell);
    let drive = wait_for_detection_reset(
        Duration::from_millis(150), &reset, &runtime.expected_known_agent,
        &mut batch, &child, &mut tracker, &runtime.terminal, &events, pane_id,
    );
    tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(drive, consume); })
        .await.unwrap();
    assert_eq!(state.effective_known_agent(), Some(Agent::Amp));
    assert_eq!(state.agent_name.as_deref(), Some("background-amp"));
}
