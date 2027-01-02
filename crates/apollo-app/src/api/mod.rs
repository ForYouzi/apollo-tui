pub mod client;
mod event_hub;
pub mod schema;
mod server;
mod subscriptions;
mod wait;

pub use event_hub::EventHub;
pub(crate) use server::{api_method_name, start_server};
pub(crate) use subscriptions::asks_for_scroll;

use std::path::PathBuf;

use tokio::sync::mpsc;

use crate::api::schema::Request;

pub const SOCKET_PATH_ENV_VAR: &str = "APOLLO_SOCKET_PATH";

pub(crate) fn request_changes_ui(request: &Request) -> bool {
    request.method.operation().changes_ui
}

pub struct ApiRequestMessage {
    pub request: Request,
    /// For a close: the ids of the terminals that may end.
    pub limit: Option<Vec<String>>,
    pub respond_to: std::sync::mpsc::Sender<String>,
}

pub type ApiRequestSender = mpsc::UnboundedSender<ApiRequestMessage>;

/// Where the commands of this process find its engine, once that runs.
pub(crate) fn socket_path() -> Option<PathBuf> {
    crate::engine::folder().map(|folder| folder.join("apollo.sock"))
}
