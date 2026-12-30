//! Adding a machine from the command palette.
use super::*;
use crate::client::endpoint::{ProfileId, SavedSshEndpoint};
use crate::client::machine_setup::{recorded, MachineEvent};
use crate::remote::{QuestionKind, SetupStep, SshDefaults};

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
        // From here on no command is started for real.
        recorded::take();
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

    /// Opens the list of machines from the command palette.
    fn list(&mut self) -> String {
        self.search("connect to remote");
        self.type_text("\r");
        self.draw()
    }

    fn add(&mut self, target: &str) {
        self.list();
        self.type_text(target);
        self.type_text("\r");
    }

    fn defaults(&mut self, host: &str, user: &str) {
        self.shell
            .receive_machine_event(MachineEvent::Defaults(SshDefaults {
                host: host.into(),
                user: user.into(),
                port: 22,
            }));
    }

    fn changed(&mut self, result: Result<(), String>) -> String {
        let id = self.shell.next_machine_box;
        assert!(self
            .shell
            .receive_machine_event(MachineEvent::Changed(id, result)));
        self.draw()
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
fn the_palette_has_one_entry_for_every_machine() {
    let remote = ["Connect to remote"];
    let (mut window, _) = Window::with_saved(ClientEndpointStatus::Attention);
    let rows = window.search("");
    assert_eq!(rows.iter().filter(|row| *row == remote[0]).count(), 1);
    assert!(
        !rows
            .iter()
            .any(|row| row.contains("workbox") || row.contains("devbox")),
        "{rows:?}"
    );
    assert_eq!(window.search("add machine"), ["Add machine"]);
    for words in ["ssh", "remote", "sign in", "reconnect"] {
        assert!(
            window.search(words).contains(&remote[0].to_owned()),
            "{words}"
        );
    }
    // Any machine finds it too, and the list opens with the same search.
    for (typed, listed) in [
        ("workb", "you@workbox"),
        ("devb", "devbox"),
        ("root@new", "connect to root@new"),
        ("ssh -p 2222 you@new", "connect to you@new:2222"),
        ("ssh -J jump you@new", "~/.ssh/config"),
    ] {
        assert_eq!(window.search(typed), remote, "{typed}");
        window.type_text("\r");
        let view = window.draw();
        assert!(view.contains(&format!("› {typed}")) && view.contains(listed), "{view}");
        window.type_text("\x1b");
        window.type_text("\x1b");
    }
    // Even when the name is also one of the command's own words.
    window
        .shell
        .receive_machine_event(MachineEvent::Hosts(vec!["server.lab".into(), "db".into()]));
    window.search("server");
    window.type_text("\r");
    let view = window.draw();
    assert!(view.contains("› server") && !view.contains("  db "), "{view}");
    window.type_text("\x1b");
    window.type_text("\x1b");
    assert!(window.search("no such thing").is_empty());
    assert!(recorded::take().is_empty(), "the palette itself starts nothing");
}

#[test]
fn a_typed_address_of_a_saved_machine_goes_there() {
    let (mut window, id) = Window::with_saved(ClientEndpointStatus::Online);
    window.list();
    for typed in ["you@workbox", "ssh workbox", "workbox"] {
        window.type_text(&format!("\x15{typed}"));
        let view = window.draw();
        assert!(view.contains("go there") && !view.contains("connect to you"), "{typed}: {view}");
    }
    let out = window.type_text("\r");
    assert!(matches!(
        out.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint { endpoint_id, target: None, .. }] if endpoint_id == &id
    ));
    assert!(recorded::take().is_empty());
}

#[test]
fn the_list_leads_back_to_this_computer() {
    let (mut window, id) = Window::with_saved(ClientEndpointStatus::Online);
    assert!(!window.list().contains("this computer"), "already there");
    window.shell.overlay = None;
    window.shell.active_endpoint_id = id;
    assert_eq!(window.search("local"), ["Connect to remote"]);
    window.type_text("\x1b");
    window.type_text("\x1b");
    let view = window.list();
    assert!(view.contains("this computer") && view.contains("you are here"), "{view}");
    window.type_text("local");
    let view = window.draw();
    assert!(view.contains("go there") && !view.contains("^D"), "nothing to edit: {view}");
    window.type_text("\t\x04");
    assert!(window.draw().contains("Connect to remote"));
    let out = window.type_text("\r");
    assert!(matches!(
        out.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint { endpoint_id, .. }] if endpoint_id.is_local()
    ));
}

#[test]
fn a_new_machine_is_added_with_another_username() {
    let mut window = Window::new();
    let view = window.list();
    assert!(view.contains("Add new remote machine") && view.contains("gpu.lab"), "{view}");
    assert!(view.contains("old:2222") && !view.contains("ssh://"), "{view}");
    // Nothing is saved yet, so Enter opens the form.
    window.type_text("\r");
    let view = window.draw();
    assert!(view.contains("Host") && view.contains("User") && view.contains("Port"), "{view}");
    window.type_text("\r");
    let view = window.draw();
    assert!(view.contains("Add the machine's name"), "{view}");
    assert!(recorded::take().is_empty());

    window.type_text("gpu.lab\t");
    window.defaults("gpu.lab", "me");
    let view = window.draw();
    assert!(view.contains("me") && view.contains("ssh gpu.lab"), "{view}");
    window.type_text("alice\t");
    let view = window.draw();
    assert!(view.contains("SSH would use me") && view.contains("ssh alice@gpu.lab"), "{view}");
    window.type_text("99999\r");
    let view = window.draw();
    assert!(view.contains("1 to 65535") && !view.contains("$ ssh"), "{view}");
    assert!(recorded::take().is_empty(), "a wrong port starts nothing");
    window.type_text("\x152222\tGPU box\r");
    assert_eq!(
        recorded::take(),
        ["start add ssh://alice@gpu.lab:2222 --label=GPU box"]
    );
    let view = window.draw();
    assert!(view.contains("Connecting to GPU box") && view.contains("Sign in as alice"), "{view}");

    // Escape stops the setup and keeps what was typed.
    window.type_text("\x1b");
    assert_eq!(recorded::take(), ["closed"]);
    let view = window.draw();
    assert!(view.contains("Add new remote machine") && view.contains("alice"), "{view}");
}

#[test]
fn a_known_host_opens_the_form_and_a_typed_one_connects() {
    let mut window = Window::new();
    window.list();
    window.type_text("devb");
    assert!(window.draw().contains("tab edit"), "its user can be changed too");
    window.type_text("\r");
    let view = window.draw();
    assert!(view.contains("$ ssh devbox"), "{view}");
    // The host is there already; typing goes to the user.
    window.type_text("bob");
    assert!(window.draw().contains("$ ssh bob@devbox"));
    window.type_text("\r");
    assert_eq!(recorded::take(), ["start add bob@devbox"]);

    let mut window = Window::new();
    window.list();
    window.type_text("lab");
    let view = window.draw();
    assert!(view.contains("gpu.lab") && !view.contains("devbox"), "{view}");
    assert!(view.contains("connect to lab"), "any name can be added: {view}");
    window.type_text("\x15root@lab");
    assert!(window.draw().contains("connect to root@lab"));
    window.type_text("\t");
    let view = window.draw();
    assert!(view.contains("$ ssh root@lab") && view.contains("Port"), "{view}");
    window.type_text("\x1b");
    window.type_text("\r");
    assert_eq!(recorded::take(), ["start add root@lab"]);
}

#[test]
fn a_pasted_address_fills_the_fields() {
    for paste in ["ssh -p 2222 -l alice gpu.lab", "alice@gpu.lab:2222", "ssh://alice@gpu.lab:2222/"] {
        let mut window = Window::new();
        window.list();
        window.type_text("\r");
        window
            .shell
            .handle_input_bytes(format!("\x1b[200~{paste}\n\x1b[201~").as_bytes());
        let view = window.draw();
        assert!(view.contains("$ ssh -p 2222 alice@gpu.lab"), "{paste}: {view}");
        window.type_text("\r");
        assert_eq!(recorded::take(), ["start add ssh://alice@gpu.lab:2222"], "{paste}");
    }
}

#[test]
fn a_saved_machine_gets_another_username_only_when_it_works() {
    let (mut window, id) = Window::with_saved(ClientEndpointStatus::Online);
    let view = window.list();
    assert!(view.contains("1 saved") && view.contains("you@workbox"), "{view}");
    assert!(view.contains("online") && view.contains("edit"), "{view}");
    window.type_text("\t");
    let view = window.draw();
    assert!(view.contains("Edit workbox") && view.contains("↵ save"), "{view}");
    assert!(!view.contains("save and connect"), "nothing changed yet: {view}");
    window.type_text("\x15alice");
    let view = window.draw();
    assert!(view.contains("save and connect") && view.contains("stays as it is"), "{view}");
    window.type_text("\r");
    let edit = format!("start edit {ID} --target alice@workbox");
    assert_eq!(recorded::take(), [edit]);
    let view = window.step(SetupStep::Failed {
        message: "alice@workbox: Permission denied.".into(),
        hint: None,
    });
    assert!(view.contains("workbox still uses you@workbox"), "{view}");
    window.type_text("\t");
    assert!(window.draw().contains("$ ssh alice@workbox"), "the form is still filled in");
    window.type_text("\r");
    recorded::take();
    window.step(SetupStep::Ready);
    window.step(SetupStep::Saved {
        id: ID.into(),
        label: "workbox".into(),
    });
    // The window still shows the old connection until it reads the list again.
    assert_eq!(window.shell.advance_machine_box(), (false, None));
    window.save("workbox", "alice@workbox");
    window.connect(&id);
    assert_eq!(window.shell.advance_machine_box(), (true, Some(id)));
    assert!(window.shell.overlay.is_none());
}

#[test]
fn a_new_name_is_saved_without_connecting() {
    let (mut window, _) = Window::with_saved(ClientEndpointStatus::Online);
    window.list();
    window.type_text("\t\t\t");
    window.type_text("\x15Local\r");
    assert!(window.draw().contains("This name is taken"));
    window.type_text("\x15\r");
    assert!(window.draw().contains("Give it a name"));
    window.type_text("big box\r");
    assert_eq!(recorded::take(), [format!("rename {ID} --label=big box")]);
    let view = window.changed(Ok(()));
    assert!(view.contains("Connect to remote") && view.contains("big box"), "{view}");

    // Enter on an unchanged form only goes back.
    window.type_text("\t\r");
    assert!(window.draw().contains("Connect to remote"));
    assert!(recorded::take().is_empty());
}

/// Presses the right button on the name of `id` in the sidebar.
fn right_click_machine(window: &mut Window, id: &ClientEndpointId) {
    window.draw();
    let hits = &window.shell.hits.machines;
    let rect = hits.iter().find(|hit| &hit.endpoint_id == id).expect("a name in the sidebar").rect;
    window.shell.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: rect.right() - 3,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    })]);
}

#[test]
fn a_right_click_renames_a_machine_but_not_this_computer() {
    for status in [ClientEndpointStatus::Online, ClientEndpointStatus::Disabled] {
        let (mut window, id) = Window::with_saved(status);
        right_click_machine(&mut window, &ClientEndpointId::Local);
        assert!(window.shell.overlay.is_none(), "Local keeps its name");

        right_click_machine(&mut window, &id);
        assert!(window.draw().contains("Rename machine"));
        window.type_text("\r");
        let view = window.draw();
        assert!(view.contains("Edit workbox") && view.contains("close"), "{view}");
        // The name is ready to be typed over.
        window.type_text("\x15Local\r");
        assert!(window.draw().contains("This name is taken"));
        window.type_text("\x15big box\r");
        assert_eq!(recorded::take(), [format!("rename {ID} --label=big box")]);
        let view = window.changed(Ok(()));
        assert!(window.shell.overlay.is_none() && view.contains(" big "), "{view}");
        assert_eq!(window.shell.endpoint_label(&id), "big box");

        // Without a change, or with Esc, it only closes.
        for key in ["\r", "\x1b"] {
            right_click_machine(&mut window, &id);
            window.type_text("\r");
            window.type_text(key);
            assert!(window.shell.overlay.is_none());
        }
        assert!(recorded::take().is_empty());

        right_click_machine(&mut window, &id);
        window.shell.set_endpoint_catalog(&[]);
        window.type_text("\r");
        assert!(window.shell.overlay.is_none(), "it was removed in another window");
    }
}

#[test]
fn the_palette_renames_the_machine_on_screen_or_asks_which() {
    let mut window = Window::new();
    let disabled = |window: &mut Window| {
        window.search("rename machine");
        let Some(ClientShellOverlay::CommandPalette(palette)) = &window.shell.overlay else {
            panic!("no palette");
        };
        let rows = window.shell.palette_rows(palette);
        rows.iter().find(|row| row.label == "Rename machine").expect("the command").disabled
    };
    assert_eq!(disabled(&mut window), Some("no saved machine"));

    // The only one, also while this computer is on screen.
    let (mut window, first) = Window::with_saved(ClientEndpointStatus::Online);
    assert_eq!(disabled(&mut window), None);
    window.type_text("\r");
    assert!(window.draw().contains("Edit workbox"));
    window.type_text("\x1b");
    assert!(window.shell.overlay.is_none());

    let saved = |id: &str, label: &str| SavedSshEndpoint {
        id: ProfileId::parse(id).unwrap(),
        label: label.into(),
        target: format!("you@{label}"),
        session: "default".into(),
        enabled: true,
    };
    let other = "11111111111111111111111111111111";
    window.shell.set_endpoint_catalog(&[saved(ID, "workbox"), saved(other, "gpu")]);
    window.search("rename machine");
    window.type_text("\r");
    let view = window.draw();
    assert!(view.contains("Rename machine") && view.contains("you@gpu"), "{view}");
    assert!(!view.contains("Add new") && !view.contains("devbox") && !view.contains("remove"), "{view}");
    window.type_text("gpu\r");
    assert!(window.draw().contains("Edit gpu"));
    window.type_text("\x15fast\r");
    assert_eq!(recorded::take(), [format!("rename {other} --label=fast")]);
    window.changed(Ok(()));
    assert!(window.shell.overlay.is_none());

    // The list only picks one: the keys of the full list do nothing here.
    window.search("rename machine");
    window.type_text("\r");
    window.type_text("\x14");
    window.type_text("\x04");
    let view = window.draw();
    assert!(view.contains("Rename machine") && !view.contains("Remove"), "{view}");
    assert!(recorded::take().is_empty());
    window.type_text("\x1b");
    window.type_text("\x1b");

    // The machine on screen, without asking.
    window.connect(&first);
    assert!(window.shell.activate_endpoint_projection(&first));
    window.shell.set_pane_surface(surface());
    window.search("rename machine");
    window.type_text("\r");
    assert!(window.draw().contains("Edit workbox"));
}

#[test]
fn port_22_can_replace_the_port_from_the_ssh_settings() {
    let (mut window, _) = Window::with_saved(ClientEndpointStatus::Online);
    window.list();
    window.type_text("\t\t22\r");
    assert_eq!(
        recorded::take(),
        [format!("start edit {ID} --target ssh://you@workbox:22")]
    );
}

#[test]
fn a_long_name_leaves_the_address_readable() {
    let (mut window, _) = Window::with_saved(ClientEndpointStatus::Online);
    window.save("production-ml-training-cluster-us-west-2", "me@gpu");
    let view = window.list();
    assert!(view.contains("production-ml-training-clus…  me@gpu"), "{view}");
}

#[test]
fn the_same_address_is_not_saved_twice() {
    let (mut window, _) = Window::with_saved(ClientEndpointStatus::Online);
    window.list();
    window.type_text("root@workbox\t");
    window.type_text("\x15you\r");
    assert!(window.draw().contains("Already in your list"));
    assert!(recorded::take().is_empty());
}

#[test]
fn escape_goes_back_one_level_at_a_time() {
    let (mut window, _) = Window::with_saved(ClientEndpointStatus::Online);
    window.list();
    window.type_text("work\t");
    assert!(window.draw().contains("Edit workbox"));
    window.type_text("\x1b");
    let view = window.draw();
    assert!(view.contains("Connect to remote") && view.contains("› work"), "{view}");
    window.type_text("\x1b");
    assert!(window.draw().contains("search, or type"));
    window.type_text("\x1b");
    assert!(window.draw().contains("Command palette"));
    window.type_text("\x1b");
    assert!(window.shell.overlay.is_none());
}

#[test]
fn enter_does_what_the_state_of_a_machine_needs() {
    let (mut window, id) = Window::with_saved(ClientEndpointStatus::Online);
    assert!(window.list().contains("go there"));
    let out = window.type_text("\r");
    assert_eq!(window.shell.mode, ClientShellMode::Terminal, "typing goes there");
    assert!(matches!(
        out.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint { endpoint_id, .. }] if endpoint_id == &id
    ));
    assert!(window.shell.overlay.is_none());

    let (mut window, id) = Window::with_saved(ClientEndpointStatus::Connecting);
    assert!(window.list().contains("connecting"));
    window.type_text("\r");
    assert_eq!(recorded::take(), [format!("start reconnect {ID}")]);
    window.step(SetupStep::Saved {
        id: ID.into(),
        label: "workbox".into(),
    });
    window.connect(&id);
    assert_eq!(window.shell.advance_machine_box(), (true, Some(id)));

    let (mut window, id) = Window::with_saved(ClientEndpointStatus::Disabled);
    assert!(window.list().contains("turn on"));
    window.type_text("\r");
    assert_eq!(recorded::take(), [format!("enable {ID}")]);
    window.changed(Ok(()));
    assert_eq!(window.shell.advance_machine_box(), (false, None));
    window.connect(&id);
    assert_eq!(window.shell.advance_machine_box(), (true, Some(id)));
}

/// Chooses a line of the palette, which `prefix+p` opens.
fn choose(window: &mut Window, line: &str) -> String {
    window.search(line);
    window.type_text("\r");
    window.draw()
}

/// Answers a question, once it can be read.
fn yes(window: &mut Window) -> String {
    window.settle();
    window.type_text("\r");
    window.draw()
}

#[test]
fn the_palette_adds_disconnects_and_removes_a_machine() {
    let view = choose(&mut Window::new(), "add machine");
    assert!(view.contains("Add new remote machine"), "{view}");

    let (mut window, _) = Window::with_saved(ClientEndpointStatus::Online);
    choose(&mut window, "disconnect machine");
    assert_eq!(recorded::take(), [format!("disable {ID}")]);

    let (mut window, _) = Window::with_saved(ClientEndpointStatus::Online);
    let view = choose(&mut window, "remove machine");
    assert!(view.contains("Remove workbox?"), "{view}");
    assert!(recorded::take().is_empty(), "it asks first");
    window.settle();
    window.type_text("\r");
    assert_eq!(recorded::take(), [format!("remove {ID}")]);
    window.changed(Ok(()));
    assert!(
        window.shell.overlay.is_none(),
        "it was opened for this one thing"
    );
}

#[test]
fn the_palette_updates_core_here_and_on_a_machine() {
    // Without a machine there is only this computer.
    let mut window = Window::new();
    let view = choose(&mut window, "update apollo-core");
    assert!(view.contains("Update apollo-core on Local?"), "{view}");
    assert!(view.contains("Programs go on; connections drop for a moment."), "{view}");
    assert!(recorded::take().is_empty(), "it asks first");
    let view = yes(&mut window);
    assert_eq!(recorded::take(), ["update local"]);
    assert!(view.contains("Updating apollo-core"), "{view}");
    let view = window.changed(Ok(()));
    assert!(window.shell.overlay.is_none());
    assert!(view.contains("apollo-core updated on Local"), "{view}");

    let (mut window, _) = Window::with_saved(ClientEndpointStatus::Online);
    let view = choose(&mut window, "update apollo-core");
    assert!(
        view.contains("this computer") && view.contains("workbox"),
        "{view}"
    );
    assert!(view.contains("↵ update") && !view.contains("^R"), "{view}");
    assert!(recorded::take().is_empty(), "it asks which");
    window.type_text("workbox\r");
    yes(&mut window);
    assert_eq!(recorded::take(), [format!("update {ID}")]);
    let view = window.changed(Err("no space left".into()));
    assert!(
        view.contains("Could not update workbox") && view.contains("no space left"),
        "{view}"
    );
}

#[test]
fn core_on_a_machine_is_updated_in_the_list() {
    let (mut window, id) = Window::with_saved(ClientEndpointStatus::Online);
    assert!(window.list().contains("^R update"));
    window.type_text("\x12");
    yes(&mut window);
    assert_eq!(recorded::take(), [format!("update {ID}")]);
    let view = window.changed(Ok(()));
    assert!(
        view.contains("Connect to remote"),
        "back in the list: {view}"
    );

    window
        .shell
        .set_endpoint_status(&id, ClientEndpointStatus::Disabled);
    assert!(!window.draw().contains("^R"), "it is off");
    window.type_text("\x12");
    assert!(recorded::take().is_empty());

    // It goes on without the box.
    window
        .shell
        .set_endpoint_status(&id, ClientEndpointStatus::Online);
    window.type_text("\x12");
    yes(&mut window);
    assert_eq!(recorded::take(), [format!("update {ID}")]);
    let update = window.shell.next_machine_box;
    window.type_text("\x1b");
    assert!(window.shell.overlay.is_none());
    assert!(recorded::take().is_empty(), "it was not stopped");
    let failed = MachineEvent::Changed(update, Err("no space left".into()));
    assert!(window.shell.receive_machine_event(failed));
    let view = window.draw();
    assert!(
        view.contains("not updated on workbox") && view.contains("no space left"),
        "{view}"
    );
}

#[test]
fn a_machine_is_turned_off_and_on_in_the_list() {
    let (mut window, id) = Window::with_saved(ClientEndpointStatus::Online);
    assert!(window.list().contains("^T turn off"));
    window.type_text("\x14");
    assert_eq!(recorded::take(), [format!("disable {ID}")]);
    let view = window.changed(Ok(()));
    assert!(view.contains("Turning it off"), "{view}");
    assert_eq!(window.shell.advance_machine_box(), (false, None));
    window
        .shell
        .set_endpoint_status(&id, ClientEndpointStatus::Disabled);
    assert_eq!(window.shell.advance_machine_box(), (true, None));
    let view = window.draw();
    assert!(view.contains("off") && view.contains("↵ turn on"), "{view}");
    assert!(!view.contains("^T"), "it is off already: {view}");
    window.type_text("\x14");
    assert!(recorded::take().is_empty());

    // The list may be read before the command reports its end.
    window.shell.set_endpoint_status(&id, ClientEndpointStatus::Online);
    window.type_text("\x14");
    let late = window.shell.next_machine_box;
    window.shell.set_endpoint_catalog(&[]);
    assert_eq!(window.shell.advance_machine_box(), (true, None), "removed meanwhile");
    window.draw();
    window.type_text("\r");
    let late = MachineEvent::Changed(late, Ok(()));
    assert!(!window.shell.receive_machine_event(late));
    assert!(window.draw().contains("Host"), "the form stays");
    recorded::take();

    let (mut window, _) = Window::with_saved(ClientEndpointStatus::Online);
    window.list();
    window.type_text("\x14");
    let view = window.changed(Err("the list is locked".into()));
    assert!(view.contains("Could not change workbox") && view.contains("locked"), "{view}");
}

#[test]
fn the_box_stays_visible_without_any_machine_on_screen() {
    let (mut window, id) = Window::with_saved(ClientEndpointStatus::Online);
    window.list();
    window
        .shell
        .set_endpoint_status(&ClientEndpointId::Local, ClientEndpointStatus::Reconnecting);
    window.shell.select_unavailable_local();
    let compose = |window: &mut Window| {
        let frame = window.shell.compose(106, 30).unwrap();
        frame_rows(&frame).join("\n")
    };
    let view = compose(&mut window);
    assert!(view.contains("Connect to remote") && view.contains("you@workbox"), "{view}");
    assert!(!window.shell.hits.machine_box.is_empty(), "and the mouse works");
    let out = window.shell.handle_input_bytes(b"\r");
    assert!(matches!(
        out.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint { endpoint_id, .. }] if endpoint_id == &id
    ));
    window.shell.open_machine_box("");
    window.shell.handle_input_bytes(b"\x1b");
    assert!(window.shell.overlay.is_none(), "there is no palette to go back to");

    // The same after a disconnect and a new window size.
    let (mut window, _) = Window::with_saved(ClientEndpointStatus::Online);
    window.list();
    window.shell.invalidate_pane_surface();
    assert!(window.shell.snapshot.is_some());
    assert!(compose(&mut window).contains("Connect to remote"));
    window.shell.handle_input_bytes(b"\x1b");
    assert!(window.shell.overlay.is_none(), "the palette would be invisible");
}

#[test]
fn the_mouse_selects_a_row_and_presses_the_keys() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let (mut window, _) = Window::with_saved(ClientEndpointStatus::Online);
    window.list();
    let click = |window: &mut Window, text: &str| {
        let view = window.draw();
        let (row, line) = view
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains(text))
            .unwrap_or_else(|| panic!("no {text}: {view}"));
        let column = line[..line.find(text).unwrap()].chars().count();
        let mut out = ClientShellInput::default();
        let mouse = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: column as u16,
            row: row as u16,
            modifiers: crossterm::event::KeyModifiers::NONE,
        };
        window.shell.handle_mouse(mouse, &mut out);
        window.draw()
    };
    let view = click(&mut window, "gpu.lab");
    assert!(view.contains("set up"), "the keys follow the row: {view}");
    let view = click(&mut window, "gpu.lab");
    assert!(view.contains("$ ssh gpu.lab"), "{view}");
    let view = click(&mut window, "esc back");
    assert!(view.contains("1 saved"), "{view}");
    click(&mut window, "you@workbox");
    let view = click(&mut window, "^D remove");
    assert!(view.contains("Remove workbox?"), "{view}");
}

#[test]
fn a_whole_setup_needs_only_the_keyboard() {
    let mut window = Window::new();
    window.add("you@devbox");
    assert_eq!(recorded::take(), ["start add you@devbox"]);
    let view = window.draw();
    assert!(view.contains("Connecting to you@devbox") && view.contains("Sign in as you…"), "{view}");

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

    let command = "curl -fsSL https://core/install.sh | sh\ncurl -fsSL https://example/install.sh | sh";
    let view = window.step(SetupStep::Missing {
        command: command.into(),
    });
    for command in command.lines() {
        assert!(view.contains(command), "{view}");
    }
    assert!(recorded::take().is_empty(), "nothing is installed without a yes");
    let copied = window.type_text("c");
    assert!(matches!(
        copied.actions.as_slice(),
        [ClientShellAction::ClipboardWrite(bytes)] if bytes == command.as_bytes()
    ));
    window.type_text("\r");
    let view = window.step(SetupStep::Checking);
    assert!(view.contains("› Install Apollo…"), "still part of the installation: {view}");
    let view = window.step(SetupStep::Starting);
    for line in ["✓ Trust this machine", "✓ Sign in as you", "✓ Install Apollo", "› Start Apollo…"] {
        assert!(view.contains(line), "{line}: {view}");
    }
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
        window.add("you@devbox");
        window.step(step.clone());
        recorded::take();
        let id = window.shell.next_machine_box;
        window.type_text("abc\x1b");
        assert!(window.draw().contains("connect to you@devbox"), "{step:?}: back to the list");
        assert_eq!(recorded::take(), ["closed"], "{step:?}");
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
        window.add("you@devbox");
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
    window.add("you@devbox");
    window.ask(QuestionKind::Secret, "Password:", false);
    recorded::take();
    window.type_text("\r");
    assert!(recorded::take().is_empty());
}

#[test]
fn a_restarted_server_or_a_popup_does_not_send_a_password_to_a_pane() {
    for popup in [false, true] {
        let mut window = Window::new();
        window.add("you@devbox");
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
    window.add("you@devbx");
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
    window.type_text("\t");
    let view = window.draw();
    assert!(view.contains("$ ssh you@devbx"), "{view}");
}

#[test]
fn a_machine_can_be_signed_in_to_again_and_removed() {
    let (mut window, id) = Window::with_saved(ClientEndpointStatus::Attention);
    window
        .shell
        .set_machine_diagnostic(&id, "you@workbox: Permission denied (publickey).".into());
    assert!(window.list().contains("sign in"));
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

    window.list();
    window.type_text("\x04");
    let view = window.draw();
    assert!(view.contains("Remove workbox?") && view.contains("keep running"), "{view}");
    window.type_text("\x1b");
    window.type_text("\x04");
    window.type_text("\r");
    assert!(recorded::take().is_empty(), "Enter was meant for the list");
    window.settle();
    window.type_text("\r");
    assert_eq!(recorded::take(), [format!("remove {ID}")]);
    let view = window.changed(Ok(()));
    assert!(view.contains("Connect to remote") && !view.contains("you@workbox"), "{view}");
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
    window.shell.handle_input_bytes(b"\x15remote");
    draw(&mut window);
    window.shell.handle_input_bytes(b"\r");
    draw(&mut window);
    window.shell.handle_input_bytes(b"\r");
    assert_eq!(recorded::take(), [format!("start reconnect {ID}")]);
}

#[test]
fn remote_windows_say_why_machines_cannot_be_added() {
    let mut window = Window::new();
    window.shell.machine_events = None;
    window.search("connect to remote");
    let view = window.draw();
    assert!(view.contains("without --remote"), "{view}");
    window.type_text("\r");
    assert!(recorded::take().is_empty());
}

/// Draws the window with and without its box: only the box may differ, and its
/// frame stays whole.
fn assert_inside_the_frame(window: &mut Window, size: (u16, u16), name: &str) {
    // The tab bar's own hint changes under any prompt in control mode.
    window.shell.mode = ClientShellMode::Terminal;
    let before = {
        let overlay = window.shell.overlay.take();
        let frame = window.shell.compose(size.0, size.1).unwrap();
        window.shell.overlay = overlay;
        frame.to_ratatui_buffer().unwrap()
    };
    let frame = window.shell.compose(size.0, size.1).unwrap();
    let after = frame.to_ratatui_buffer().unwrap();
    let cells = || (0..size.1).flat_map(|y| (0..size.0).map(move |x| (x, y)));
    let corner = |symbol| {
        cells()
            .filter(|&at| after[at].symbol() == symbol && before[at].symbol() != symbol)
            .collect::<Vec<_>>()
    };
    let (top, bottom) = (corner("\u{250c}")[0], *corner("\u{2518}").last().unwrap());
    let inside = |(x, y): (u16, u16)| {
        (top.0..=bottom.0).contains(&x) && (top.1..=bottom.1).contains(&y)
    };
    for at in cells().filter(|&at| before[at].symbol() != after[at].symbol()) {
        assert!(inside(at), "{size:?} {name}: {at:?} is outside {top:?}..{bottom:?}");
    }
    for y in top.1 + 1..bottom.1 {
        for x in [top.0, bottom.0] {
            assert_eq!(after[(x, y)].symbol(), "\u{2502}", "{size:?} {name}");
        }
    }
    for x in top.0 + 1..bottom.0 {
        for y in [top.1, bottom.1] {
            assert_eq!(after[(x, y)].symbol(), "\u{2500}", "{size:?} {name}");
        }
    }
    let hits = &window.shell.hits.machine_box;
    assert!(!hits.is_empty(), "{size:?} {name}: Escape is always there");
    for (rect, hit) in hits {
        assert!(rect.is_empty() || inside((rect.x, rect.y)), "{hit:?}");
        assert!(rect.right() <= bottom.0 && rect.bottom() <= bottom.1, "{hit:?}");
    }
    if let Some(cursor) = &frame.cursor {
        assert!(!cursor.visible || inside((cursor.x, cursor.y)), "{size:?} {name}");
    }
}

const SIZES: [(u16, u16); 5] = [(106, 30), (80, 24), (50, 14), (30, 10), (20, 8)];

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
    for size in SIZES {
        for (index, step) in steps.iter().enumerate() {
            let mut window = Window::new();
            window.add(&format!("you@{}", "h".repeat(200)));
            window.step(step.clone());
            if index == 2 {
                window.type_text(&"p".repeat(200));
            }
            assert_inside_the_frame(&mut window, size, &format!("step {index}"));
        }
    }
}

#[test]
fn the_list_and_the_form_fit_every_window() {
    let long = "w\u{754c}de".repeat(20);
    for size in SIZES {
        let (mut window, _) = Window::with_saved(ClientEndpointStatus::Online);
        window.save(&long, &format!("{}@{}", "u".repeat(60), "h".repeat(90)));
        let hosts = (0..60).map(|n| format!("host{n}.{}", "x".repeat(80)));
        window
            .shell
            .receive_machine_event(MachineEvent::Hosts(hosts.collect()));
        window.list();
        assert_inside_the_frame(&mut window, size, "list");
        window.type_text("\t");
        for field in 0..4 {
            assert_inside_the_frame(&mut window, size, &format!("edit, field {field}"));
            window.type_text("\t");
        }
        window.type_text("\x1b");
        window.type_text("\x04");
        assert_inside_the_frame(&mut window, size, "remove");
        window.type_text("\x1b");
        for _ in 0..70 {
            window.type_text("\x1b[B");
        }
        assert_inside_the_frame(&mut window, size, "the end of the list");
        let frame = window.shell.compose(size.0, size.1).unwrap();
        assert!(frame_rows(&frame).join("\n").contains("host59"), "{size:?}: scrolled");
        window.type_text(&"q".repeat(200));
        assert_inside_the_frame(&mut window, size, "a long search");
        window.type_text("\x15ssh -J jump you@new");
        assert_inside_the_frame(&mut window, size, "a refused address");
    }
}

#[test]
fn the_name_for_a_new_workspace_there_does_not_come_from_this_computer() {
    let (mut window, id) = Window::with_saved(ClientEndpointStatus::Online);
    // A folder in a repository of this computer, whose name would be suggested here.
    let here = format!("{}/src", env!("CARGO_MANIFEST_DIR"));
    let suggests = |window: &mut Window, cwd: &str| {
        let mut snapshot = snapshot();
        snapshot.workspaces[0].new_workspace_cwd = cwd.into();
        window.shell.set_snapshot(Box::new(snapshot));
        window.shell.open_new_workspace_overlay();
        let Some(ClientShellOverlay::Rename(rename)) = window.shell.overlay.take() else {
            panic!("no question for a name");
        };
        rename.input.as_str().to_owned()
    };
    assert_ne!(suggests(&mut window, &here), "src");
    let events = window.shell.machine_events.take();
    assert_eq!(suggests(&mut window, &here), "src", "a window of --remote");
    window.shell.machine_events = events;
    window.shell.active_endpoint_id = id;
    for (cwd, name) in [
        (here.as_str(), "src"),
        (r"C:\work\api", "api"),
        ("/srv/web api/", "web api"),
        ("/", "/"),
    ] {
        assert_eq!(suggests(&mut window, cwd), name);
    }
}

#[test]
fn remote_windows_cannot_rename_a_machine() {
    let (mut window, id) = Window::with_saved(ClientEndpointStatus::Online);
    window.shell.machine_events = None;
    right_click_machine(&mut window, &id);
    assert!(window.shell.overlay.is_none());
    window.search("rename machine");
    let Some(ClientShellOverlay::CommandPalette(palette)) = &window.shell.overlay else {
        panic!("no palette");
    };
    let rows = window.shell.palette_rows(palette);
    let row = rows.iter().find(|row| row.label == "Rename machine").unwrap();
    assert_eq!(row.disabled, Some("run apollo without --remote"));
    window.type_text("\r");
    assert!(matches!(window.shell.overlay, Some(ClientShellOverlay::CommandPalette(_))));
}
