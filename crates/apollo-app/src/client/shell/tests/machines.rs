//! Adding a machine from the command palette.
use super::*;
use crate::client::endpoint::{ProfileId, SavedSshEndpoint};
use crate::client::machine_setup::{recorded, MachineEvent};
use crate::remote::{QuestionKind, SetupStep};

const ID: &str = "0123456789abcdef0123456789abcdef";
const TRUST: &str = "The authenticity of host 'devbox (10.0.0.5)' can't be established.\n\
    ED25519 key fingerprint is SHA256:abcdef.\n\
    Are you sure you want to continue connecting (yes/no/[fingerprint])?";

struct Window {
    shell: ClientShellState,
    size: (u16, u16),
}

impl Window {
    fn new() -> Self {
        recorded::take();
        let mut shell =
            ClientShellState::new(ClientShellConfig::from_config_for(&legacy_shell_config(), true));
        shell.set_endpoint_snapshot_for_generation(
            &ClientEndpointId::Local,
            1,
            Box::new(snapshot()),
        );
        shell.set_pane_surface(surface());
        shell.enable_machines(tokio::sync::mpsc::channel(8).0);
        shell.receive_machine_event(MachineEvent::Hosts(
            ["devbox", "gpu.lab", "ssh://old:2222"].map(str::to_owned).into(),
        ));
        Self {
            shell,
            size: (106, 30),
        }
    }

    fn with_saved(status: ClientEndpointStatus) -> (Self, ClientEndpointId) {
        let mut window = Self::new();
        let id = ClientEndpointId::Ssh(ProfileId::parse(ID).unwrap());
        window.save("workbox", "you@workbox");
        window.shell.set_endpoint_status(&id, status);
        if status == ClientEndpointStatus::Online {
            window.connect(&id);
        }
        (window, id)
    }

    fn save(&mut self, label: &str, target: &str) {
        self.shell.set_endpoint_catalog(&[SavedSshEndpoint {
            id: ProfileId::parse(ID).unwrap(),
            label: label.into(),
            target: target.into(),
            session: "default".into(),
            enabled: true,
        }]);
    }

    fn connect(&mut self, id: &ClientEndpointId) {
        self.shell.set_endpoint_status(id, ClientEndpointStatus::Online);
        self.shell
            .set_endpoint_snapshot_for_generation(id, 2, Box::new(snapshot()));
    }

    fn draw(&mut self) -> String {
        let frame = self.shell.compose(self.size.0, self.size.1).unwrap();
        let text = frame_rows(&frame).join("\n");
        present_shell_test_frame(&mut self.shell, frame);
        text
    }

    fn type_text(&mut self, text: &str) -> ClientShellInput {
        let out = self.shell.handle_input_bytes(text.as_bytes());
        self.draw();
        assert!(out.requests.is_empty(), "typing reached a pane: {text:?}");
        out
    }

    fn search(&mut self, query: &str) -> Vec<String> {
        if self.shell.overlay.is_some() {
            self.type_text("\x15");
        } else {
            self.type_text("\x02p");
        }
        self.type_text(query);
        self.rows()
    }

    fn rows(&self) -> Vec<String> {
        let Some(ClientShellOverlay::CommandPalette(palette)) = &self.shell.overlay else {
            panic!("no palette");
        };
        let rows = self.shell.palette_rows(palette);
        rows.into_iter().map(|row| row.label).collect()
    }

    /// The box that `step` belongs to is always the newest one.
    fn step(&mut self, step: SetupStep) -> String {
        let id = self.shell.next_machine_box;
        assert!(self.shell.receive_machine_event(MachineEvent::Step(id, step)));
        self.settle();
        self.draw()
    }

    fn settle(&mut self) {
        if let Some(ClientShellOverlay::Machine(view)) = self.shell.overlay.as_mut() {
            view.settle();
        }
    }

    fn ask(&mut self, kind: QuestionKind, text: &str, again: bool) -> String {
        self.step(SetupStep::Question {
            kind,
            text: text.into(),
            again,
        })
    }
}

#[test]
fn hosts_follow_commands_and_typed_machines_lead() {
    let mut window = Window::new();
    assert!(window.search("").contains(&"Add machine".to_owned()));
    assert!(!window.rows().iter().any(|row| row.starts_with("connect to")));

    assert_eq!(window.search("devb"), ["connect to devbox"]);
    let split = window.search("lab");
    assert_eq!(split.last().unwrap(), "connect to gpu.lab");

    for (typed, first) in [
        ("you@new", "connect to you@new"),
        ("ssh -p 2222 you@new", "connect to ssh://you@new:2222"),
        ("new:2222", "connect to ssh://new:2222"),
    ] {
        assert_eq!(window.search(typed)[0], first, "{typed}");
    }
    window.search("ssh -J jump you@new");
    let view = window.draw();
    assert!(view.contains("~/.ssh/config"), "{view}");
    window.type_text("\r");
    assert!(recorded::take().is_empty(), "a refused address starts nothing");
}

#[test]
fn saved_machines_are_offered_once_and_not_added_again() {
    let (mut window, id) = Window::with_saved(ClientEndpointStatus::Online);
    let rows = window.search("workbox");
    assert_eq!(rows, ["go to workbox", "remove machine workbox"]);
    assert_eq!(window.search("you@workbox")[0], "go to workbox");
    assert_eq!(window.search("ssh workbox")[0], "go to workbox");
    assert_eq!(window.search("root@workbox")[0], "connect to root@workbox");
    window.search("you@workbox");
    let out = window.type_text("\r");
    assert!(matches!(
        out.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint { endpoint_id, target: None, .. }] if endpoint_id == &id
    ));
    assert!(recorded::take().is_empty());
}

#[test]
fn the_add_command_lists_machines_and_takes_bare_names() {
    let mut window = Window::new();
    window.search("add machine");
    window.type_text("\r");
    assert_eq!(
        window.rows(),
        ["connect to devbox", "connect to gpu.lab", "connect to ssh://old:2222"]
    );
    let view = window.draw();
    assert!(view.contains("Add machine") && view.contains("you@host"), "{view}");
    window.type_text("brandnew");
    assert_eq!(window.rows(), ["connect to brandnew"]);
    window.type_text("\r");
    assert_eq!(recorded::take(), ["start add brandnew"]);
}

#[test]
fn a_whole_setup_needs_only_the_keyboard() {
    let mut window = Window::new();
    window.search("you@devbox");
    window.type_text("\r");
    assert_eq!(recorded::take(), ["start add you@devbox"]);
    let view = window.draw();
    assert!(view.contains("Connect to you@devbox") && view.contains("Signing in"), "{view}");

    let view = window.ask(QuestionKind::Trust, TRUST, false);
    assert!(view.contains("SHA256:abcdef") && !view.contains("yes/no"), "{view}");
    window.type_text("\r");
    let view = window.ask(QuestionKind::Secret, "you@devbox's password:", false);
    assert!(view.contains("password:"), "{view}");
    window.type_text("wr\u{f6}ng x");
    window.type_text("\r");
    let view = window.ask(QuestionKind::Secret, "you@devbox's password:", true);
    assert!(view.contains("not right"), "{view}");
    window.type_text("no\x15");
    window.shell.handle_input_bytes(b"\x1b[200~s\tcret!!\r\n\x1b[201~");
    window.type_text("\x7f");
    let view = window.draw();
    assert!(view.contains("•••••••") && !view.contains("cret"), "{view}");
    assert!(!format!("{:?}", window.shell.overlay).contains("cret!"));
    window.type_text("\r");
    assert_eq!(recorded::take(), ["answer yes", "answer wr\u{f6}ng x", "answer s\tcret!"]);

    let command = "curl -fsSL https://example/install.sh | sh";
    let view = window.step(SetupStep::Missing {
        command: command.into(),
    });
    assert!(view.contains(command), "{view}");
    assert!(recorded::take().is_empty(), "nothing is installed without a yes");
    let copied = window.type_text("c");
    assert!(matches!(
        copied.actions.as_slice(),
        [ClientShellAction::ClipboardWrite(bytes)] if bytes == command.as_bytes()
    ));
    window.type_text("\r");
    window.step(SetupStep::Starting);
    window.step(SetupStep::Ready);
    assert_eq!(recorded::take(), ["install", "save"]);
    window.step(SetupStep::Saved {
        id: ID.into(),
        label: "devbox".into(),
    });
    assert_eq!(recorded::take(), ["closed"]);
    assert_eq!(window.shell.advance_machine_box(), (false, None));

    window.save("devbox", "you@devbox");
    let id = ClientEndpointId::Ssh(ProfileId::parse(ID).unwrap());
    window.connect(&id);
    assert_eq!(window.shell.advance_machine_box(), (true, None));
    let view = window.draw();
    assert!(view.contains("devbox is connected") && view.contains("Codex"), "{view}");
    window.type_text("j");
    let out = window.type_text("\r");
    assert_eq!(recorded::take(), [format!("launch {ID} codex codex Some(\"pane_1\")")]);
    assert!(matches!(
        out.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint { endpoint_id, .. }] if endpoint_id == &id
    ));
    assert!(window.shell.overlay.is_none());
}

#[test]
fn escape_cancels_at_every_step_and_late_steps_are_ignored() {
    for step in [
        SetupStep::SigningIn,
        SetupStep::Question {
            kind: QuestionKind::Secret,
            text: "Password:".into(),
            again: false,
        },
        SetupStep::Missing {
            command: "curl".into(),
        },
        SetupStep::Starting,
    ] {
        let mut window = Window::new();
        window.search("you@devbox");
        window.type_text("\r");
        window.step(step.clone());
        recorded::take();
        window.type_text("abc\x1b");
        assert!(window.shell.overlay.is_none(), "{step:?}");
        assert_eq!(recorded::take(), ["closed"], "{step:?}");
        let id = window.shell.next_machine_box;
        let late = MachineEvent::Step(id, SetupStep::Ready);
        assert!(!window.shell.receive_machine_event(late));
        assert!(recorded::take().is_empty(), "a canceled setup is never saved");
    }
}

#[test]
fn a_key_for_the_last_screen_does_not_confirm_the_next() {
    for step in [
        SetupStep::Question {
            kind: QuestionKind::Trust,
            text: TRUST.into(),
            again: false,
        },
        SetupStep::Missing {
            command: "curl".into(),
        },
    ] {
        let mut window = Window::new();
        window.search("you@devbox");
        window.type_text("\r");
        let id = window.shell.next_machine_box;
        window
            .shell
            .receive_machine_event(MachineEvent::Step(id, step));
        recorded::take();
        window.type_text("\r");
        assert!(recorded::take().is_empty());
        window.settle();
        window.type_text("\r");
        assert_eq!(recorded::take().len(), 1);
    }
    // An empty password is not an answer either.
    let mut window = Window::new();
    window.search("you@devbox");
    window.type_text("\r");
    window.ask(QuestionKind::Secret, "Password:", false);
    recorded::take();
    window.type_text("\r");
    assert!(recorded::take().is_empty());
}

#[test]
fn a_restarted_server_or_a_popup_does_not_send_a_password_to_a_pane() {
    for popup in [false, true] {
        let mut window = Window::new();
        window.search("you@devbox");
        window.type_text("\r");
        window.ask(QuestionKind::Secret, "Password:", false);
        recorded::take();
        window.type_text("se");
        if popup {
            let mut shown = surface_with_popup();
            shown.surface_revision += 1;
            window.shell.set_pane_surface(shown);
        } else {
            let mut restarted = snapshot();
            restarted.boot_id = "another-boot".into();
            window.shell.set_endpoint_snapshot_for_generation(
                &ClientEndpointId::Local,
                9,
                Box::new(restarted),
            );
        }
        for input in [&b"cret"[..], b"\x1b[200~ word\x1b[201~", b"\r"] {
            let out = window.shell.handle_input_bytes(input);
            assert!(out.requests.is_empty(), "popup {popup}: a pane got {input:?}");
        }
        assert_eq!(recorded::take(), ["answer secret word"], "popup {popup}");
    }
}

#[test]
fn a_failure_can_be_retried_or_edited() {
    let mut window = Window::new();
    window.search("you@devbx");
    window.type_text("\r");
    let failed = SetupStep::Failed {
        message: "There is no machine named devbx.".into(),
        hint: Some("Check the name.".into()),
    };
    let view = window.step(failed.clone());
    assert!(view.contains("no machine named") && view.contains("Check the name"), "{view}");
    window.type_text("\r");
    assert_eq!(
        recorded::take(),
        ["start add you@devbx", "closed", "start add you@devbx"]
    );
    window.step(failed);
    window.type_text("e");
    assert_eq!(window.rows()[0], "connect to you@devbx");
}

#[test]
fn a_machine_can_be_signed_in_to_again_and_removed() {
    let (mut window, id) = Window::with_saved(ClientEndpointStatus::Attention);
    window
        .shell
        .set_machine_diagnostic(&id, "you@workbox: Permission denied (publickey).".into());
    assert_eq!(
        window.search("workbox"),
        ["sign in to workbox", "remove machine workbox"]
    );
    window.type_text("\r");
    assert_eq!(recorded::take(), [format!("start reconnect {ID}")]);
    window.step(SetupStep::Saved {
        id: ID.into(),
        label: "workbox".into(),
    });
    window.connect(&id);
    assert_eq!(window.shell.advance_machine_box(), (true, Some(id.clone())));
    assert!(window.shell.overlay.is_none());
    recorded::take();

    window.search("remove machine");
    window.type_text("\r");
    let view = window.draw();
    assert!(view.contains("Remove workbox?") && view.contains("keep running"), "{view}");
    assert!(recorded::take().is_empty());
    window.settle();
    window.type_text("\r");
    assert_eq!(recorded::take(), [format!("remove {ID}")]);
    let box_id = window.shell.next_machine_box;
    window
        .shell
        .receive_machine_event(MachineEvent::Removed(box_id, Ok(())));
    assert!(window.shell.overlay.is_none());
}

#[test]
fn an_offline_machine_on_screen_can_still_be_signed_in_to() {
    let (mut window, id) = Window::with_saved(ClientEndpointStatus::Online);
    window.shell.active_endpoint_id = id.clone();
    window
        .shell
        .set_endpoint_status(&id, ClientEndpointStatus::Attention);
    window
        .shell
        .set_machine_diagnostic(&id, "Permission denied (password).".into());
    let draw = |window: &mut Window| {
        // The event loop draws this view as frozen, so no frame is confirmed.
        window.shell.compose(106, 30).unwrap();
    };
    window.shell.handle_input_bytes(b"\x02p");
    draw(&mut window);
    window.shell.handle_input_bytes(b"split vert");
    draw(&mut window);
    let out = window.shell.handle_input_bytes(b"\r");
    assert!(out.actions.is_empty() && out.requests.is_empty(), "no command runs there");
    window.shell.handle_input_bytes(b"\x15sign in");
    draw(&mut window);
    window.shell.handle_input_bytes(b"\r");
    assert_eq!(recorded::take(), [format!("start reconnect {ID}")]);
}

#[test]
fn remote_windows_say_why_machines_cannot_be_added() {
    let mut window = Window::new();
    window.shell.machine_events = None;
    window.search("add machine");
    let view = window.draw();
    assert!(view.contains("without --remote"), "{view}");
    window.type_text("\r");
    assert!(recorded::take().is_empty());
}

#[test]
fn nothing_is_drawn_outside_the_box() {
    let long = "w\u{754c}de ".repeat(60);
    let steps = [
        SetupStep::SigningIn,
        SetupStep::Question {
            kind: QuestionKind::Trust,
            text: format!("{long}\n{TRUST}"),
            again: false,
        },
        SetupStep::Question {
            kind: QuestionKind::Secret,
            text: long.clone(),
            again: true,
        },
        SetupStep::Missing {
            command: format!("curl {}", "x".repeat(300)),
        },
        SetupStep::Failed {
            message: long.clone(),
            hint: Some(long.clone()),
        },
    ];
    for size in [(106, 30), (80, 24), (50, 14), (30, 10), (20, 8)] {
        for (index, step) in steps.iter().enumerate() {
            let mut window = Window::new();
            window.search(&format!("you@{}", "h".repeat(200)));
            window.type_text("\r");
            // The tab bar's own hint changes under any prompt in control mode.
            window.shell.mode = ClientShellMode::Terminal;
            window.step(step.clone());
            if index == 2 {
                window.type_text(&"p".repeat(200));
            }
            let before = {
                let overlay = window.shell.overlay.take();
                let frame = window.shell.compose(size.0, size.1).unwrap();
                window.shell.overlay = overlay;
                frame.to_ratatui_buffer().unwrap()
            };
            let frame = window.shell.compose(size.0, size.1).unwrap();
            let after = frame.to_ratatui_buffer().unwrap();
            let changed = (0..size.1)
                .flat_map(|y| (0..size.0).map(move |x| (x, y)))
                .filter(|&at| before[at].symbol() != after[at].symbol())
                .collect::<Vec<_>>();
            let corner = |symbol| {
                (0..size.1)
                    .flat_map(|y| (0..size.0).map(move |x| (x, y)))
                    .filter(|&at| after[at].symbol() == symbol && before[at].symbol() != symbol)
                    .collect::<Vec<_>>()
            };
            let (top, bottom) = (corner("\u{250c}")[0], *corner("\u{2518}").last().unwrap());
            for (x, y) in changed {
                assert!(
                    (top.0..=bottom.0).contains(&x) && (top.1..=bottom.1).contains(&y),
                    "{size:?} step {index}: ({x},{y}) is outside {top:?}..{bottom:?}"
                );
            }
            // The frame itself stays whole.
            for y in top.1 + 1..bottom.1 {
                assert_eq!(after[(top.0, y)].symbol(), "\u{2502}", "{size:?} {index}");
                assert_eq!(after[(bottom.0, y)].symbol(), "\u{2502}", "{size:?} {index}");
            }
        }
    }
}
