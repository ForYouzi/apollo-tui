use super::*;

/// Runs the state of this process on core until the process ends. `ready` hears when its client
/// and commands can use it.
pub(crate) fn run_engine(ready: std::sync::mpsc::Sender<io::Result<()>>) -> io::Result<()> {
    let mut loaded_config = config::Config::load();
    if let (Some(core), Some(_)) = (crate::core::active(), crate::core::machines::elsewhere()) {
        // A window uses its own keys, or those of the machine if it asks for them.
        let settings = crate::core::machines::settings(core).unwrap_or_default();
        loaded_config.config.keys = config::keys_in(&settings);
    }
    let (api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
    let event_hub = api::EventHub::default();
    let socket = api::socket_path().ok_or(io::ErrorKind::NotConnected)?;
    let _commands = api::start_server(&socket, api_tx, event_hub.clone())?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(io::Error::other)?;
    let policy = app::AppPolicy {
        // One command or the helper has nobody to tell about them.
        background_updates: app::AppPolicy::ENGINE.background_updates
            && crate::engine::has_window(),
        ..app::AppPolicy::ENGINE
    };
    runtime.block_on(async {
        let app = app::App::try_new(
            &loaded_config.config,
            policy,
            config::config_diagnostic_summary(&loaded_config.diagnostics),
            api_rx,
            event_hub,
        )?;
        let mut server = HeadlessServer::new(app, &loaded_config.diagnostics)?;
        let core = crate::core::connect()?;
        server.app.join_core(
            &core,
            loaded_config.config.session.resume_agents_on_restore,
        )?;
        server.take_told_title();
        let _ = ready.send(Ok(()));
        if crate::engine::has_window() {
            crate::thread_spawn::spawn_named("apollo-start-helper", move || {
                crate::helper::ensure(&core);
            })?;
        }
        server.run().await
    })
}
