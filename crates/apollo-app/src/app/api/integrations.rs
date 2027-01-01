use std::sync::mpsc::Sender;

use crate::api::schema::{
    IntegrationInfo, IntegrationInstallResult, IntegrationState, IntegrationUninstallResult,
    Method, Request, ResponseResult,
};
use crate::app::App;
use crate::events::AppEvent;
use crate::integration::{self, IntegrationRecommendation, IntegrationStatusKind};

use super::responses::{encode_error, encode_success};

impl App {
    pub(super) fn handle_integration(&mut self, id: String, method: &Method) -> String {
        let (answer, now) = answer(id, method);
        if let Some(now) = now {
            self.state.integration_recommendations = now;
        }
        answer
    }

    /// The same for the hooks of another machine, away from the thread that draws.
    pub(crate) fn integrate_there(&mut self, request: Request, respond_to: Sender<String>) {
        let event_tx = self.event_tx.clone();
        let spawned = crate::thread_spawn::spawn_named_with(
            "apollo-hooks",
            (request, respond_to),
            move |(request, respond_to)| {
                let (answer, now) = answer(request.id, &request.method);
                if let Some(now) = now {
                    let _ = event_tx.blocking_send(AppEvent::HooksSeen(now));
                }
                let _ = respond_to.send(answer);
            },
        );
        if let Err(((request, respond_to), error)) = spawned {
            let answer = encode_error(request.id, "integration_failed", error.to_string());
            let _ = respond_to.send(answer);
        }
    }

    /// Looks once at the hooks of another machine. Here it is known how they are, and those of an
    /// older Apollo are written again.
    pub(crate) fn look_at_hooks(&self) {
        let is_here = crate::place::place().is_here();
        let event_tx = self.event_tx.clone();
        let spawned = crate::thread_spawn::spawn_named("apollo-hooks", move || {
            if is_here && integration::renew_outdated().is_ok_and(|renewed| renewed.is_empty()) {
                return;
            }
            match integration::integration_recommendations() {
                Ok(now) => drop(event_tx.blocking_send(AppEvent::HooksSeen(now))),
                Err(error) => tracing::debug!(
                    "cannot look at the hooks: {}",
                    crate::logging::known(&error)
                ),
            }
        });
        if let Err(error) = spawned {
            tracing::debug!(
                "cannot look at the hooks: {}",
                crate::logging::known(&error)
            );
        }
    }
}

/// The answer to a request about hooks, and how it is with all of them when something changed.
fn answer(id: String, method: &Method) -> (String, Option<Vec<IntegrationRecommendation>>) {
    let result = match method {
        Method::IntegrationInstall(params) => {
            let target = params.target;
            match integration::install_target(target) {
                Ok(messages) => ResponseResult::IntegrationInstall {
                    target,
                    details: IntegrationInstallResult { messages },
                },
                Err(error) => {
                    let error = encode_error(id, "integration_install_failed", error.to_string());
                    return (error, None);
                }
            }
        }
        Method::IntegrationUninstall(params) => {
            let target = params.target;
            match integration::uninstall_target(target) {
                Ok(messages) => ResponseResult::IntegrationUninstall {
                    target,
                    details: IntegrationUninstallResult { messages },
                },
                Err(error) => {
                    let error = encode_error(id, "integration_uninstall_failed", error.to_string());
                    return (error, None);
                }
            }
        }
        _ => {
            return match integration::integration_recommendations() {
                Ok(all) => {
                    let integrations = all.into_iter().map(info).collect();
                    let list = ResponseResult::IntegrationList { integrations };
                    (encode_success(id, list), None)
                }
                Err(error) => {
                    let error = encode_error(id, "integration_list_failed", error.to_string());
                    (error, None)
                }
            }
        }
    };
    let now = integration::integration_recommendations().ok();
    (encode_success(id, result), now)
}

fn info(recommendation: IntegrationRecommendation) -> IntegrationInfo {
    IntegrationInfo {
        target: recommendation.target,
        label: recommendation.label.to_owned(),
        command: recommendation.command.to_owned(),
        available: recommendation.available,
        state: match recommendation.state {
            IntegrationStatusKind::NotInstalled => IntegrationState::NotInstalled,
            IntegrationStatusKind::Current => IntegrationState::Current,
            IntegrationStatusKind::Outdated => IntegrationState::Outdated,
        },
    }
}
