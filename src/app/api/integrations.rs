use crate::api::schema::{
    IntegrationInfo, IntegrationInstallResult, IntegrationState, IntegrationUninstallResult,
    ResponseResult,
};
use crate::app::App;

use super::responses::{encode_error, encode_success};

impl App {
    pub(super) fn handle_integration_list(&self, id: String) -> String {
        let integrations = crate::integration::integration_recommendations()
            .into_iter()
            .map(|recommendation| IntegrationInfo {
                target: recommendation.target,
                label: recommendation.label.to_owned(),
                command: recommendation.command.to_owned(),
                available: recommendation.available,
                state: match recommendation.state {
                    crate::integration::IntegrationStatusKind::NotInstalled => {
                        IntegrationState::NotInstalled
                    }
                    crate::integration::IntegrationStatusKind::Current => IntegrationState::Current,
                    crate::integration::IntegrationStatusKind::Outdated => {
                        IntegrationState::Outdated
                    }
                },
            })
            .collect();
        encode_success(id, ResponseResult::IntegrationList { integrations })
    }

    pub(super) fn handle_integration_install(
        &mut self,
        id: String,
        params: crate::api::schema::IntegrationInstallParams,
    ) -> String {
        if !crate::scope::AGENT_HOOKS {
            return encode_error(id, "integration_refused", crate::scope::HOOKS_CUT);
        }
        let target = params.target;
        let messages = match crate::integration::install_target(target) {
            Ok(messages) => messages,
            Err(err) => return encode_error(id, "integration_install_failed", err.to_string()),
        };
        self.state.integration_recommendations = crate::integration::integration_recommendations();

        encode_success(
            id,
            ResponseResult::IntegrationInstall {
                target,
                details: IntegrationInstallResult { messages },
            },
        )
    }

    pub(super) fn handle_integration_uninstall(
        &mut self,
        id: String,
        params: crate::api::schema::IntegrationUninstallParams,
    ) -> String {
        if !crate::scope::AGENT_HOOKS {
            return encode_error(id, "integration_refused", crate::scope::HOOKS_CUT);
        }
        let target = params.target;
        let messages = match crate::integration::uninstall_target(target) {
            Ok(messages) => messages,
            Err(err) => return encode_error(id, "integration_uninstall_failed", err.to_string()),
        };
        self.state.integration_recommendations = crate::integration::integration_recommendations();

        encode_success(
            id,
            ResponseResult::IntegrationUninstall {
                target,
                details: IntegrationUninstallResult { messages },
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::api::schema::{
        EmptyParams, IntegrationInstallParams, IntegrationTarget, IntegrationUninstallParams,
        Method, Request,
    };

    fn app() -> crate::app::App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        )
    }

    fn files(root: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let bytes = std::fs::read(&path).unwrap();
                    out.push((path, bytes));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn install_uninstall_refuse_list_allowed() {
        let _config = crate::config::test_config_env_lock()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let _lock = crate::integration::integration_env_lock();
        let root = crate::config::TempAppRoot::new("api-hooks-cut");
        let home = root.root.join("home");
        let _env = crate::config::TestEnv::set(&[
            ("HOME", Some(home.as_os_str())),
            ("CLAUDE_CONFIG_DIR", None),
            ("USERPROFILE", None),
        ]);
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::write(home.join(".claude/settings.json"), "{}\n").unwrap();
        let before = files(&home);
        let mut app = app();

        for method in [
            Method::IntegrationInstall(IntegrationInstallParams {
                target: IntegrationTarget::Claude,
            }),
            Method::IntegrationUninstall(IntegrationUninstallParams {
                target: IntegrationTarget::Claude,
            }),
        ] {
            let response = app.handle_api_request(Request {
                id: "req".into(),
                method,
            });
            let value: serde_json::Value = serde_json::from_str(&response).unwrap();
            assert_eq!(value["error"]["code"], "integration_refused", "{value}");
            assert_eq!(
                value["error"]["message"],
                crate::scope::HOOKS_CUT,
                "{value}"
            );
        }
        assert_eq!(
            files(&home),
            before,
            "an install or uninstall changed files"
        );

        let response = app.handle_api_request(Request {
            id: "list".into(),
            method: Method::IntegrationList(EmptyParams::default()),
        });
        let value: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(value["result"]["type"], "integration_list", "{value}");
    }
}
