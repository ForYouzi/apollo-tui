use std::process::Stdio;
use std::sync::{Arc, Mutex};

use super::Command;
use crate::api::schema::{PluginCommandLogInfo, PluginCommandStatus};
use crate::app::current_unix_ms;
use crate::plugin_hooks::{log_id, log_of, too_many};

#[derive(Clone, Default)]
pub(crate) struct Runs {
    logs: Arc<Mutex<Vec<PluginCommandLogInfo>>>,
    is_full: Arc<std::sync::atomic::AtomicBool>,
}

impl Runs {
    /// As many runs that go on as there can be.
    pub(crate) fn fill(&self) {
        self.is_full
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub(super) fn start(
        &self,
        command: Command<'_>,
    ) -> Result<PluginCommandLogInfo, (&'static str, String)> {
        let id = &command.plugin.plugin_id;
        let mut log = log_of(id, command.action_id, command.event, command.argv);
        let mut logs = self.logs.lock().unwrap();
        log.log_id = log_id(logs.len() as u64 + 1);
        log.started_unix_ms = current_unix_ms();
        if self.is_full.load(std::sync::atomic::Ordering::Relaxed) {
            (log.status, log.error) = (PluginCommandStatus::Failed, Some(too_many()));
            logs.push(log);
            return Err(("plugin_command_limit_reached", too_many()));
        }
        logs.push(log.clone());
        drop(logs);
        let root = std::path::Path::new(&command.plugin.plugin_root);
        let (program, args) = log.command.split_first().unwrap();
        let mut child = crate::plugin_command::command_for_argv_in_dir(program, args, root);
        child
            .env_remove(crate::api::SOCKET_PATH_ENV_VAR)
            .env_remove(crate::plugin_hooks::TERMINAL_VARIABLE)
            .envs(command.env)
            .stdin(Stdio::null());
        // In place of what the script notes about a command that goes on.
        let mut files = Default::default();
        crate::plugin_installations::retain_checkout(&mut files, root).unwrap();
        let (logs, mut done) = (self.logs.clone(), log.clone());
        std::thread::spawn(move || {
            use crate::start_program::StartProgram as _;
            let ended = child
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .start()
                .and_then(|child| child.wait_with_output());
            drop(files);
            done.finished_unix_ms = Some(current_unix_ms());
            match ended {
                Ok(output) => {
                    done.exit_code = output.status.code();
                    done.stdout = Some(String::from_utf8_lossy(&output.stdout).into_owned());
                    done.stderr = Some(String::from_utf8_lossy(&output.stderr).into_owned());
                }
                Err(error) => done.error = Some(error.to_string()),
            }
            done.status = if done.exit_code == Some(0) {
                PluginCommandStatus::Succeeded
            } else {
                PluginCommandStatus::Failed
            };
            let mut logs = logs.lock().unwrap();
            let log = logs.iter_mut().find(|log| log.log_id == done.log_id);
            *log.unwrap() = done;
        });
        Ok(log)
    }

    pub(super) fn list(&self, plugin_id: Option<&str>, limit: usize) -> Vec<PluginCommandLogInfo> {
        let logs = self.logs.lock().unwrap();
        let logs = logs
            .iter()
            .filter(|log| plugin_id.is_none_or(|id| log.plugin_id == id));
        let logs: Vec<_> = logs.cloned().collect();
        logs[logs.len().saturating_sub(limit)..].to_vec()
    }
}
