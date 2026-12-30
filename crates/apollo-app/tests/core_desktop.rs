//! What a window asks of the desktop it runs on. In a test, stand-ins answer.
#![cfg(unix)]

#[path = "support/world.rs"]
mod world;
use world::{own_folders, wait_until, Window, World};

fn asked(start: &str) -> bool {
    own_folders::asked_of_the_desktop()
        .iter()
        .any(|line| line.starts_with(start))
}

#[test]
fn a_notification_a_sound_and_a_link_go_to_the_desktop() {
    let Some(world) = World::new("desk") else {
        return;
    };
    world.configure(
        "onboarding = false\n[ui.toast]\ndelivery = \"system\"\n[ui.sound]\nenabled = true\n",
    );
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    world.json(&[
        "notification",
        "show",
        "Tea is ready",
        "--body",
        "in the kitchen",
        "--sound",
        "done",
    ]);
    let (notify, sound, open) = if cfg!(target_os = "macos") {
        ("terminal-notifier -title Tea is ready", "afplay ", "open ")
    } else {
        (
            "notify-send --app-name Apollo -- Tea is ready",
            "paplay ",
            "xdg-open ",
        )
    };
    wait_until("the notification", || asked(notify));
    wait_until("its sound", || asked(sound));

    window.types("printf '\\n\\nhttps://example.invalid/page\\n'\r");
    window.wait_for("\nhttps://example.invalid/page");
    let screen = window.screen();
    let row = screen
        .lines()
        .position(|line| line.starts_with("https://example.invalid/page"))
        .unwrap_or_else(|| panic!("{screen}"))
        + 1;
    // A click with ctrl.
    for end in ["M", "m"] {
        window.types(&format!("\x1b[<16;5;{row}{end}"));
    }
    let link = format!("{open}https://example.invalid/page");
    wait_until("the browser", || asked(&link));
}

#[test]
#[cfg(target_os = "macos")]
fn core_starts_outside_the_launchd_of_a_person() {
    let Some(world) = World::new("launchd") else {
        return;
    };
    world.create_workspace();
    let session = &world.core(&["server", "ls"])["sessions"][0];
    let pid = session["pid"].as_u64().unwrap().to_string();
    let output = std::process::Command::new("ps")
        .args(["-o", "command=", "-p", &pid])
        .output()
        .unwrap();
    let command = String::from_utf8(output.stdout).unwrap();
    assert!(
        command.contains("apollo-core") && !command.contains("launchd"),
        "{command}"
    );
}
