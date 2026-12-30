//! Which agent a job in a terminal is, from its processes.

use crate::agent::{basename, lookup_name, Agent};

/// What only a client can look up about the machine that the processes run on.
pub trait System {
    /// The agent that a process names in its variable `APOLLO_AGENT`.
    fn told(&self, _pid: u32) -> Option<Agent> {
        None
    }

    /// Where a path leads when its links are followed.
    fn real_path(&self, _path: &str) -> Option<String> {
        None
    }
}

/// A machine where nothing of that can be looked up.
pub struct Elsewhere;

impl System for Elsewhere {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundProcess {
    pub pid: u32,
    pub name: String,
    pub argv0: Option<String>,
    pub argv: Option<Vec<String>>,
    pub cmdline: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundJob {
    pub process_group_id: u32,
    pub processes: Vec<ForegroundProcess>,
}

/// The agent in a job and its process, which need not lead the job.
pub fn agent_in_job(job: &ForegroundJob, system: &dyn System) -> Option<(Agent, u32)> {
    let leads = |process: &&ForegroundProcess| process.pid == job.process_group_id;
    let told = |pid| system.told(pid).map(|agent| (agent, pid));
    let leader = || {
        let process = job.processes.iter().find(leads)?;
        let alone = ForegroundJob {
            process_group_id: process.pid,
            processes: vec![process.clone()],
        };
        let (agent, _, pid) = identify_agent_process_in_job(&alone, system)?;
        Some((agent, pid))
    };
    told(job.process_group_id)
        .or_else(leader)
        .or_else(|| {
            let mut others = job.processes.iter().filter(|process| !leads(process));
            others.find_map(|process| told(process.pid))
        })
        .or_else(|| {
            let (agent, _, pid) = identify_agent_process_in_job(job, system)?;
            Some((agent, pid))
        })
}

pub fn identify_agent_in_job(job: &ForegroundJob, system: &dyn System) -> Option<(Agent, String)> {
    identify_agent_process_in_job(job, system).map(|(agent, name, _)| (agent, name))
}

/// Like [`identify_agent_in_job`], plus the pid of the process that matched.
pub fn identify_agent_process_in_job(
    job: &ForegroundJob,
    system: &dyn System,
) -> Option<(Agent, String, u32)> {
    if let Some(process) = job
        .processes
        .iter()
        .find(|process| process.pid == job.process_group_id)
    {
        let candidate = normalized_process_name(system, process);
        if let Some(agent) = Agent::parse(&candidate) {
            if agent != Agent::Letta || is_interactive_letta_process(system, process) {
                return Some((agent, candidate, process.pid));
            }
        }
    }

    let mut best: Option<(u8, Agent, String, u32)> = None;

    for process in &job.processes {
        let candidate = normalized_process_name(system, process);
        let Some(agent) = Agent::parse(&candidate) else {
            continue;
        };
        if agent == Agent::Letta && !is_interactive_letta_process(system, process) {
            continue;
        }
        let score = process_priority(process, &candidate);

        match &best {
            Some((best_score, ..)) if *best_score >= score => {}
            _ => best = Some((score, agent, candidate, process.pid)),
        }
    }

    best.map(|(_, agent, name, pid)| (agent, name, pid))
}

fn normalized_process_name(system: &dyn System, process: &ForegroundProcess) -> String {
    let effective = process.argv0.as_deref().unwrap_or(&process.name);
    let lower_effective = effective.to_lowercase();

    if is_generic_runtime_or_shell(&lower_effective) {
        if let Some(wrapped_agent) =
            wrapped_agent_name_from_runtime_argv(system, &lower_effective, process.argv.as_deref())
        {
            return wrapped_agent;
        }
    }

    if Agent::parse(effective).is_some() {
        return effective.to_string();
    }

    if let Some(runtime) = process.argv.as_deref().and_then(|argv| argv.first()) {
        let runtime_name = lookup_name(basename(runtime));
        if matches!(runtime_name.as_str(), "node" | "bun") {
            if let Some(wrapped_agent) =
                wrapped_agent_name_from_runtime_argv(system, runtime, process.argv.as_deref())
            {
                if matches!(
                    Agent::parse(&wrapped_agent),
                    Some(Agent::Qwen | Agent::Cline | Agent::Letta)
                ) {
                    return wrapped_agent;
                }
            }
        }
    }

    if let Some(wrapped_agent) = argv0_agent_name(system, process.argv.as_deref()).or_else(|| {
        cmdline_argv0_agent_name(system, process.cmdline.as_deref().unwrap_or_default())
    }) {
        return wrapped_agent;
    }

    effective.to_string()
}

fn wrapped_agent_name_from_runtime_argv(
    system: &dyn System,
    runtime: &str,
    argv: Option<&[String]>,
) -> Option<String> {
    let argv = argv?;
    let runtime_name = lookup_name(basename(runtime));

    match runtime_name.as_str() {
        "node" => cursor_agent_name_from_bundled_node_argv(argv).or_else(|| {
            script_arg_agent_name(system, argv, &["-e", "--eval", "-p", "--print"], &[])
        }),
        "bun" => script_arg_agent_name(system, argv, &["-e", "--eval", "-p", "--print"], &[]),
        name if is_python_runtime(name) => hermes_installer_agent_name(argv)
            .or_else(|| script_arg_agent_name(system, argv, &["-c"], &["-m"])),
        "sh" | "bash" | "zsh" | "fish" => script_arg_agent_name(system, argv, &["-c"], &[]),
        "cmd" => windows_cmd_arg_agent_name(system, argv),
        "powershell" | "pwsh" => powershell_arg_agent_name(system, argv),
        "tmux" => None,
        _ => None,
    }
}

fn hermes_installer_agent_name(argv: &[String]) -> Option<String> {
    let [_, isolation, command, code, args @ ..] = argv else {
        return None;
    };
    if isolation != "-I"
        || command != "-c"
        || args
            .first()
            .is_some_and(|arg| matches!(arg.as_str(), "--run-module" | "--print-runtime-command"))
    {
        return None;
    }

    let code = code.strip_prefix("import os, re, sys\n")?;
    let (expanded, code) = if code.starts_with("import ") {
        (true, code.split_once('\n')?.1)
    } else {
        (false, code)
    };
    let rest = code.strip_prefix(HERMES_INSTALLER_PREFIX)?;
    let (root, rest) = rest.split_once("')\n")?;
    if root.is_empty() || root.contains(['\'', '\\', '\n', '\r']) {
        return None;
    }
    if expanded {
        // Recovery helpers change independently of the interactive entry point.
        return (rest.ends_with(HERMES_INSTALLER_ENTRY)
            && rest.lines().any(|line| {
                matches!(
                    line,
                    "import hermes_bootstrap" | "    import hermes_bootstrap"
                )
            }))
        .then(|| Agent::Hermes.label().to_string());
    }
    let rest = rest
        .strip_prefix(HERMES_INSTALLER_MIDDLE)?
        .strip_prefix(root)?;
    (rest == HERMES_INSTALLER_SUFFIX).then(|| Agent::Hermes.label().to_string())
}

const HERMES_INSTALLER_ENTRY: &str = r"from hermes_cli.main import main
sys.argv[0] = re.sub(r'(-script\.pyw|\.exe)?$', '', sys.argv[0])
sys.exit(main())
";

// Short installer source captured in #4910. Only the installation root varies.
const HERMES_INSTALLER_PREFIX: &str = "os.environ.pop('PYTHONHOME', None)
os.environ.pop('PYTHONPATH', None)
sys.path.insert(0, '";

const HERMES_INSTALLER_MIDDLE: &str =
    "if sys.argv[1:2] == ['--print-runtime-command']: sys.dont_write_bytecode = True
from hermes_constants import get_default_hermes_root
os.environ['HERMES_HOME'] = os.environ.get('HERMES_HOME') or str(get_default_hermes_root())
if sys.argv[1:2] == ['--print-runtime-command']:
    from pathlib import Path
    from hermes_cli._launchers import print_runtime_command
    print_runtime_command(Path('";

const HERMES_INSTALLER_SUFFIX: &str = r"'), sys.argv[2:])
    sys.exit(0)
import hermes_bootstrap
if sys.argv[1:2] == ['--run-module']:
    import runpy
    if len(sys.argv) < 3: sys.exit('hermes: --run-module needs a module')
    module = sys.argv.pop(2)
    del sys.argv[1]
    runpy.run_module(module, run_name='__main__', alter_sys=True)
    sys.exit(0)
from hermes_cli.main import main
sys.argv[0] = re.sub(r'(-script\.pyw|\.exe)?$', '', sys.argv[0])
sys.exit(main())
";

fn cursor_agent_name_from_bundled_node_argv(argv: &[String]) -> Option<String> {
    let (runtime_parent, runtime_name) = path_parent_and_basename(argv.first()?)?;
    let (script_parent, script_name) = path_parent_and_basename(argv.get(1)?)?;
    if !runtime_name.eq_ignore_ascii_case("node.exe")
        || !script_name.eq_ignore_ascii_case("index.js")
        || !runtime_parent.eq_ignore_ascii_case(script_parent)
    {
        return None;
    }

    let mut tail = runtime_parent
        .rsplit(['/', '\\'])
        .filter(|component| !component.is_empty());
    let (Some(version), Some(versions), Some(package)) = (tail.next(), tail.next(), tail.next())
    else {
        return None;
    };
    (package.eq_ignore_ascii_case("cursor-agent")
        && versions.eq_ignore_ascii_case("versions")
        && !version.trim().is_empty())
    .then(|| Agent::Cursor.label().to_string())
}

fn path_parent_and_basename(path: &str) -> Option<(&str, &str)> {
    let split = path.rfind(['/', '\\'])?;
    let parent = path[..split].trim_end_matches(['/', '\\']);
    let basename = &path[split + 1..];
    (!parent.is_empty() && !basename.is_empty()).then_some((parent, basename))
}

fn windows_cmd_arg_agent_name(system: &dyn System, argv: &[String]) -> Option<String> {
    let mut args = argv.iter().skip(1);
    while let Some(arg) = args.next() {
        let flag = arg.trim_matches('"').to_lowercase();
        match flag.as_str() {
            "/c" | "/k" => {
                return args
                    .next()
                    .and_then(|command| command_text_agent_name(system, command))
            }
            "/d" | "/s" | "/q" | "/a" | "/u" | "/e:on" | "/e:off" | "/f:on" | "/f:off"
            | "/v:on" | "/v:off" => continue,
            _ => {}
        }
    }
    None
}

fn powershell_arg_agent_name(system: &dyn System, argv: &[String]) -> Option<String> {
    let mut args = argv.iter().skip(1);
    while let Some(arg) = args.next() {
        let flag = arg.trim_matches('"').to_lowercase();
        match flag.as_str() {
            "-file" | "-f" | "/file" => {
                return args
                    .next()
                    .and_then(|path| agent_name_from_path_token(system, path));
            }
            "-command" | "-c" | "/command" | "/c" => {
                return args
                    .next()
                    .and_then(|command| command_text_agent_name(system, command));
            }
            "-encodedcommand" | "-enc" | "/encodedcommand" | "/enc" => return None,
            "-configurationname" | "-executionpolicy" | "-outputformat" | "-psconsolefile"
            | "-version" | "-windowstyle" | "-workingdirectory" => {
                let _ = args.next();
            }
            _ if flag.starts_with('-') || flag.starts_with('/') => {}
            _ => return agent_name_from_path_token(system, arg),
        }
    }
    None
}

fn command_text_agent_name(system: &dyn System, command: &str) -> Option<String> {
    let mut rest = command;
    while let Some((token, next)) = command_text_token(rest) {
        let token = token.trim();
        if token.eq_ignore_ascii_case("&")
            || token.eq_ignore_ascii_case(".")
            || token.eq_ignore_ascii_case("call")
        {
            rest = next;
            continue;
        }
        return agent_name_from_path_token(system, token);
    }
    None
}

fn command_text_token(input: &str) -> Option<(&str, &str)> {
    let input = input.trim_start();
    let first = input.chars().next()?;
    if first == '"' || first == '\'' {
        let start = first.len_utf8();
        if let Some(end) = input[start..].find(first) {
            let end = start + end;
            return Some((&input[start..end], &input[end + first.len_utf8()..]));
        }
        return Some((&input[start..], ""));
    }

    let end = input.find(char::is_whitespace).unwrap_or(input.len());
    Some((&input[..end], &input[end..]))
}

fn script_arg_agent_name(
    system: &dyn System,
    argv: &[String],
    eval_flags: &[&str],
    module_flags: &[&str],
) -> Option<String> {
    let mut args = argv.iter().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--" {
            return args
                .next()
                .and_then(|token| agent_name_from_path_token(system, token));
        }

        if flag_matches(arg, eval_flags) || flag_matches(arg, module_flags) {
            return None;
        }

        if arg.starts_with('-') {
            if option_takes_value(arg) {
                let _ = args.next();
            }
            continue;
        }

        return agent_name_from_path_token(system, arg);
    }

    None
}

fn flag_matches(arg: &str, flags: &[&str]) -> bool {
    flags
        .iter()
        .any(|flag| arg == *flag || short_flag_payload(arg, flag) || long_flag_value(arg, flag))
}

fn short_flag_payload(arg: &str, flag: &str) -> bool {
    flag.starts_with('-')
        && !flag.starts_with("--")
        && arg.starts_with(flag)
        && arg.len() > flag.len()
}

fn long_flag_value(arg: &str, flag: &str) -> bool {
    flag.starts_with("--")
        && arg
            .strip_prefix(flag)
            .is_some_and(|rest| rest.starts_with('='))
}

fn option_takes_value(arg: &str) -> bool {
    matches!(
        arg,
        "-r" | "--require"
            | "--loader"
            | "--import"
            | "--experimental-loader"
            | "--inspect-port"
            | "-W"
            | "-X"
            | "-S"
            | "-L"
            | "-o"
    )
}

fn argv0_agent_name(system: &dyn System, argv: Option<&[String]>) -> Option<String> {
    agent_name_from_path_token(system, argv?.first()?)
}

fn cmdline_argv0_agent_name(system: &dyn System, cmdline: &str) -> Option<String> {
    agent_name_from_path_token(system, cmdline.split_whitespace().next()?)
}

fn agent_name_from_path_token(system: &dyn System, token: &str) -> Option<String> {
    let trimmed = token.trim_matches(|c| matches!(c, '"' | '\''));
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return None;
    }

    agent_name_from_basename(basename(trimmed))
        .or_else(|| agent_name_from_known_package_path(trimmed))
        .or_else(|| resolved_agent_name_from_path_token(system, trimmed))
}

fn agent_name_from_known_package_path(path: &str) -> Option<String> {
    let raw_components: Vec<&str> = path
        .split(['/', '\\'])
        .filter(|component| !component.is_empty())
        .collect();
    let ends_with = |suffix: &[&str]| {
        raw_components.len() >= suffix.len()
            && raw_components[raw_components.len() - suffix.len()..]
                .iter()
                .zip(suffix)
                .all(|(actual, expected)| actual.eq_ignore_ascii_case(expected))
    };
    if ends_with(&[
        "node_modules",
        "@earendil-works",
        "pi-coding-agent",
        "dist",
        "cli.js",
    ]) || ends_with(&[
        "node_modules",
        "@earendil-works",
        "pi-coding-agent",
        "dist",
        "bundle",
        "cli.js",
    ]) {
        return Some(Agent::Pi.label().to_string());
    }
    if ends_with(&[
        "node_modules",
        "@oh-my-pi",
        "pi-coding-agent",
        "dist",
        "cli.js",
    ]) {
        return Some(Agent::Omp.label().to_string());
    }
    if ends_with(&[
        "node_modules",
        "@moonshot-ai",
        "kimi-code",
        "dist",
        "main.mjs",
    ]) {
        return Some(Agent::Kimi.label().to_string());
    }

    let components: Vec<String> = raw_components.into_iter().map(lookup_name).collect();
    for window in components.windows(5) {
        if window == ["node_modules", "@qwen-code", "qwen-code", "dist", "index"] {
            return Some(Agent::Qwen.label().to_string());
        }
    }
    for window in components.windows(4) {
        if window == ["node_modules", "mastracode", "dist", "cli"] {
            return Some(Agent::Mastracode.label().to_string());
        }
        if window == ["node_modules", "@letta-ai", "letta-code", "letta"] {
            return Some(Agent::Letta.label().to_string());
        }
    }
    None
}

fn letta_entrypoint_index(system: &dyn System, argv: &[String]) -> Option<usize> {
    let is_letta = |arg: &str| {
        agent_name_from_path_token(system, arg).as_deref() == Some(Agent::Letta.label())
    };
    if argv.first().is_some_and(|arg| is_letta(arg)) {
        return Some(0);
    }

    let runtime = argv.first().map(|arg| lookup_name(basename(arg)))?;
    if !matches!(runtime.as_str(), "node" | "bun") {
        return None;
    }

    let mut index = 1;
    while let Some(arg) = argv.get(index) {
        if arg == "--" {
            return argv
                .get(index + 1)
                .is_some_and(|arg| is_letta(arg))
                .then_some(index + 1);
        }
        if flag_matches(arg, &["-e", "--eval", "-p", "--print"]) {
            return None;
        }
        if arg.starts_with('-') {
            index += if option_takes_value(arg) { 2 } else { 1 };
            continue;
        }
        return is_letta(arg).then_some(index);
    }
    None
}

fn letta_first_arg_after_backend_selection(args: &[String]) -> Option<&str> {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--backend" {
            let _ = args.next();
            continue;
        }
        if arg.starts_with("--backend=") {
            continue;
        }
        return Some(arg);
    }
    None
}

fn is_interactive_letta_process(system: &dyn System, process: &ForegroundProcess) -> bool {
    let parsed_cmdline;
    let argv = if let Some(argv) = process.argv.as_deref() {
        argv
    } else {
        parsed_cmdline = process
            .cmdline
            .as_deref()
            .unwrap_or_default()
            .split_whitespace()
            .map(|arg| arg.trim_matches(|ch| matches!(ch, '\'' | '"')).to_string())
            .collect::<Vec<_>>();
        if parsed_cmdline.is_empty() {
            return true;
        }
        &parsed_cmdline
    };

    let cli_args = letta_entrypoint_index(system, argv)
        .map(|index| &argv[index + 1..])
        .unwrap_or(argv);

    if cli_args.iter().any(|arg| {
        let option = arg.split_once('=').map_or(arg.as_str(), |(name, _)| name);
        matches!(
            option,
            "-p" | "--print"
                | "--prompt"
                | "--json"
                | "--stream-json"
                | "--run"
                | "--disable-memory-guard"
                | "--output-format"
                | "--input-format"
                | "--include-partial-messages"
                | "--from-agent"
                | "--environment"
                | "--env"
                | "--pre-load-skills"
                | "--tags"
                | "--ephemeral"
                | "--stateless"
                | "--max-turns"
                | "--memfs-startup"
                | "-h"
                | "--help"
                | "-v"
                | "--version"
                | "--info"
                | "--update"
                | "--upgrade"
        )
    }) {
        return false;
    }

    letta_first_arg_after_backend_selection(cli_args).is_none_or(|arg| arg.starts_with('-'))
}

fn resolved_agent_name_from_path_token(system: &dyn System, token: &str) -> Option<String> {
    if !token.contains(['/', '\\']) {
        return None;
    }
    let resolved = system.real_path(token)?;
    agent_name_from_basename(basename(&resolved))
}

fn agent_name_from_basename(basename: &str) -> Option<String> {
    let agent = Agent::parse(basename)?;
    Some(agent.label().to_string())
}

fn process_priority(process: &ForegroundProcess, normalized_name: &str) -> u8 {
    let lower_name = normalized_name.to_lowercase();
    if lower_name != process.name.to_lowercase() {
        return 3;
    }
    if !is_generic_runtime_or_shell(&lower_name) {
        return 2;
    }
    1
}

fn is_generic_runtime_or_shell(name: &str) -> bool {
    let name = lookup_name(basename(name));
    is_python_runtime(&name)
        || matches!(
            name.as_str(),
            "sh" | "bash"
                | "zsh"
                | "fish"
                | "tmux"
                | "node"
                | "bun"
                | "cmd"
                | "powershell"
                | "pwsh"
        )
}

fn is_python_runtime(name: &str) -> bool {
    name == "python"
        || name.strip_prefix("python").is_some_and(|version| {
            !version.is_empty()
                && version
                    .split('.')
                    .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn foreground_process(pid: u32, name: &str, argv: &[&str]) -> ForegroundProcess {
        ForegroundProcess {
            pid,
            name: name.to_string(),
            argv0: None,
            argv: Some(argv.iter().map(|arg| (*arg).to_string()).collect()),
            cmdline: Some(argv.join(" ")),
        }
    }

    #[test]
    fn identify_agent_in_job_prefers_wrapped_codex() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![
                foreground_process(1, "node", &["node", "/path/to/bin/codex"]),
                foreground_process(2, "bash", &["bash"]),
            ],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Codex, "codex".to_string()))
        );
    }

    #[test]
    fn identify_agent_in_job_detects_node_wrapped_qwen() {
        for argv in [
            vec!["node", "/home/user/.fnm/bin/qwen"],
            vec![
                "node.exe",
                r"C:\Users\user\AppData\Roaming\npm\node_modules\@qwen-code\qwen-code\dist\index.js",
            ],
        ] {
            let job = ForegroundJob {
                process_group_id: 123,
                processes: vec![foreground_process(123, "MainThread", &argv)],
            };

            assert_eq!(
                identify_agent_in_job(&job, &Elsewhere),
                Some((Agent::Qwen, "qwen".to_string()))
            );
        }
    }

    #[test]
    fn identify_agent_in_job_detects_cline_native_binaries() {
        for (name, executable) in [
            (
                ".cline",
                "/home/user/.npm/lib/node_modules/cline/bin/.cline",
            ),
            (
                "cline",
                "/usr/local/lib/node_modules/@cline/cli-darwin-arm64/bin/cline",
            ),
            (
                "cline.exe",
                r"C:\Users\user\AppData\Roaming\npm\node_modules\@cline\cli-windows-x64\bin\cline.exe",
            ),
        ] {
            let job = ForegroundJob {
                process_group_id: 123,
                processes: vec![foreground_process(123, name, &[executable, "--tui"])],
            };

            assert_eq!(
                identify_agent_in_job(&job, &Elsewhere),
                Some((Agent::Cline, name.to_string()))
            );
        }
    }

    #[test]
    fn identify_agent_in_job_detects_cline_node_wrapper() {
        for (name, argv) in [
            (
                "MainThread",
                vec!["node", "/home/user/.fnm/bin/cline", "--tui"],
            ),
            (
                "node",
                vec!["node", "/usr/local/lib/node_modules/cline/bin/cline"],
            ),
            (
                "node.exe",
                vec![
                    r"C:\Program Files\nodejs\node.exe",
                    r"C:\Users\user\AppData\Roaming\npm\node_modules\cline\bin\cline",
                ],
            ),
        ] {
            let job = ForegroundJob {
                process_group_id: 123,
                processes: vec![foreground_process(123, name, &argv)],
            };

            assert_eq!(
                identify_agent_in_job(&job, &Elsewhere),
                Some((Agent::Cline, "cline".to_string()))
            );
        }
    }

    #[test]
    fn identify_agent_in_job_rejects_unrelated_cline_mentions() {
        for argv in [
            vec!["node"],
            vec!["node", "/path/to/other.js", "cline"],
            vec!["node", "-e", "cline"],
            vec!["node", "/path/to/cline-helper"],
            vec!["/path/to/.cline-helper"],
            vec!["/path/to/other", "/path/to/cline"],
        ] {
            let job = ForegroundJob {
                process_group_id: 123,
                processes: vec![foreground_process(123, "MainThread", &argv)],
            };

            assert_eq!(identify_agent_in_job(&job, &Elsewhere), None);
        }
        assert_eq!(Agent::parse("MainThread"), None);
    }

    #[test]
    fn identify_agent_in_job_detects_interactive_letta_entrypoints() {
        for argv in [
            vec!["letta", "--backend", "local"],
            vec![
                "node",
                "/home/user/project/node_modules/.bin/letta",
                "--conversation",
                "conversation-id",
            ],
            vec![
                "node.exe",
                r"C:\Users\user\AppData\Roaming\npm\node_modules\@letta-ai\letta-code\letta.js",
                "--agent",
                "agent-id",
            ],
        ] {
            let job = ForegroundJob {
                process_group_id: 123,
                processes: vec![foreground_process(123, "MainThread", &argv)],
            };

            assert_eq!(
                identify_agent_in_job(&job, &Elsewhere),
                Some((Agent::Letta, "letta".to_string()))
            );
        }
    }

    #[test]
    fn identify_agent_in_job_ignores_noninteractive_letta_processes() {
        for args in [
            vec!["--prompt", "hello"],
            vec!["--output-format", "json"],
            vec!["--input-format=stream-json"],
            vec!["--ephemeral"],
            vec!["--max-turns=1"],
            vec!["server"],
            vec!["--backend", "local", "server"],
            vec!["fix this bug"],
            vec!["agents", "list"],
            vec!["version"],
        ] {
            let mut argv = vec!["node", "/home/user/project/node_modules/.bin/letta"];
            argv.extend(args);
            let job = ForegroundJob {
                process_group_id: 123,
                processes: vec![foreground_process(123, "MainThread", &argv)],
            };

            assert_eq!(
                identify_agent_in_job(&job, &Elsewhere),
                None,
                "argv: {argv:?}"
            );
        }

        let unrelated = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                123,
                "node",
                &["node", "/tmp/server.js", "letta"],
            )],
        };
        assert_eq!(identify_agent_in_job(&unrelated, &Elsewhere), None);

        let source_checkout = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                123,
                "node",
                &["node", "/home/user/src/letta-code/letta/build.js"],
            )],
        };
        assert_eq!(identify_agent_in_job(&source_checkout, &Elsewhere), None);
    }

    #[test]
    fn identify_agent_in_job_detects_windows_cursor_install() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                123,
                "node.exe",
                &[
                    r"C:\Users\user\AppData\Local\cursor-agent\versions\2026.08.11-e8db854\node.exe",
                    r"C:\Users\user\AppData\Local\cursor-agent\versions\2026.08.11-e8db854\index.js",
                ],
            )],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Cursor, "cursor".to_string()))
        );
    }

    #[test]
    fn identify_agent_in_job_ignores_invalid_windows_cursor_install_paths() {
        for script in [
            r"C:\Users\user\AppData\Local\cursor-agent\versions\2026.08.11-e8db854\scripts\postinstall.js",
            r"C:\Users\user\AppData\Local\cursor-agent\versions\2026.08.11-e8db854\index",
            r"C:\Users\user\AppData\Local\cursor-agent\versions\2026.08.11-e8db854\index.exe",
        ] {
            let job = ForegroundJob {
                process_group_id: 123,
                processes: vec![foreground_process(
                    123,
                    "node.exe",
                    &[
                        r"C:\Users\user\AppData\Local\cursor-agent\versions\2026.08.11-e8db854\node.exe",
                        script,
                    ],
                )],
            };

            assert_eq!(
                identify_agent_in_job(&job, &Elsewhere),
                None,
                "script: {script}"
            );
        }

        let lookalike = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                123,
                "node.exe",
                &[
                    r"C:\Program Files\nodejs\node.exe",
                    r"C:\workspace\cursor-agent\versions\test\index.js",
                ],
            )],
        };
        assert_eq!(identify_agent_in_job(&lookalike, &Elsewhere), None);
    }

    #[test]
    fn identify_agent_in_job_prefers_recognized_process_group_leader() {
        let job = ForegroundJob {
            process_group_id: 42,
            processes: vec![
                foreground_process(42, "claude", &["claude"]),
                foreground_process(43, "node", &["node", "/tmp/mcp/bin/codex"]),
            ],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Claude, "claude".to_string()))
        );
    }

    #[test]
    fn identify_agent_in_job_falls_back_when_process_group_leader_is_unrecognized() {
        let job = ForegroundJob {
            process_group_id: 42,
            processes: vec![
                foreground_process(42, "bash", &["bash"]),
                foreground_process(43, "node", &["node", "/tmp/mcp/bin/codex"]),
            ],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Codex, "codex".to_string()))
        );
    }

    fn hermes_installer_capture() -> ForegroundJob {
        hermes_installer_capture_from(include_str!("../examples/processes/hermes-installer.json"))
    }

    fn hermes_installer_capture_from(capture: &str) -> ForegroundJob {
        let capture: serde_json::Value = serde_json::from_str(capture).unwrap();
        let info = &capture["result"]["process_info"];
        ForegroundJob {
            process_group_id: info["foreground_process_group_id"].as_u64().unwrap() as u32,
            processes: info["foreground_processes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|process| ForegroundProcess {
                    pid: process["pid"].as_u64().unwrap() as u32,
                    name: process["name"].as_str().unwrap().to_string(),
                    argv0: Some(process["argv0"].as_str().unwrap().to_string()),
                    argv: Some(serde_json::from_value(process["argv"].clone()).unwrap()),
                    cmdline: Some(process["cmdline"].as_str().unwrap().to_string()),
                })
                .collect(),
        }
    }

    #[test]
    fn identify_agent_in_job_detects_hermes_installer_capture() {
        let mut job = hermes_installer_capture();
        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Hermes, "hermes".to_string()))
        );
        // Pane probing also uses a leader-only fast path.
        job.processes
            .retain(|process| process.pid == job.process_group_id);
        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Hermes, "hermes".to_string()))
        );
    }

    #[test]
    fn identify_agent_in_job_detects_newer_hermes_installer_capture() {
        let mut job = hermes_installer_capture_from(include_str!(
            "../examples/processes/hermes-installer-newer.json"
        ));
        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Hermes, "hermes".to_string()))
        );
        let process = job.processes.last_mut().unwrap();
        let argv = process.argv.as_mut().unwrap();
        argv[3] = argv[3]
            .replace(
                "/Users/username/.hermes/hermes-agent",
                "/opt/another install/hermes-agent",
            )
            .replace(
                "import contextlib, hashlib, io, pathlib, shutil, subprocess",
                "import contextlib, hashlib, io, pathlib, shutil, subprocess, warnings",
            );
        argv.push("--resume".into());
        argv.push("session-id".into());
        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Hermes, "hermes".to_string()))
        );
    }

    #[test]
    fn newer_hermes_installer_rejects_non_entry_source_and_helper_modes() {
        let job = hermes_installer_capture_from(include_str!(
            "../examples/processes/hermes-installer-newer.json"
        ));
        let mut argv = job.processes.last().unwrap().argv.clone().unwrap();
        let original = argv[3].clone();
        for code in [
            "print('hermes_cli.main')".to_string(),
            format!("'''{original}'''"),
            original.lines().map(|line| format!("# {line}\n")).collect(),
            original.replace(
                "from hermes_cli.main import main",
                "from unrelated.main import main",
            ),
            original.replace("sys.exit(main())", "sys.exit(0)"),
            original.replace("import hermes_bootstrap", "import unrelated_bootstrap"),
            original.replace("/Users/username", r"/Users/has\escape"),
            original.replace("/Users/username", "/Users/has'quote"),
        ] {
            argv[3] = code;
            assert_eq!(hermes_installer_agent_name(&argv), None);
        }
        argv[3] = original;
        for mode in ["--run-module", "--print-runtime-command"] {
            argv.truncate(4);
            argv.push(mode.into());
            assert_eq!(hermes_installer_agent_name(&argv), None);
        }
        argv.truncate(4);
        argv[1] = "-m".into();
        assert_eq!(hermes_installer_agent_name(&argv), None);
    }

    #[test]
    fn hermes_installer_signature_allows_another_install_root() {
        let job = hermes_installer_capture();
        let mut argv = job.processes.last().unwrap().argv.clone().unwrap();
        argv[3] = argv[3].replace(
            "/Users/REDACTED/.hermes/hermes-agent",
            "/opt/another install/hermes-agent",
        );
        assert_eq!(hermes_installer_agent_name(&argv), Some("hermes".into()));
    }

    #[test]
    fn identify_agent_in_job_rejects_hermes_installer_helper_modes() {
        for mode in ["--run-module", "--print-runtime-command"] {
            let mut job = hermes_installer_capture();
            let argv = job.processes.last_mut().unwrap().argv.as_mut().unwrap();
            argv.truncate(4);
            argv.extend([mode.into(), "tui_gateway.entry".into()]);
            assert_eq!(identify_agent_in_job(&job, &Elsewhere), None, "{mode}");
        }
    }

    #[test]
    fn hermes_installer_signature_rejects_incidental_source_and_unsafe_roots() {
        let job = hermes_installer_capture();
        let mut argv = job.processes.last().unwrap().argv.clone().unwrap();
        let original = argv[3].clone();
        for code in [
            "print('hermes_cli.main')".to_string(),
            format!("'''{original}'''"),
            original.lines().map(|line| format!("# {line}\n")).collect(),
            original.replace("/Users/REDACTED", "/Users/has'quote"),
            original.replace("/Users/REDACTED", r"/Users/has\escape"),
            original.replacen("/Users/REDACTED", "/different/root", 1),
        ] {
            argv[3] = code;
            assert_eq!(hermes_installer_agent_name(&argv), None);
        }
    }

    #[test]
    fn identify_agent_in_job_rejects_hermes_source_outside_installer_invocation() {
        for prefix in [
            vec!["python3", "-m", "module"],
            vec!["python3", "--", "script.py"],
            vec!["python3", "script.py"],
            vec!["bash", "-I"],
        ] {
            let mut job = hermes_installer_capture();
            let process = job.processes.last_mut().unwrap();
            let argv = process.argv.as_mut().unwrap();
            let source = argv[3].clone();
            *argv = prefix.iter().map(|arg| (*arg).to_string()).collect();
            argv.extend(["-c".into(), source]);
            process.name = prefix[0].into();
            process.argv0 = Some(prefix[0].into());
            process.cmdline = Some(argv.join(" "));
            assert_eq!(identify_agent_in_job(&job, &Elsewhere), None, "{prefix:?}");
        }
    }

    #[test]
    fn identify_agent_in_job_detects_python_version_wrapped_hermes() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                123,
                "python3.12",
                &[
                    "/nix/store/example/bin/python3.12",
                    "/nix/store/example/bin/hermes",
                    "--resume",
                    "session-id",
                ],
            )],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Hermes, "hermes".to_string()))
        );
    }

    #[test]
    fn identify_agent_in_job_detects_nix_wrapped_codex_from_cmdline_argv0() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                1,
                ".codex-wrapped",
                &["/etc/profiles/per-user/user/bin/codex", "--model", "gpt-5"],
            )],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Codex, "codex".to_string()))
        );
    }

    #[test]
    fn identify_agent_in_job_canonicalizes_nix_wrapped_aliases_from_cmdline_argv0() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                1,
                ".claude-code-wrapped",
                &["/nix/store/example/bin/claude-code"],
            )],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Claude, "claude".to_string()))
        );
    }

    #[test]
    fn identify_agent_in_job_detects_shell_wrapped_pi() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                1,
                "sh",
                &["/bin/sh", "/tmp/test-bin/pi"],
            )],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Pi, "pi".to_string()))
        );
    }

    #[test]
    fn identify_agent_in_job_detects_bun_wrapped_omp() {
        for (runtime, script) in [
            ("bun", "/home/can/.bun/bin/omp"),
            (
                "bun.exe",
                r"C:\Users\apollo\AppData\Roaming\npm\node_modules\@oh-my-pi\pi-coding-agent\dist\cli.js",
            ),
        ] {
            let job = ForegroundJob {
                process_group_id: 123,
                processes: vec![foreground_process(123, runtime, &[runtime, script])],
            };
            assert_eq!(
                identify_agent_in_job(&job, &Elsewhere),
                Some((Agent::Omp, "omp".to_string())),
                "script: {script}"
            );
        }

        let other_script = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                123,
                "bun.exe",
                &[
                    "bun.exe",
                    r"C:\Users\apollo\AppData\Roaming\npm\node_modules\@oh-my-pi\pi-coding-agent\dist\setup.js",
                ],
            )],
        };
        assert_eq!(identify_agent_in_job(&other_script, &Elsewhere), None);
    }

    #[test]
    fn identify_agent_in_job_detects_node_wrapped_pi_package_cli() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                123,
                "node.exe",
                &[
                    "node.exe",
                    "C:\\Users\\apollo\\AppData\\Roaming\\npm\\node_modules\\@earendil-works\\pi-coding-agent\\dist\\cli.js",
                ],
            )],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Pi, "pi".to_string()))
        );
    }

    #[test]
    fn identify_agent_in_job_detects_node_wrapped_pi_bundled_cli() {
        // Hardened runtimes deny `PROCESS_VM_READ`, so the command line can come
        // from a LimitedInformation query with the launcher path intact. The
        // detection path must not depend on how that command line was obtained.
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                123,
                "node.exe",
                &[
                    r"C:\Users\apollo\AppData\Local\pi-node\current\node.exe",
                    r"C:\Users\apollo\AppData\Local\pi-node\current/node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js",
                ],
            )],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Pi, "pi".to_string()))
        );
    }

    #[test]
    fn identify_agent_in_job_detects_node_wrapped_mastracode_package_cli() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                123,
                "node.exe",
                &[
                    "node.exe",
                    "C:\\Users\\apollo\\AppData\\Roaming\\npm\\node_modules\\mastracode\\dist\\cli.js",
                ],
            )],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Mastracode, "mastracode".to_string()))
        );
    }

    #[test]
    fn identify_agent_in_job_detects_node_wrapped_kimi_package_cli() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                123,
                "node.exe",
                &[
                    r"C:\Program Files\nodejs\node.exe",
                    r"C:\repro-3317-kimi-prefix\node_modules\@moonshot-ai\kimi-code\dist\main.mjs",
                ],
            )],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Kimi, "kimi".to_string()))
        );
    }

    #[test]
    fn identify_agent_in_job_ignores_non_cli_pi_package_scripts() {
        for script in [
            r"C:\Users\apollo\AppData\Roaming\npm\node_modules\@earendil-works\pi-coding-agent\scripts\build.js",
            r"C:\Users\apollo\AppData\Local\pi-node\current\node_modules\@earendil-works\pi-coding-agent\dist\bundle\update.js",
            r"C:\workspace\dist\bundle\cli.js",
            r"C:\workspace\node_modules\other-package\dist\bundle\cli.js",
            r"C:\workspace\node_modules\@earendil-works\pi-coding-agent\dist\cli.exe",
            r"C:\workspace\node_modules\@earendil-works\pi-coding-agent\dist\cli.js\other.js",
            r"C:\workspace\node_modules\@earendil-works\pi-coding-agent\dist\bundle\cli.exe",
            r"C:\workspace\node_modules\@earendil-works\pi-coding-agent\dist\bundle\cli.js\other.js",
        ] {
            let job = ForegroundJob {
                process_group_id: 123,
                processes: vec![foreground_process(123, "node.exe", &["node.exe", script])],
            };

            assert_eq!(
                identify_agent_in_job(&job, &Elsewhere),
                None,
                "script: {script}"
            );
        }
    }

    #[test]
    fn identify_agent_in_job_detects_windows_cmd_wrapped_codex() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                1,
                "cmd.exe",
                &[
                    "cmd.exe",
                    "/D",
                    "/S",
                    "/C",
                    "C:\\Users\\apollo\\AppData\\Roaming\\npm\\codex.cmd --model gpt-5",
                ],
            )],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Codex, "codex".to_string()))
        );
    }

    #[test]
    fn identify_agent_in_job_detects_powershell_file_wrapped_claude() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                1,
                "powershell.exe",
                &[
                    "powershell.exe",
                    "-NoProfile",
                    "-File",
                    "C:\\Users\\apollo\\Documents\\PowerShell\\Scripts\\claude.ps1",
                ],
            )],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Claude, "claude".to_string()))
        );
    }

    // A plain shell pane launched with apollo's injected prompt integration
    // must still classify as a shell, not an agent, even though its argv now
    // carries a -Command payload.
    #[test]
    fn identify_agent_in_job_ignores_apollo_powershell_shell_integration_argv() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                1,
                "powershell.exe",
                &[
                    "powershell.exe",
                    "-NoExit",
                    "-Command",
                    r"if ($null -eq $global:__ApolloOriginalPrompt) { $global:__ApolloOriginalPrompt = $function:prompt }",
                ],
            )],
        };

        assert_eq!(identify_agent_in_job(&job, &Elsewhere), None);
    }

    #[test]
    fn identify_agent_in_job_detects_opencode2_as_opencode() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                123,
                "opencode2",
                &["opencode2", "--standalone"],
            )],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::OpenCode, "opencode2".to_string()))
        );
    }

    #[test]
    fn identify_agent_in_job_detects_opencode_exe_from_pnpm_package() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                123,
                "opencode.exe",
                &["/home/user/.local/share/pnpm/global/node_modules/opencode-ai/bin/opencode.exe"],
            )],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::OpenCode, "opencode.exe".to_string()))
        );
    }

    #[test]
    fn identify_agent_in_job_detects_opencode_exe_from_argv0_path() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                123,
                "MainThread",
                &["/home/user/.local/share/pnpm/global/node_modules/opencode-ai/bin/opencode.exe"],
            )],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::OpenCode, "opencode".to_string()))
        );
    }

    #[test]
    fn wrapped_agent_name_from_runtime_argv_ignores_plain_shell_flags() {
        assert_eq!(
            wrapped_agent_name_from_runtime_argv(
                &Elsewhere,
                "bash",
                Some(&["bash".into(), "-lc".into()])
            ),
            None
        );
    }

    #[test]
    fn identify_agent_in_job_ignores_python_c_argument_named_codex() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                1,
                "python3",
                &["python3", "-c", "import time; time.sleep(60)", "/tmp/codex"],
            )],
        };

        assert_eq!(identify_agent_in_job(&job, &Elsewhere), None);
    }

    #[test]
    fn identify_agent_in_job_ignores_node_eval_argument_named_codex() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                1,
                "node",
                &["node", "-e", "setTimeout(() => {}, 60000)", "/tmp/codex"],
            )],
        };

        assert_eq!(identify_agent_in_job(&job, &Elsewhere), None);
    }

    #[test]
    fn identify_agent_in_job_ignores_shell_c_argument_named_codex() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                1,
                "bash",
                &["bash", "-c", "sleep 60", "/tmp/codex"],
            )],
        };

        assert_eq!(identify_agent_in_job(&job, &Elsewhere), None);
    }

    #[test]
    fn identify_agent_in_job_detects_python_script_named_codex() {
        let job = ForegroundJob {
            process_group_id: 123,
            processes: vec![foreground_process(
                1,
                "python3",
                &["python3", "/tmp/codex", "--model", "gpt-5"],
            )],
        };

        assert_eq!(
            identify_agent_in_job(&job, &Elsewhere),
            Some((Agent::Codex, "codex".to_string()))
        );
    }

    #[test]
    fn cmdline_argv0_agent_name_canonicalizes_known_aliases() {
        assert_eq!(
            cmdline_argv0_agent_name(&Elsewhere, "/nix/store/example/bin/ghcs"),
            Some("copilot".to_string())
        );
    }

    #[test]
    fn cmdline_argv0_agent_name_requires_exact_agent_basename() {
        assert_eq!(
            cmdline_argv0_agent_name(&Elsewhere, "/tmp/my-codex-helper"),
            None
        );
    }

    #[test]
    fn identify_agent_in_job_resolves_cursor_agent_symlink_argv0() {
        struct Links;
        impl System for Links {
            fn real_path(&self, path: &str) -> Option<String> {
                (path == "/opt/bin/agent").then(|| "/opt/cursor/cursor-agent".to_owned())
            }
        }
        let job = ForegroundJob {
            process_group_id: 42,
            processes: vec![foreground_process(
                42,
                "MainThread",
                &["/opt/bin/agent", "--use-system-ca", "/tmp/index.js"],
            )],
        };
        assert_eq!(identify_agent_in_job(&job, &Elsewhere), None);
        assert_eq!(
            identify_agent_in_job(&job, &Links),
            Some((Agent::Cursor, "cursor".to_string()))
        );
    }

    #[test]
    fn what_a_process_says_of_itself_comes_before_its_name() {
        struct Told;
        impl System for Told {
            fn told(&self, pid: u32) -> Option<Agent> {
                (pid == 43).then_some(Agent::Codex)
            }
        }
        let job = |leader: &str| ForegroundJob {
            process_group_id: 42,
            processes: vec![
                foreground_process(42, leader, &[leader]),
                foreground_process(43, "claude", &["claude"]),
            ],
        };
        assert_eq!(agent_in_job(&job("sh"), &Told), Some((Agent::Codex, 43)));
        assert_eq!(
            agent_in_job(&job("sh"), &Elsewhere),
            Some((Agent::Claude, 43))
        );
        assert_eq!(agent_in_job(&job("pi"), &Told), Some((Agent::Pi, 42)));
        assert_eq!(agent_in_job(&job("vim"), &Told), Some((Agent::Codex, 43)));
    }
}
