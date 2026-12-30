//! What the processes of Apollo on one core tell each other through its topics.

use super::*;
use crate::api::schema::{EmptyParams, Method, Request};
use crate::core::sessions::STOP_TOPIC;

/// The settings file changed.
const CONFIG: &str = "tui.config";
/// The rules that find agents on a screen changed.
const MANIFESTS: &str = "tui.manifests";
/// The id of a request that came as a topic, so that it isn't told again.
const HEARD: &str = "core:topic";

/// The topic that tells other processes about a request.
pub(super) fn of(request: &Request) -> Option<&'static str> {
    match request.method {
        _ if request.id == HEARD => None,
        Method::ServerReloadConfig(_) => Some(CONFIG),
        Method::ServerReloadAgentManifests(_) => Some(MANIFESTS),
        _ => None,
    }
}

fn request(topic: &str) -> Option<Request> {
    let method = match topic {
        CONFIG => Method::ServerReloadConfig(EmptyParams::default()),
        MANIFESTS => Method::ServerReloadAgentManifests(EmptyParams::default()),
        _ => return None,
    };
    Some(Request {
        id: HEARD.into(),
        method,
    })
}

/// The name of this process, for others to tell its topics from their own.
fn me() -> serde_json::Value {
    crate::engine::folder()
        .and_then(Path::file_name)
        .map_or_else(Default::default, |name| name.to_string_lossy().into())
}

pub(super) fn tell(topic: &str) {
    let Some(core) = crate::core::active() else {
        return;
    };
    let told = core.call(
        "events.emit",
        serde_json::json!({"topic": topic, "data": {"from": me()}}),
    );
    if let Err(err) = told {
        warn!(%err, topic, "could not tell the other windows");
    }
}

impl HeadlessServer {
    /// Does what other processes ask of all: read the settings again, or leave a core that ends.
    pub(super) fn follow_topics(&self) {
        let (Some(core), Some(requests)) = (crate::core::active(), self.api_tx.clone()) else {
            return;
        };
        let (leaving, stop, wake) = (
            core.clone(),
            self.server_stop.clone(),
            self.server_event_tx.clone(),
        );
        let heard = move |topic: &str, data: &serde_json::Value| {
            if topic == STOP_TOPIC {
                leaving.leave();
                stop.request(ShutdownReason::ApiStop { caller: None });
                let _ = wake.try_send(ServerEvent::QuitSignal);
            } else if data["from"] != me() {
                if let Some(request) = request(topic) {
                    let _ = requests.send(api::ApiRequestMessage {
                        request,
                        respond_to: std::sync::mpsc::channel().0,
                        response_write_complete: None,
                    });
                }
            }
        };
        if let Err(err) = crate::core::follow_topics(core, &[CONFIG, MANIFESTS, STOP_TOPIC], heard)
        {
            warn!(%err, "cannot hear the other windows");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_topic_brings_the_request_that_made_it_and_is_not_told_again() {
        for topic in [CONFIG, MANIFESTS] {
            let mut heard = request(topic).unwrap();
            assert_eq!(of(&heard), None);
            heard.id = "cli:request".into();
            assert_eq!(of(&heard), Some(topic));
        }
        assert_eq!(request("tui.focus"), None);
    }
}
