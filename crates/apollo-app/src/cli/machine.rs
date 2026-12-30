mod sessions;

use std::io::IsTerminal as _;
use std::sync::Arc;

use serde::Serialize;

use crate::client::endpoint::{EndpointCatalog, ProfileId};
use crate::core::machines::{self, Machine, New};
use crate::core::Core;

const HELP: &str = "Usage:
  apollo machine list [--json]
  apollo machine status [<label-or-id>] [--json]
  apollo machine reconnect <label-or-id> [--progress json]
  apollo machine add <ssh-target> [--label <label>] [--remote-session <name>] [--progress json]
  apollo machine edit <label-or-id> [--target <ssh-target>] [--label <label>] [--progress json]
  apollo machine rename <label-or-id> --label <label>
  apollo machine remove <label-or-id>
  apollo machine enable <label-or-id>
  apollo machine disable <label-or-id>
  apollo machine update <label-or-id|local>

Only apollo-core is needed on the other machine. Add asks before it copies apollo-core there.
Edit connects to a new target, for example with another username. Until that works,
the machine stays as it is. A new label alone needs no connection.
With --progress json, a program can guide the setup: Apollo prints one JSON object per
step and reads the lines \"answer <text>\", \"install\" and \"save\". The command palette uses this.
apollo-core is installed on the other machine only after \"install\".
Changes apply automatically to open local Apollo clients.
Removing, disabling or updating a machine leaves what runs there running.
Update brings a machine to the apollo-core of this computer; local gets the newest release here.
apollo-core keeps the list, and the Apollo app shows the same one.
SSH credentials and key material remain owned by OpenSSH.";

#[derive(Serialize)]
struct MachineListRow<'a> {
    id: &'a str,
    label: &'a str,
    target: &'a str,
    session: &'a str,
    enabled: bool,
    selected: bool,
}

pub(super) fn run_machine_command(args: &[String]) -> std::io::Result<i32> {
    match args.first().map(String::as_str) {
        Some("list") => list(&args[1..]),
        Some("status") => status(&args[1..]),
        Some("reconnect") => reconnect(&args[1..]),
        Some("add") => add(&args[1..]),
        Some("edit") => edit(&args[1..]),
        Some("rename") => rename(&args[1..]),
        Some("remove") => remove(&args[1..]),
        Some("enable") => set_enabled(&args[1..], true),
        Some("disable") => set_enabled(&args[1..], false),
        Some("update") => update(&args[1..]),
        Some("help" | "--help" | "-h") => {
            println!("{HELP}");
            Ok(0)
        }
        _ => {
            eprintln!("{HELP}");
            Ok(2)
        }
    }
}

fn list(args: &[String]) -> std::io::Result<i32> {
    let json = match args {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => {
            eprintln!("usage: apollo machine list [--json]");
            return Ok(2);
        }
    };
    let (_, catalog) = load_catalog()?;
    let rows = catalog
        .ssh
        .iter()
        .map(|profile| MachineListRow {
            id: profile.id.as_str(),
            label: &profile.label,
            target: &profile.target,
            session: &profile.session,
            enabled: profile.enabled,
            selected: catalog.selected_profile.as_ref() == Some(&profile.id),
        })
        .collect::<Vec<_>>();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).map_err(std::io::Error::other)?
        );
        return Ok(0);
    }
    if rows.is_empty() {
        println!("No saved SSH machines.");
        return Ok(0);
    }
    for row in rows {
        let state = if row.enabled { "enabled" } else { "disabled" };
        println!(
            "{}\t{}\t{}\t{}\t{}",
            row.id, row.label, row.target, row.session, state
        );
    }
    Ok(0)
}

#[derive(Serialize)]
struct MachineStatusRow<'a> {
    id: &'a str,
    label: &'a str,
    status: &'static str,
    error: Option<String>,
}

fn status(args: &[String]) -> std::io::Result<i32> {
    let mut json = false;
    let mut selector = None;
    for arg in args {
        if arg == "--json" && !json {
            json = true;
        } else if !arg.starts_with('-') && selector.is_none() {
            selector = Some(arg.as_str());
        } else {
            eprintln!("usage: apollo machine status [<label-or-id>] [--json]");
            return Ok(2);
        }
    }
    let (core, catalog) = load_catalog()?;
    let profiles = match selector {
        Some(selector) => match super::target::resolve_machine(&catalog.ssh, selector) {
            Ok(profile) => vec![profile],
            Err(error) => {
                eprintln!("{error}");
                return Ok(2);
            }
        },
        None => catalog.ssh.iter().collect(),
    };
    let rows = profiles
        .into_iter()
        .map(|profile| {
            let (status, error) = if !profile.enabled {
                ("disabled", None)
            } else {
                let machine = machines::turn(&core, &profile.label, true);
                match machine.map(|machine| machine.trouble()) {
                    Ok(None) => ("reachable", None),
                    Ok(Some(error)) if error.kind == "needs_login" => {
                        ("auth required", Some(error.message))
                    }
                    Ok(Some(error)) | Err(error) => ("error", Some(error.message)),
                }
            };
            MachineStatusRow {
                id: profile.id.as_str(),
                label: &profile.label,
                status,
                error,
            }
        })
        .collect::<Vec<_>>();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).map_err(std::io::Error::other)?
        );
    } else {
        for row in &rows {
            println!("{}\t{}\t{}", row.id, row.label, row.status);
            if let Some(error) = &row.error {
                println!("  {}", error.escape_debug());
            }
        }
        if rows.is_empty() {
            println!("No saved SSH machines.");
        }
    }
    Ok(i32::from(rows.iter().any(|row| row.error.is_some())))
}

fn reconnect(args: &[String]) -> std::io::Result<i32> {
    use std::io::IsTerminal;
    let (args, guided) = match take_progress(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("{error}");
            return Ok(2);
        }
    };
    let [selector] = args.as_slice() else {
        eprintln!("usage: apollo machine reconnect <label-or-id> [--progress json]");
        return Ok(2);
    };
    let (core, catalog) = load_catalog()?;
    let profile = match super::target::resolve_machine(&catalog.ssh, selector) {
        Ok(profile) => profile,
        Err(error) => {
            if guided {
                crate::remote::guided_refusal(&error);
            } else {
                eprintln!("{error}");
            }
            return Ok(2);
        }
    };
    let machine = machines::find(&core, profile.id.as_str())?;
    if guided {
        return Ok(crate::remote::guided_sign_in(&machine));
    }
    if !std::io::stdin().is_terminal() {
        eprintln!("reconnect requires an interactive terminal; use apollo machine status for noninteractive checks");
        return Ok(2);
    }
    if !crate::remote::machine_in_this_terminal(&["login", &machine.name])? {
        return Ok(1);
    }
    println!("Machine {} is reachable.", machine.id);
    Ok(0)
}

#[derive(Debug, PartialEq, Eq)]
struct AddArgs {
    target: String,
    label: Option<String>,
    session: Option<String>,
}

fn parse_add_args(args: &[String]) -> Result<AddArgs, String> {
    let args = super::expand_equals_args(args, &["--label", "--remote-session"]);
    let mut target = None;
    let mut label = None;
    let mut session = None;
    let mut index = 0;
    while index < args.len() {
        let (name, value) = match args[index].as_str() {
            "--label" | "--remote-session" => {
                let Some(value) = args.get(index + 1) else {
                    return Err(format!("missing value for {}", args[index]));
                };
                index += 2;
                (args[index - 2].as_str(), value.clone())
            }
            positional if !positional.starts_with('-') && target.is_none() => {
                target = Some(positional.to_owned());
                index += 1;
                continue;
            }
            unknown => {
                return Err(format!("unknown machine add option: {unknown}"));
            }
        };
        match name {
            "--label" if label.is_none() => label = Some(value),
            "--remote-session" if session.is_none() => session = Some(value),
            "--remote-session" => {
                return Err("--remote-session can only be specified once".into());
            }
            "--label" => {
                return Err("--label can only be specified once".into());
            }
            _ => unreachable!("validated machine add option"),
        }
    }
    let target = target.ok_or_else(|| {
        "usage: apollo machine add <ssh-target> [--label <label>] [--remote-session <name>]"
            .to_owned()
    })?;
    Ok(AddArgs {
        target,
        label,
        session,
    })
}

/// Removes `--progress json` and reports whether it was there.
fn take_progress(args: &[String]) -> Result<(Vec<String>, bool), String> {
    let mut args = super::expand_equals_args(args, &["--progress"]);
    let Some(at) = args.iter().position(|arg| arg == "--progress") else {
        return Ok((args, false));
    };
    if args.get(at + 1).map(String::as_str) != Some("json") {
        return Err("--progress takes only the value json".into());
    }
    args.drain(at..at + 2);
    Ok((args, true))
}

fn add(args: &[String]) -> std::io::Result<i32> {
    let parsed = take_progress(args)
        .and_then(|(args, guided)| parse_add_args(&args).map(|add| (add, guided)));
    let (add, guided) = match parsed {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("{error}");
            return Ok(2);
        }
    };
    let name = add.label.as_deref().map(machines::plain);
    // Core takes an address with or without a scheme for the same.
    if let Err(error) = crate::remote::validate_remote_target(&add.target) {
        if guided {
            crate::remote::guided_refusal(&error);
        } else {
            eprintln!("error: {error}");
        }
        return Ok(2);
    }
    crate::remote::refuse_upload()?;
    if guided {
        return Ok(crate::remote::guided_add(
            &add.target,
            name.as_deref(),
            add.session.as_deref(),
        ));
    }
    let core = machines::home()?;
    let new = New {
        target: &add.target,
        name: name.as_deref(),
        session: add.session.as_deref(),
        temporary: false,
        replace: None,
    };
    let added = machines::add_here(&core, new, crate::remote::same_target);
    let machine = match added.and_then(|machine| choose_session(&core, new, machine)) {
        Ok(machine) => machine,
        Err(error) => {
            eprintln!("error: {error}");
            return Ok(1);
        }
    };
    println!("Saved SSH machine {}. It is ready.", machine.id);
    println!("Open Apollo clients connect automatically.");
    Ok(0)
}

/// Without a name for the session, the one that runs there already, if a person can choose.
fn choose_session(core: &Core, new: New<'_>, machine: Machine) -> std::io::Result<Machine> {
    let person = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    if new.session.is_some() || !person {
        return Ok(machine);
    }
    let chosen = sessions::choose(&machines::sessions(core, &machine), new.target);
    if chosen
        .as_ref()
        .is_ok_and(|session| machine.uses(Some(session)))
    {
        return Ok(machine);
    }
    // Core can't change the session of a machine.
    machines::remove(core, &machine.name)?;
    let other = New {
        name: Some(&machine.name),
        session: Some(&chosen?),
        ..new
    };
    machines::add_here(core, other, crate::remote::same_target)
}

const EDIT_USAGE: &str =
    "usage: apollo machine edit <label-or-id> [--target <ssh-target>] [--label <label>] [--progress json]";

#[derive(Debug, Default, PartialEq, Eq)]
struct EditArgs {
    selector: String,
    target: Option<String>,
    label: Option<String>,
}

fn parse_edit_args(args: &[String]) -> Result<EditArgs, String> {
    let args = super::expand_equals_args(args, &["--target", "--label"]);
    let mut parsed = EditArgs::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let slot = match arg.as_str() {
            "--target" => &mut parsed.target,
            "--label" => &mut parsed.label,
            _ if !arg.starts_with('-') && parsed.selector.is_empty() => {
                parsed.selector = arg;
                continue;
            }
            _ => return Err(format!("unknown machine edit option: {arg}")),
        };
        let value = args.next().ok_or(format!("missing value for {arg}"))?;
        if slot.replace(value).is_some() {
            return Err(format!("{arg} can only be specified once"));
        }
    }
    if parsed.selector.is_empty() || parsed.target.is_none() && parsed.label.is_none() {
        return Err(EDIT_USAGE.into());
    }
    Ok(parsed)
}

fn edit(args: &[String]) -> std::io::Result<i32> {
    let parsed = take_progress(args)
        .and_then(|(args, guided)| parse_edit_args(&args).map(|edit| (edit, guided)));
    let (edit, guided) = match parsed {
        Ok((edit, true)) if edit.target.is_none() => {
            eprintln!("--progress guides a new connection; add --target");
            return Ok(2);
        }
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("{error}");
            return Ok(2);
        }
    };
    let refuse = |error: String| {
        if guided {
            crate::remote::guided_refusal(&error);
        } else {
            eprintln!("error: {error}");
        }
        Ok(2)
    };
    let (core, catalog) = load_catalog()?;
    let profile = match super::target::find_machine(&catalog.ssh, &edit.selector) {
        Ok(profile) => profile,
        Err(error) => return refuse(error),
    };
    let machine = machines::find(&core, profile.id.as_str())?;
    let name = edit.label.as_deref().map(machines::plain);
    if name.as_deref() == Some("") {
        return refuse("the name of a machine cannot be empty".into());
    }
    let Some(target) = edit.target else {
        return change(&machine.id, "Renamed", |core, machine| {
            machines::rename(core, &machine.name, &name.unwrap_or_default())
        });
    };
    // Refuse what cannot be saved before anyone signs in.
    if let Err(error) = crate::remote::validate_remote_target(&target) {
        return refuse(error);
    }
    let taken = catalog.ssh.iter().find(|other| {
        other.id != profile.id
            && other.session == profile.session
            && crate::remote::same_target(&other.target, &target)
    });
    if let Some(other) = taken {
        return refuse(format!("this address is already saved as '{}'", other.label));
    }
    let named = catalog
        .ssh
        .iter()
        .find(|other| other.id != profile.id && Some(other.label.as_str()) == name.as_deref());
    if let Some(other) = named {
        return refuse(format!("another machine is already called '{}'", other.label));
    }
    if guided {
        return Ok(crate::remote::guided_move(&machine, &target, name.as_deref()));
    }
    let new = New {
        target: &target,
        name: name.as_deref(),
        session: machine.session.as_deref(),
        temporary: false,
        replace: Some(&machine.name),
    };
    match machines::add_here(&core, new, crate::remote::same_target) {
        Ok(machine) => {
            println!("Saved SSH machine {}. It is ready.", machine.id);
            println!("Open Apollo clients connect automatically.");
            Ok(0)
        }
        Err(error) => {
            eprintln!("error: {error}; machine was not changed");
            Ok(1)
        }
    }
}

/// Changes one machine of the list and says so.
fn change(
    id: &str,
    done: &str,
    change: impl FnOnce(&Core, &Machine) -> Result<(), crate::core::CoreError>,
) -> std::io::Result<i32> {
    let core = machines::home()?;
    let machine = match machines::find(&core, id) {
        Ok(machine) => machine,
        Err(error) if error.kind == "machine_unknown" => {
            eprintln!("machine profile {id} was not found");
            return Ok(1);
        }
        Err(error) => return Err(error.into()),
    };
    if let Err(error) = change(&core, &machine) {
        eprintln!("error: {error}");
        // The new name can't be had, or something failed.
        let is_wrong_use = matches!(error.kind.as_str(), "invalid_params" | "name_taken");
        return Ok(if is_wrong_use { 2 } else { 1 });
    }
    println!("{done} SSH machine {id}.");
    Ok(0)
}

fn rename(args: &[String]) -> std::io::Result<i32> {
    const USAGE: &str = "usage: apollo machine rename <label-or-id> --label <label>";
    let args = super::expand_equals_args(args, &["--label"]);
    let [id, flag, label] = args.as_slice() else {
        eprintln!("{USAGE}");
        return Ok(2);
    };
    if flag != "--label" {
        eprintln!("{USAGE}");
        return Ok(2);
    }
    let id = match one_machine(std::slice::from_ref(id), USAGE)? {
        Ok(id) => id,
        Err(code) => return Ok(code),
    };
    change(id.as_str(), "Renamed", |core, machine| {
        machines::rename(core, &machine.name, &machines::plain(label))
    })
}

fn remove(args: &[String]) -> std::io::Result<i32> {
    let id = match one_machine(args, "usage: apollo machine remove <label-or-id>")? {
        Ok(id) => id,
        Err(code) => return Ok(code),
    };
    change(id.as_str(), "Removed", |core, machine| {
        machines::remove(core, &machine.name)
    })
}

fn set_enabled(args: &[String], enabled: bool) -> std::io::Result<i32> {
    let action = if enabled { "enable" } else { "disable" };
    let usage = format!("usage: apollo machine {action} <label-or-id>");
    let id = match one_machine(args, &usage)? {
        Ok(id) => id,
        Err(code) => return Ok(code),
    };
    let done = if enabled { "Enabled" } else { "Disabled" };
    change(id.as_str(), done, |core, machine| {
        machines::turn(core, &machine.name, enabled).map(drop)
    })
}

/// Another machine gets the core of this computer. This computer gets the newest release.
fn update(args: &[String]) -> std::io::Result<i32> {
    if let [local] = args {
        if local == "local" {
            return Ok(match machines::update_here() {
                Ok(()) => {
                    println!("apollo-core on this computer is the newest release.");
                    0
                }
                Err(error) => {
                    eprintln!("error: {error}");
                    1
                }
            });
        }
    }
    let usage = "usage: apollo machine update <label-or-id|local>";
    let id = match one_machine(args, usage)? {
        Ok(id) => id,
        Err(code) => return Ok(code),
    };
    change(id.as_str(), "Updated", |core, machine| {
        machines::update(core, &machine.name)
    })
}

/// The machine that the only argument names, by its name or ID, or the exit code without one.
fn one_machine(args: &[String], usage: &str) -> std::io::Result<Result<ProfileId, i32>> {
    let [selector] = args else {
        eprintln!("{usage}");
        return Ok(Err(2));
    };
    let (_, catalog) = load_catalog()?;
    match super::target::find_machine(&catalog.ssh, selector) {
        Ok(profile) => Ok(Ok(profile.id.clone())),
        Err(error) => {
            eprintln!("error: {error}");
            Ok(Err(1))
        }
    }
}

fn load_catalog() -> std::io::Result<(Arc<Core>, EndpointCatalog)> {
    let core = machines::home()?;
    let catalog = EndpointCatalog::load(&core).map_err(std::io::Error::other)?;
    Ok((core, catalog))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_parser_preserves_values_across_argument_orders() {
        for (args, session) in [
            (vec!["--label", "coder", "workstation.coder"], None),
            (vec!["workstation.coder", "--label", "coder"], None),
            (
                vec![
                    "--remote-session",
                    "agents",
                    "workstation.coder",
                    "--label",
                    "coder",
                ],
                Some("agents"),
            ),
            (
                vec![
                    "--label=coder",
                    "--remote-session=agents",
                    "workstation.coder",
                ],
                Some("agents"),
            ),
        ] {
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert_eq!(
                parse_add_args(&args).unwrap(),
                AddArgs {
                    target: "workstation.coder".into(),
                    label: Some("coder".into()),
                    session: session.map(str::to_owned),
                },
                "{args:?}"
            );
        }
    }

    #[test]
    fn add_parser_leaves_label_unset_without_flag() {
        let parsed = parse_add_args(&["workstation.coder".to_owned()]).unwrap();
        assert_eq!(parsed.label, None);
        assert_eq!(parsed.session, None);
    }

    #[test]
    fn progress_is_taken_out_of_the_arguments() {
        let args = |list: &[&str]| list.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            take_progress(&args(&["box", "--progress", "json", "--label", "b"])),
            Ok((args(&["box", "--label", "b"]), true))
        );
        assert_eq!(
            take_progress(&args(&["--progress=json", "box"])),
            Ok((args(&["box"]), true))
        );
        assert_eq!(take_progress(&args(&["box"])), Ok((args(&["box"]), false)));
        assert!(take_progress(&args(&["box", "--progress"])).is_err());
        assert!(take_progress(&args(&["box", "--progress", "text"])).is_err());
    }

    #[test]
    fn help_and_completions_know_every_machine_command() {
        let documented = HELP
            .lines()
            .filter_map(|line| line.strip_prefix("  apollo machine ")?.split(' ').next())
            .collect::<Vec<_>>();
        let command = super::super::spec::command();
        let machine = command.find_subcommand("machine").unwrap();
        let mut offered = machine.get_subcommands().map(|c| c.get_name()).collect::<Vec<_>>();
        offered.sort_by_key(|name| documented.iter().position(|known| known == name));
        assert_eq!(offered, documented);
    }

    #[test]
    fn edit_takes_a_machine_and_what_to_change() {
        let parse = |list: &[&str]| {
            parse_edit_args(&list.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
        };
        let edit = |target: Option<&str>, label: Option<&str>| EditArgs {
            selector: "box".into(),
            target: target.map(str::to_owned),
            label: label.map(str::to_owned),
        };
        assert_eq!(parse(&["box", "--target", "a@b"]), Ok(edit(Some("a@b"), None)));
        assert_eq!(
            parse(&["--label=new name", "--target=a@b", "box"]),
            Ok(edit(Some("a@b"), Some("new name")))
        );
        for wrong in [
            &["box"][..],
            &["--target", "a@b"],
            &["box", "--target"],
            &["box", "other", "--label", "x"],
            &["box", "--label", "x", "--label", "y"],
            &["box", "--user", "x"],
        ] {
            assert!(parse(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn add_parser_rejects_incomplete_duplicate_and_extra_arguments() {
        for args in [
            vec![],
            vec!["--label", "coder"],
            vec!["workstation.coder", "--label"],
            vec!["workstation.coder", "--label", "coder", "--remote-session"],
            vec!["--label", "coder", "--label", "other", "workstation.coder"],
            vec![
                "workstation.coder",
                "--label",
                "coder",
                "--remote-session",
                "a",
                "--remote-session",
                "b",
            ],
            vec!["--label", "coder", "workstation.coder", "other-host"],
            vec!["--unknown", "workstation.coder", "--label", "coder"],
            vec!["--label", "--remote-session", "agents", "workstation.coder"],
        ] {
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert!(parse_add_args(&args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn list_rows_do_not_have_credential_fields() {
        let encoded = serde_json::to_string(&MachineListRow {
            id: "0123456789abcdef0123456789abcdef",
            label: "Build",
            target: "dev@build",
            session: "agents",
            enabled: true,
            selected: false,
        })
        .unwrap();
        assert!(!encoded.contains("password"));
        assert!(!encoded.contains("key"));
    }
}
