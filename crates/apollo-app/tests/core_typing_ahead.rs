//! What a person types while a new tab, split or workspace is still on its way, on a line that takes
//! time. It is for the new pane, in order, and never for the program that was in front before.
#![cfg(unix)]

use std::time::Duration;

#[path = "support/slow_line.rs"]
mod slow_line;
#[path = "support/world.rs"]
mod world;

use slow_line::slow_line;
use world::{wait_until, Window, World};

/// The keys of these tests need no prefix, so what follows them is typed at once.
const KEYS: &str =
    "onboarding = false\n[keys]\nnew_tab = \"ctrl+t\"\nsplit_vertical = \"ctrl+g\"\n\
                    new_workspace = \"ctrl+n\"\nclose_pane = \"ctrl+x\"\n";

/// A window whose first pane notes all that it gets.
fn desk(name: &str) -> Option<(World, Window)> {
    let mut world = World::new(name)?;
    slow_line(&mut world, Duration::from_millis(100));
    world.configure(KEYS);
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    window.types("cat >old\r");
    wait_until("the old program runs", || {
        world.root.join("h/old").exists() || world.root.join("old").exists()
    });
    Some((world, window))
}

fn file(world: &World, name: &str) -> String {
    let texts =
        ["h", "."].map(|folder| std::fs::read_to_string(world.root.join(folder).join(name)));
    texts.into_iter().flatten().collect()
}

#[test]
fn what_is_typed_right_after_an_opening_key_goes_to_the_new_pane() {
    for (name, key) in [
        ("ahead-tab", "\x14"),
        ("ahead-split", "\x07"),
        // It asks for the name first. That dialog keeps its own keys.
        ("ahead-space", "\x0ework\r"),
    ] {
        let Some((world, window)) = desk(name) else {
            return;
        };
        window.types(key);
        window.types("echo it-works >new\r");
        wait_until("the new shell runs it", || {
            file(&world, "new") == "it-works\n"
        });
        // The old one gets nothing, not even an Enter.
        window.types("echo more >>new\r");
        wait_until("the next line too", || {
            file(&world, "new") == "it-works\nmore\n"
        });
        assert_eq!(file(&world, "old"), "", "{name}");
    }
}

#[test]
fn opening_typing_and_closing_act_in_the_order_they_were_pressed() {
    let Some((world, window)) = desk("ahead-order") else {
        return;
    };
    let count = |what: &str| {
        let list = world.json(&[what, "list"]);
        list["result"][format!("{what}s")].as_array().unwrap().len()
    };
    // All at once, as a line that hangs for a moment brings it.
    window.types("\x14echo one >new; sleep 0.2\r\x07echo two >>new\r");
    wait_until("both new shells run theirs", || {
        file(&world, "new") == "one\ntwo\n"
    });
    assert_eq!((count("tab"), count("pane")), (2, 3));
    // The key that closes a pane waits for the pane it is for.
    window.types("\x14\x18");
    wait_until("a third tab came and went", || {
        count("pane") == 3 && count("tab") == 2
    });
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!((count("tab"), count("pane")), (2, 3));
    assert_eq!(file(&world, "old"), "");
}

#[test]
fn who_clicks_elsewhere_meanwhile_ends_no_old_line_there_and_types_the_next_one_whole() {
    let Some((world, window)) = desk("ahead-else") else {
        return;
    };
    // A second pane at the right, whose shell is ready.
    window.types("\x07echo rea''dy\r");
    window.wait_for("ready");
    let click = |column: u16| window.types(&format!("\x1b[<0;{column};9M\x1b[<0;{column};9m"));
    window.types("\x14echo half");
    // On the old program at the left.
    click(10);
    // Without a pause this is still the line that nobody got.
    window.types(" of it\r");
    window.wait_for("Your keys were not sent");
    std::thread::sleep(Duration::from_millis(1100));
    window.types("for the old one\r");
    wait_until("it arrives whole", || !file(&world, "old").is_empty());
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(file(&world, "old"), "for the old one\n");
    let tabs = world.json(&["tab", "list"]);
    assert_eq!(
        tabs["result"]["tabs"].as_array().unwrap().len(),
        2,
        "{tabs}"
    );
    assert!(!window.screen().contains("half"), "{}", window.screen());
}
