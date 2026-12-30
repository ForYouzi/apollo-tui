//! What one process of Apollo tells all others on its core.

use super::*;
use crate::api::schema::{EmptyParams, Method, Request};
use crate::app::on_core::{CONFIG_TOPIC, MANIFESTS_TOPIC, NOTIFY_TOPIC};
use crate::app::window_title::TITLE;
use crate::core::sessions::STOP_TOPIC;

/// The id of a request that came as a topic, so that it isn't told again.
const TOLD: &str = "core:topic";

/// The topic that tells the others about a request.
pub(super) fn of(request: &Request) -> Option<&'static str> {
    match request.method {
        _ if request.id == TOLD => None,
        Method::ServerReloadConfig(_) => Some(CONFIG_TOPIC),
        Method::ServerReloadAgentManifests(_) => Some(MANIFESTS_TOPIC),
        _ => None,
    }
}

fn request(topic: &str) -> Option<Request> {
    let method = match topic {
        CONFIG_TOPIC => Method::ServerReloadConfig(EmptyParams::default()),
        MANIFESTS_TOPIC => Method::ServerReloadAgentManifests(EmptyParams::default()),
        _ => return None,
    };
    Some(Request {
        id: TOLD.into(),
        method,
    })
}

impl HeadlessServer {
    /// Takes over the title that a script gave the windows before this one opened.
    pub(super) fn take_told_title(&mut self) {
        self.api_window_title = self.app.told_title();
    }

    /// Reads the settings or rules again, takes a new title, or leaves a session that ends.
    pub(super) fn do_as_told(&mut self, topic: &str, data: &serde_json::Value) -> bool {
        if topic == STOP_TOPIC {
            self.app.leave_core();
            self.server_stop
                .request(ShutdownReason::ApiStop { caller: None });
            return false;
        }
        if self.app.is_from_me(data) {
            return false;
        }
        if topic == NOTIFY_TOPIC {
            return serde_json::from_value(data["about"].clone())
                .is_ok_and(|message| self.show_without_alert(message));
        }
        if topic == TITLE {
            self.set_api_window_title(data["title"].as_str().map(str::to_owned));
            return false;
        }
        let Some(request) = request(topic) else {
            return false;
        };
        self.answer_public_request(api::ApiRequestMessage {
            request,
            respond_to: std::sync::mpsc::channel().0,
            response_write_complete: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_topic_brings_the_request_that_made_it_and_is_not_told_again() {
        for topic in [CONFIG_TOPIC, MANIFESTS_TOPIC] {
            let mut told = request(topic).unwrap();
            assert_eq!(of(&told), None);
            told.id = "cli:request".into();
            assert_eq!(of(&told), Some(topic));
        }
        assert_eq!(request("tui.focus"), None);
    }
}
