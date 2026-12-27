use std::io::IsTerminal as _;

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::style::{Attribute, SetAttribute};
use crossterm::{cursor, execute, terminal};
use serde::Serialize;

use crate::client::endpoint::{EndpointCatalog, ProfileId, MAX_LABEL_BYTES};

const HELP: &str = "Usage:
  apollo machine list [--json]
  apollo machine status [<label-or-id>] [--json]
  apollo machine reconnect <label-or-id> [--progress json]
  apollo machine add <ssh-target> [--label <label>] [--remote-session <name>] [--progress json]
  apollo machine edit <label-or-id> [--target <ssh-target>] [--label <label>] [--progress json]
  apollo machine rename <profile-id> --label <label>
  apollo machine remove <profile-id>
  apollo machine enable <profile-id>
  apollo machine disable <profile-id>

Add prepares the remote Apollo installation and starts its server before saving.
Edit does the same for a new target, for example with another username. Until that works,
the machine stays as it is. A new label alone needs no connection.
With --progress json, a program can guide the setup: Apollo prints one JSON object per
step and reads the lines \"answer <text>\", \"install\" and \"save\". The command palette uses this.
Apollo is installed on the other machine only after \"install\".
Changes apply automatically to open local Apollo clients.
Removing or disabling a machine leaves its remote sessions running.
Saved machines contain only a label, SSH target, explicit Apollo session, and enabled state.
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
    let catalog = load_catalog()?;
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
    let catalog = load_catalog()?;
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
                match crate::remote::check_saved_ssh(&profile.target, &profile.session) {
                    Ok(()) => ("reachable", None),
                    Err(error) => {
                        let message = error.to_string();
                        let status = if crate::remote::ssh_error_requires_authentication(&message) {
                            "auth required"
                        } else {
                            "error"
                        };
                        (status, Some(message))
                    }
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
    let catalog = load_catalog()?;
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
    if guided {
        return Ok(crate::remote::guided_sign_in(
            profile.id.as_str(),
            &profile.label,
            &profile.target,
            &profile.session,
        ));
    }
    if !std::io::stdin().is_terminal() {
        eprintln!("reconnect requires an interactive terminal; use apollo machine status for noninteractive checks");
        return Ok(2);
    }
    let mut authentication = crate::remote::ssh_authentication_command(&profile.target)?;
    if !authentication.command.status()?.success() {
        eprintln!("SSH authentication failed; the saved machine was not changed.");
        return Ok(1);
    }
    crate::remote::check_saved_ssh(&profile.target, &profile.session)?;
    println!(
        "Machine {} is reachable. Open Apollo clients retry within 30 seconds.",
        profile.id
    );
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

/// Names the machine after the SSH host, plus the session when it is not the default.
fn default_label(target: &str, session: &str) -> String {
    let url = target
        .strip_prefix("ssh://")
        .map(|authority| authority.trim_end_matches('/'));
    let authority = url.unwrap_or(target);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = match (url, host.strip_prefix('[')) {
        (Some(_), Some(bracketed)) => bracketed.split_once(']').map_or(host, |(ip, _)| ip),
        (Some(_), None) => host.split_once(':').map_or(host, |(host, _)| host),
        (None, _) => host,
    };
    if session == crate::session::DEFAULT_SESSION_NAME {
        host.to_owned()
    } else {
        format!("{host}/{session}")
    }
}

fn check_default_label(catalog: &EndpointCatalog, label: &str) -> Result<(), String> {
    if label.len() > MAX_LABEL_BYTES {
        return Err(format!(
            "default machine name '{label}' is longer than {MAX_LABEL_BYTES} bytes; pass --label to choose a name"
        ));
    }
    if catalog.ssh.iter().any(|profile| profile.label == label) {
        return Err(format!(
            "a machine named '{label}' already exists; pass --label to choose another name"
        ));
    }
    Ok(())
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

/// A name for a machine that nobody named: the host, or with more of the
/// address when another machine has that name.
fn free_label(catalog: &EndpointCatalog, target: &str, session: &str) -> String {
    let address = target.strip_prefix("ssh://").unwrap_or(target);
    let host_and_port = address.rsplit_once('@').map_or(address, |(_, host)| host);
    // Cut at a character, with room for a number after it.
    let fit = |name: &str| {
        let mut end = name.len().min(MAX_LABEL_BYTES - 4);
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        name[..end].to_owned()
    };
    let names = [&default_label(target, session), host_and_port, address].map(fit);
    // The catalog holds far fewer machines than this offers names.
    let numbered = (2..1000).map(|n| format!("{} {n}", names[0]));
    names
        .iter()
        .cloned()
        .chain(numbered)
        .find(|name| check_default_label(catalog, name).is_ok())
        .unwrap_or_default()
}

fn save_guided(
    target: &str,
    label: Option<String>,
    session: &str,
    metadata: Option<crate::client::endpoint::SshMachineMetadata>,
) -> std::io::Result<(String, String)> {
    let _lock = EndpointCatalog::lock_profiles()?;
    let mut catalog = load_catalog()?;
    let saved = catalog
        .ssh
        .iter()
        .find(|profile| profile.target == target && profile.session == session);
    let (id, label) = match saved {
        // Another window was faster.
        Some(profile) => (profile.id.clone(), profile.label.clone()),
        None => {
            let label = label.unwrap_or_else(|| free_label(&catalog, target, session));
            let id = catalog
                .add_ssh(label.clone(), target, session)
                .map_err(std::io::Error::other)?;
            store_catalog(&catalog)?;
            (id, label)
        }
    };
    if let Some(metadata) = metadata {
        crate::client::endpoint::SshMetadataCache::new(id.as_str(), target, session)?
            .store(&metadata);
    }
    Ok((id.as_str().to_owned(), label))
}

fn add(args: &[String]) -> std::io::Result<i32> {
    let (args, guided) = match take_progress(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("{error}");
            return Ok(2);
        }
    };
    let AddArgs {
        target,
        label,
        session,
    } = match parse_add_args(&args) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("{error}");
            return Ok(2);
        }
    };
    if guided {
        let session = session.unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned());
        return Ok(crate::remote::guided_add(&target, &session, |metadata| {
            save_guided(&target, label, &session, metadata)
        }));
    }
    let mut setup = None;
    let session =
        if session.is_none() && std::io::stdin().is_terminal() && std::io::stderr().is_terminal() {
            let discovered = (|| {
                let connection = crate::remote::SavedSshSetup::connect(&target)?;
                let sessions = connection.running_sessions()?;
                let session = select_remote_session(&sessions, &target)?;
                setup = Some(connection);
                Ok::<_, std::io::Error>(session)
            })();
            match discovered {
                Ok(session) => session,
                Err(error) => {
                    eprintln!("error: {error}; machine was not saved");
                    crate::remote::print_saved_ssh_error_hint(&error, &target);
                    return Ok(1);
                }
            }
        } else {
            session.unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned())
        };
    let label_is_default = label.is_none();
    let label = label.unwrap_or_else(|| default_label(&target, &session));
    let mut catalog = load_catalog()?;
    if label_is_default {
        if let Err(error) = check_default_label(&catalog, &label) {
            eprintln!("error: {error}");
            return Ok(2);
        }
    }
    match catalog.add_ssh(label.clone(), &target, session.clone()) {
        Ok(_) => {}
        Err(error) => {
            eprintln!("error: {error}");
            return Ok(2);
        }
    }
    let metadata = match setup
        .map(Ok)
        .unwrap_or_else(|| crate::remote::SavedSshSetup::connect(&target))
        .and_then(|setup| setup.prepare(&session))
    {
        Ok(metadata) => metadata,
        Err(error) => {
            eprintln!("error: {error}; machine was not saved");
            crate::remote::print_saved_ssh_error_hint(&error, &target);
            return Ok(1);
        }
    };
    // Setup can wait for human approval. Do not overwrite catalog edits made meanwhile.
    let _lock = EndpointCatalog::lock_profiles()?;
    let mut catalog = load_catalog().map_err(|error| {
        std::io::Error::other(format!(
            "remote prepared, but machine was not saved: {error}"
        ))
    })?;
    if label_is_default {
        if let Err(error) = check_default_label(&catalog, &label) {
            eprintln!("error: {error}; machine was not saved");
            return Ok(2);
        }
    }
    let id = match catalog.add_ssh(label, &target, &session) {
        Ok(id) => id,
        Err(error) => {
            eprintln!("error: {error}");
            return Ok(2);
        }
    };
    store_catalog(&catalog).map_err(|error| {
        std::io::Error::other(format!(
            "remote prepared, but machine was not saved: {error}"
        ))
    })?;
    if let Some(metadata) = metadata {
        crate::client::endpoint::SshMetadataCache::new(id.as_str(), &target, &session)?
            .store(&metadata);
    }
    println!("Saved SSH machine {id}. Remote server is ready.");
    println!("Open Apollo clients connect automatically.");
    Ok(0)
}

fn select_remote_session(sessions: &[String], target: &str) -> std::io::Result<String> {
    match sessions {
        [] => return Ok(crate::session::DEFAULT_SESSION_NAME.to_owned()),
        [session] => return Ok(session.clone()),
        _ => {}
    }

    let _raw_mode = RawModeGuard::enable()?;
    let mut output = std::io::stderr();
    let mut selected = 0;
    render_remote_session_picker(&mut output, target, sessions, selected, false)?;
    loop {
        let Event::Key(key) = crossterm::event::read()? else {
            continue;
        };
        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            continue;
        }
        match key.code {
            KeyCode::Up => selected = selected.checked_sub(1).unwrap_or(sessions.len() - 1),
            KeyCode::Down => selected = (selected + 1) % sessions.len(),
            KeyCode::Enter => return Ok(sessions[selected].clone()),
            KeyCode::Esc => break,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
            _ => continue,
        }
        render_remote_session_picker(&mut output, target, sessions, selected, true)?;
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::Interrupted,
        "remote session selection cancelled",
    ))
}

struct RawModeGuard;

impl RawModeGuard {
    fn enable() -> std::io::Result<Self> {
        terminal::enable_raw_mode()?;
        Ok(Self)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
    }
}

fn render_remote_session_picker(
    output: &mut impl std::io::Write,
    target: &str,
    sessions: &[String],
    selected: usize,
    redraw: bool,
) -> std::io::Result<()> {
    if redraw {
        execute!(output, cursor::MoveUp((sessions.len() + 2) as u16))?;
    }
    execute!(output, terminal::Clear(terminal::ClearType::CurrentLine))?;
    write!(output, "Running sessions on {target}:\r\n")?;
    for (index, session) in sessions.iter().enumerate() {
        execute!(output, terminal::Clear(terminal::ClearType::CurrentLine))?;
        if index == selected {
            execute!(output, SetAttribute(Attribute::Bold))?;
            write!(output, "> {session}")?;
            execute!(output, SetAttribute(Attribute::Reset))?;
            write!(output, "\r\n")?;
        } else {
            write!(output, "  {session}\r\n")?;
        }
    }
    execute!(output, terminal::Clear(terminal::ClearType::CurrentLine))?;
    write!(output, "↑/↓ select · Enter confirm · Esc cancel\r\n")?;
    output.flush()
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
    let catalog = load_catalog()?;
    let profile = match super::target::find_machine(&catalog.ssh, &edit.selector) {
        Ok(profile) => profile,
        Err(error) => return refuse(error),
    };
    let (id, session) = (profile.id.clone(), profile.session.clone());
    let Some(target) = edit.target else {
        let label = format!("--label={}", edit.label.unwrap_or_default());
        return rename(&[id.to_string(), label]);
    };
    // Refuse what cannot be saved before anyone signs in.
    if let Err(error) = catalog.clone().edit_ssh(&id, &target, edit.label.clone()) {
        return refuse(error);
    }
    if guided {
        return Ok(crate::remote::guided_add(&target, &session, |metadata| {
            save_edited(&id, &target, edit.label, &session, metadata)
        }));
    }
    let saved = crate::remote::SavedSshSetup::connect(&target)
        .and_then(|setup| setup.prepare(&session))
        .and_then(|metadata| save_edited(&id, &target, edit.label, &session, metadata));
    if let Err(error) = saved {
        eprintln!("error: {error}; machine was not changed");
        crate::remote::print_saved_ssh_error_hint(&error, &target);
        return Ok(1);
    }
    println!("Saved SSH machine {id}. Remote server is ready.");
    println!("Open Apollo clients connect automatically.");
    Ok(0)
}

/// Saves a new address only now that it works.
fn save_edited(
    id: &ProfileId,
    target: &str,
    label: Option<String>,
    session: &str,
    metadata: Option<crate::client::endpoint::SshMachineMetadata>,
) -> std::io::Result<(String, String)> {
    let _lock = EndpointCatalog::lock_profiles()?;
    let mut catalog = load_catalog()?;
    let previous = catalog.ssh.iter().find(|profile| &profile.id == id).cloned();
    let edited = catalog.edit_ssh(id, target, label);
    let (true, Some(previous)) = (edited.map_err(std::io::Error::other)?, previous) else {
        return Err(std::io::Error::other(
            "the machine was removed in the meantime",
        ));
    };
    store_catalog(&catalog)?;
    let cache = |target: &str| {
        crate::client::endpoint::SshMetadataCache::new(id.as_str(), target, session)
    };
    if previous.target != target {
        cache(&previous.target)?.invalidate();
    }
    if let Some(metadata) = metadata {
        cache(target)?.store(&metadata);
    }
    let label = catalog
        .ssh
        .iter()
        .find(|profile| &profile.id == id)
        .map(|profile| profile.label.clone());
    Ok((id.to_string(), label.unwrap_or_default()))
}

fn rename(args: &[String]) -> std::io::Result<i32> {
    let args = super::expand_equals_args(args, &["--label"]);
    let [raw_id, flag, label] = args.as_slice() else {
        eprintln!("usage: apollo machine rename <profile-id> --label <label>");
        return Ok(2);
    };
    if flag != "--label" {
        eprintln!("usage: apollo machine rename <profile-id> --label <label>");
        return Ok(2);
    }
    let id = match ProfileId::parse(raw_id.clone()) {
        Ok(id) => id,
        Err(error) => {
            eprintln!("error: {error}");
            return Ok(2);
        }
    };
    let _lock = EndpointCatalog::lock_profiles()?;
    let mut catalog = load_catalog()?;
    match catalog.rename_ssh(&id, label) {
        Ok(true) => {}
        Ok(false) => {
            eprintln!("machine profile {id} was not found");
            return Ok(1);
        }
        Err(error) => {
            eprintln!("error: {error}");
            return Ok(2);
        }
    }
    store_catalog(&catalog)?;
    println!("Renamed SSH machine {id}.");
    Ok(0)
}

fn remove(args: &[String]) -> std::io::Result<i32> {
    let Some(id) = one_profile_id(args, "usage: apollo machine remove <profile-id>")? else {
        return Ok(2);
    };
    let _lock = EndpointCatalog::lock_profiles()?;
    let mut catalog = load_catalog()?;
    let previous_selection = catalog.selected_profile.clone();
    let metadata_cache = catalog
        .ssh
        .iter()
        .find(|profile| profile.id == id)
        .map(|profile| {
            crate::client::endpoint::SshMetadataCache::new(
                id.as_str(),
                &profile.target,
                &profile.session,
            )
        })
        .transpose()?;
    if !catalog.remove_ssh(&id) {
        eprintln!("machine profile {id} was not found");
        return Ok(1);
    }
    store_catalog(&catalog)?;
    if let Some(cache) = metadata_cache {
        cache.invalidate();
    }
    if catalog.selected_profile != previous_selection {
        catalog.store_selection().map_err(std::io::Error::other)?;
    }
    println!("Removed SSH machine {id}.");
    Ok(0)
}

fn set_enabled(args: &[String], enabled: bool) -> std::io::Result<i32> {
    let action = if enabled { "enable" } else { "disable" };
    let usage = format!("usage: apollo machine {action} <profile-id>");
    let Some(id) = one_profile_id(args, &usage)? else {
        return Ok(2);
    };
    let _lock = EndpointCatalog::lock_profiles()?;
    let mut catalog = load_catalog()?;
    let previous_selection = catalog.selected_profile.clone();
    if !catalog.set_enabled(&id, enabled) {
        eprintln!("machine profile {id} was not found");
        return Ok(1);
    }
    store_catalog(&catalog)?;
    if catalog.selected_profile != previous_selection {
        catalog.store_selection().map_err(std::io::Error::other)?;
    }
    println!(
        "{} SSH machine {id}.",
        if enabled { "Enabled" } else { "Disabled" }
    );
    Ok(0)
}

fn one_profile_id(args: &[String], usage: &str) -> std::io::Result<Option<ProfileId>> {
    let [raw] = args else {
        eprintln!("{usage}");
        return Ok(None);
    };
    match ProfileId::parse(raw.clone()) {
        Ok(id) => Ok(Some(id)),
        Err(error) => {
            eprintln!("error: {error}");
            Ok(None)
        }
    }
}

fn load_catalog() -> std::io::Result<EndpointCatalog> {
    EndpointCatalog::load().map_err(std::io::Error::other)
}

fn store_catalog(catalog: &EndpointCatalog) -> std::io::Result<()> {
    catalog.store_profiles().map_err(std::io::Error::other)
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
    fn default_label_uses_ssh_host_and_non_default_session() {
        for (target, session, label) in [
            ("workbox", "default", "workbox"),
            ("dev@workbox", "default", "workbox"),
            ("workbox", "agents", "workbox/agents"),
            ("ssh://workbox", "default", "workbox"),
            ("ssh://dev@workbox:2222", "default", "workbox"),
            ("ssh://dev@[::1]:2222", "agents", "::1/agents"),
            ("ssh://dev@workbox/", "default", "workbox"),
            ("ssh://dev@workbox:2222/", "agents", "workbox/agents"),
        ] {
            assert_eq!(default_label(target, session), label, "{target} {session}");
        }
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

    #[cfg(unix)]
    #[test]
    fn a_working_address_is_saved_into_the_current_list() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let state = std::env::temp_dir().join(format!("apollo-edit-{}", std::process::id()));
        let previous = std::env::var_os("XDG_STATE_HOME");
        std::env::set_var("XDG_STATE_HOME", &state);
        let mut catalog = EndpointCatalog::default();
        let id = catalog.add_ssh("box", "you@box", "default").unwrap();
        store_catalog(&catalog).unwrap();
        // Another window renames it, and adds a machine, during the sign-in.
        catalog.rename_ssh(&id, "prod").unwrap();
        catalog.add_ssh("lab", "me@lab", "default").unwrap();
        store_catalog(&catalog).unwrap();
        let saved = save_edited(&id, "alice@box", None, "default", None);
        let list = load_catalog().unwrap();
        // Then it is removed while someone edits it once more.
        catalog.remove_ssh(&id);
        store_catalog(&catalog).unwrap();
        let removed = save_edited(&id, "bob@box", None, "default", None);
        let after = load_catalog().unwrap();
        match previous {
            Some(value) => std::env::set_var("XDG_STATE_HOME", value),
            None => std::env::remove_var("XDG_STATE_HOME"),
        }
        let _ = std::fs::remove_dir_all(&state);

        assert_eq!(saved.unwrap(), (id.to_string(), "prod".to_owned()));
        let rows = |catalog: &EndpointCatalog| {
            let row = |p: &crate::client::endpoint::SavedSshEndpoint| {
                format!("{} {}", p.label, p.target)
            };
            catalog.ssh.iter().map(row).collect::<Vec<_>>()
        };
        assert_eq!(rows(&list), ["prod alice@box", "lab me@lab"]);
        assert!(removed.unwrap_err().to_string().contains("removed in the meantime"));
        assert_eq!(rows(&after), ["lab me@lab"]);
    }

    #[test]
    fn an_edit_keeps_the_machine_and_refuses_a_second_copy() {
        let mut catalog = EndpointCatalog::default();
        let id = catalog.add_ssh("box", "you@box", "agents").unwrap();
        catalog.add_ssh("lab", "me@lab", "agents").unwrap();
        catalog.set_enabled(&id, false);
        assert_eq!(catalog.edit_ssh(&id, "alice@box", None), Ok(true));
        let saved = &catalog.ssh[0];
        assert_eq!((&saved.id, saved.label.as_str()), (&id, "box"));
        assert_eq!((saved.target.as_str(), saved.session.as_str()), ("alice@box", "agents"));
        assert!(saved.enabled, "it was edited to connect");

        let before = catalog.clone();
        let error = catalog.edit_ssh(&id, "me@LAB", None).unwrap_err();
        assert!(error.contains("'lab'"), "{error}");
        assert!(catalog.edit_ssh(&id, "-oProxyCommand=x", None).is_err());
        assert!(catalog.edit_ssh(&id, "a@b", Some(" ".into())).is_err());
        assert_eq!(catalog, before);
        catalog.remove_ssh(&id);
        assert_eq!(catalog.edit_ssh(&id, "a@b", None), Ok(false));
    }

    #[test]
    fn an_unnamed_machine_gets_a_free_name() {
        let mut catalog = EndpointCatalog::default();
        for expected in ["devbox", "devbox:2222", "you@devbox:2222", "devbox 2", "devbox 3"] {
            let target = "ssh://you@devbox:2222";
            let label = free_label(&catalog, target, "default");
            assert_eq!(label, expected);
            catalog.add_ssh(label, target, "default").unwrap();
        }
        // Names that are too long are cut, never refused after a whole setup.
        let target = format!("you@{}\u{e9}.example", "h".repeat(MAX_LABEL_BYTES - 1));
        for _ in 0..4 {
            let label = free_label(&catalog, &target, "default");
            assert!(label.len() <= MAX_LABEL_BYTES, "{label}");
            catalog.add_ssh(label, &target, "default").unwrap();
        }
    }

    #[test]
    fn default_label_must_be_unique_and_fit() {
        let mut catalog = EndpointCatalog::default();
        catalog.add_ssh("workbox", "workbox", "default").unwrap();

        assert!(check_default_label(&catalog, "workbox/agents").is_ok());
        let duplicate = check_default_label(&catalog, "workbox").unwrap_err();
        assert!(duplicate.contains("--label"), "{duplicate}");
        let long = check_default_label(&catalog, &"h".repeat(MAX_LABEL_BYTES + 1)).unwrap_err();
        assert!(long.contains("--label"), "{long}");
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
    fn profile_id_parser_rejects_target_text() {
        assert!(one_profile_id(&["build.example".into()], "usage")
            .unwrap()
            .is_none());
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
