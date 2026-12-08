use super::*;

pub(super) fn init_logging() {
    crate::logging::init_file_logging("apollo-client.log");
}

pub(super) fn apply_reload(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    pending_activation: &mut Option<endpoint::PendingEndpointActivation>,
    host_mouse_capture_active: &std::sync::atomic::AtomicBool,
    host_sgr_pixels_active: &std::sync::atomic::AtomicBool,
    prefix_input_source: &mut impl crate::platform::PrefixInputSource,
) -> Result<(), ClientError> {
    let previous_mouse_capture = state.shell_mouse_capture_preference;
    let mut mouse_capture = previous_mouse_capture;
    // One read of the config file serves both the client settings and the shell
    // (and its [apollo] banner check), so they can never see different files.
    let reloaded = crate::config::load_live_config_with_apollo_banner();
    let apollo_ui = apply_local_client_config(
        &reloaded.0,
        &mut state.sound_config,
        &mut state.redraw_on_focus_gained,
        &mut state.draw_host_cursor,
        &mut state.remote_image_paste_key,
        &mut mouse_capture,
    );
    state.shell_mouse_capture_preference = mouse_capture;
    if let Some(apollo_ui) = apollo_ui.as_ref() {
        apply_apollo_ui(state, apollo_ui);
    }
    state.direct_mouse_capture_preference = state.attach_escape.is_some() && mouse_capture;
    if state.shell.is_some() && previous_mouse_capture != mouse_capture {
        write_to_server(
            endpoints,
            &ClientMessage::ClientShellMouseCapture {
                enabled: mouse_capture,
            },
        )
        .map_err(ClientError::ConnectionLost)?;
    }
    if state.attach_escape.is_some() {
        let enabled = effective_mouse_capture(
            state.endpoint_mouse_capture_requested,
            state.direct_mouse_capture_preference,
        );
        let sgr_pixels = effective_sgr_pixel_mouse(
            enabled,
            state.endpoint_sgr_pixels_requested,
            state.pixel_mouse_available(),
        );
        if enabled != state.mouse_capture_active
            || sgr_pixels != host_sgr_pixels_active.load(Ordering::Acquire)
        {
            set_mouse_capture(enabled, sgr_pixels).map_err(ClientError::ConnectionFailed)?;
        }
        state.mouse_capture_active = enabled;
        host_mouse_capture_active.store(enabled, Ordering::Release);
        host_sgr_pixels_active.store(sgr_pixels, Ordering::Release);
    }
    let pixel_mouse_available = state.pixel_mouse_available();
    let (frame, resize) = if let Some(shell) = state.shell.as_mut() {
        let previous_size = shell.surface_size(state.reported_size.0, state.reported_size.1);
        shell.apply_reloaded_client_config(reloaded);
        let next_size = shell.surface_size(state.reported_size.0, state.reported_size.1);
        let resize = (previous_size != next_size).then(|| {
            shell.invalidate_pane_surface();
            client_shell_resize_message(
                shell,
                state.reported_size.0,
                state.reported_size.1,
                state.reported_cell_size.0,
                state.reported_cell_size.1,
                pixel_mouse_available,
            )
        });
        (
            shell.compose(state.reported_size.0, state.reported_size.1),
            resize,
        )
    } else {
        (None, None)
    };
    apply_client_shell_input_source_changes(state, prefix_input_source);
    if let Some(resize) = resize {
        if let Some(activation) = pending_activation.as_mut() {
            if let Err(error) = activation.update_resize(resize, endpoints) {
                rollback_endpoint_activation(state, endpoints, pending_activation, error, false);
            }
        } else {
            write_to_server(endpoints, &resize).map_err(ClientError::ConnectionLost)?;
        }
    }
    if let Some(frame) = frame {
        state.present_frame(frame);
    }
    Ok(())
}

/// Applies the live `[apollo.ui]` keys the client frame writer owns, in the
/// apollo bin only; the stock `apollo` bin always keeps stock behavior.
pub(super) fn apply_apollo_ui(state: &mut ClientState, ui: &crate::config::ApolloUiConfig) {
    apply_apollo_ui_for(state, ui, crate::brand::IS_APOLLO);
}

/// `apply_apollo_ui` with the brand passed in. Without `apollo` every key
/// reads as unset. A changed policy repaints so the next present carries (or
/// drops) host links.
pub(super) fn apply_apollo_ui_for(
    state: &mut ClientState,
    ui: &crate::config::ApolloUiConfig,
    apollo: bool,
) {
    let stock;
    let ui = if apollo {
        ui
    } else {
        stock = crate::config::ApolloUiConfig::default();
        &stock
    };
    // Every live reload reports the current folder again (the host may have
    // been reset meanwhile); turning it on or off repaints.
    state.reported_host_cwd = None;
    state.host_cwd_pending = None;
    state.host_cwd_cleared = None;
    state.host_cwd_refused = None;
    if state.host_cwd != ui.host_cwd {
        state.host_cwd = ui.host_cwd;
        state.request_repaint();
    }
    if state.host_hyperlinks != ui.host_hyperlinks {
        state.host_hyperlinks = ui.host_hyperlinks;
        state.request_repaint();
    }
    let link_detect = state
        .host_linker
        .as_ref()
        .map_or(crate::config::LinkDetectConfig::Off, |linker| linker.mode());
    if link_detect != ui.link_detect {
        state.host_linker =
            host_links::HostLinker::for_mode(ui.link_detect, state.host_link_events.as_ref());
        state.request_repaint();
    }
}

/// Reloads the local client keys in place and returns the live `[apollo.ui]`
/// table, or `None` when it is invalid or the config could not be read.
#[cfg(test)]
pub(super) fn reload_local_client_config(
    sound_config: &mut crate::config::SoundConfig,
    redraw_on_focus_gained: &mut bool,
    draw_host_cursor: &mut bool,
    remote_image_paste_key: &mut Option<(
        crossterm::event::KeyCode,
        crossterm::event::KeyModifiers,
    )>,
    mouse_capture: &mut bool,
) -> Option<crate::config::ApolloUiConfig> {
    apply_local_client_config(
        &crate::config::load_live_config(),
        sound_config,
        redraw_on_focus_gained,
        draw_host_cursor,
        remote_image_paste_key,
        mouse_capture,
    )
}

pub(super) fn apply_local_client_config(
    loaded: &Result<crate::config::LoadedConfig, Vec<String>>,
    sound_config: &mut crate::config::SoundConfig,
    redraw_on_focus_gained: &mut bool,
    draw_host_cursor: &mut bool,
    remote_image_paste_key: &mut Option<(
        crossterm::event::KeyCode,
        crossterm::event::KeyModifiers,
    )>,
    mouse_capture: &mut bool,
) -> Option<crate::config::ApolloUiConfig> {
    match loaded {
        Ok(loaded) => {
            let invalid_section = |section: &str| {
                loaded
                    .invalid_sections
                    .iter()
                    .any(|invalid| invalid == section)
            };
            if !invalid_section("ui") && loaded.config.invalid_sidebar_bounds_diagnostic().is_none()
            {
                for diagnostic in loaded.config.ui.sound.diagnostics() {
                    warn!(diagnostic = %diagnostic, "local sound config diagnostic");
                }
                *sound_config = loaded.config.ui.sound.clone();
                *redraw_on_focus_gained = loaded.config.ui.redraw_on_focus_gained;
                *draw_host_cursor = should_draw_host_cursor(loaded.config.ui.host_cursor);
                *mouse_capture = loaded.config.ui.mouse_capture;
            }
            if !invalid_section("keys") {
                *remote_image_paste_key = client_remote_image_paste_key(&loaded.config);
            }
            debug!("reloaded local client config");
            (!invalid_section("apollo")).then(|| loaded.config.apollo.ui.clone())
        }
        Err(diagnostics) => {
            warn!(diagnostics = ?diagnostics, "failed to reload local client config; keeping current client config");
            None
        }
    }
}
