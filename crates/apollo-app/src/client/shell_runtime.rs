use super::*;

pub(super) fn dispatch_client_shell_actions(
    actions: Vec<shell::ClientShellAction>,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    endpoints: &mut endpoint::EndpointRegistry,
    mut shell: Option<&mut shell::ClientShellState>,
    detached_process_children: &mut Vec<std::process::Child>,
    scheduled_activation: &mut Option<ClientLoopEvent>,
) -> Result<(Vec<crossterm::event::MouseEvent>, bool), ClientError> {
    let mut replay_mouse = Vec::new();
    let mut repaint = false;
    for action in actions {
        let action = match shell.as_deref_mut() {
            Some(shell) => shell.hold_close(action),
            None => Some(action),
        };
        let Some(action) = action else {
            repaint = true;
            continue;
        };
        match action {
            shell::ClientShellAction::Endpoint {
                endpoint_id,
                boot_id,
                expected_generation,
                mut request,
            } => {
                match shell.as_deref_mut().map(|shell| shell.far_request(&mut request)) {
                    Some(shell::FarWay::Far { machine, generation, boot_id }) => {
                        endpoint_commands.enqueue(machine, generation, boot_id, request, false);
                        continue;
                    }
                    Some(shell::FarWay::Nowhere(why)) => {
                        let shell = shell.as_deref_mut().expect("just asked");
                        repaint |= shell.refuse_endpoint_request(&request.id, why);
                        continue;
                    }
                    Some(shell::FarWay::Front) | None => {}
                }
                if let Some(connection) = endpoints.connection(&endpoint_id).filter(|connection| {
                    expected_generation.is_none_or(|expected| {
                        expected == connection.generation
                            && shell.as_ref().is_some_and(|s| {
                                s.presented_request_current(&request)
                                    && s.endpoint_snapshot_identity(&endpoint_id, expected)
                                        .is_some_and(|(boot, _)| boot == boot_id)
                            })
                    }) && endpoints.active_id() == &endpoint_id
                        && (endpoints.active_surface_available()
                            // The coherent target is visible before its input fence opens.
                            // Retain workspace navigation; sending remains gated below.
                            || (connection.surface_active
                                && matches!(
                                    request.method,
                                    crate::api::schema::Method::WorkspaceFocus(_)
                                )))
                }) {
                    endpoint_commands.enqueue(
                        endpoint_id,
                        connection.generation,
                        boot_id,
                        request,
                        expected_generation.is_some(),
                    );
                } else if let Some(shell) = shell.as_deref_mut() {
                    repaint |= shell.cancel_endpoint_request(&request.id);
                    if expected_generation.is_some() {
                        repaint |= shell.reject_stale_navigator_activation();
                    }
                }
            }
            shell::ClientShellAction::Elsewhere { endpoint_id, request } => {
                let way = shell.as_ref().and_then(|shell| {
                    let connection = endpoints.connection(&endpoint_id)?;
                    let generation = connection.generation;
                    let (boot_id, _) = shell.endpoint_snapshot_identity(&endpoint_id, generation)?;
                    Some((generation, boot_id.to_owned()))
                });
                match way {
                    Some((generation, boot_id)) => {
                        endpoint_commands.enqueue(endpoint_id, generation, boot_id, request, false);
                    }
                    None => {
                        if let Some(shell) = shell.as_deref_mut() {
                            repaint |= shell.cancel_endpoint_request(&request.id);
                        }
                    }
                }
            }
            shell::ClientShellAction::ClipboardWrite(bytes) => {
                let sent = crate::selection::write_osc52_bytes(&bytes);
                if let Some(shell) = shell.as_deref_mut() {
                    repaint |= shell.clipboard_result(sent);
                }
            }
            shell::ClientShellAction::ActivateEndpoint {
                expected,
                endpoint_id,
                target,
            } => {
                *scheduled_activation = Some(ClientLoopEvent::ActivateEndpoint {
                    endpoint_id,
                    target,
                    expected,
                    force: false,
                });
            }
            shell::ClientShellAction::OpenSafeWebUrl(url) => {
                if crate::app::actions::safe_web_url(&url).is_some() {
                    match crate::platform::open_url(&url) {
                        Ok(Some(child)) => detached_process_children.push(child),
                        Ok(None) => {}
                        Err(err) => {
                            error!("cannot open a link: {}", crate::logging::known(&err));
                        }
                    }
                }
            }
            shell::ClientShellAction::ReplayMouse(events) => replay_mouse.extend(events),
            shell::ClientShellAction::Keybind(action) => {
                debug!("this window has nothing to do for the key of {action:?}");
            }
        }
    }
    // A source-off-first handoff leaves the registry's committed identity pointing at a
    // deliberately surface-inactive source. Do not drain its retained queue into a server that
    // must reject it; completion below resumes the committed owner's lane.
    if endpoints.active_surface_available() {
        let active_endpoint = endpoints.active_id().clone();
        let mut cancelled =
            endpoint_commands.send_next(&active_endpoint, endpoints, shell.as_deref());
        for far in shell.as_ref().map(|shell| shell.far_machines()).unwrap_or_default() {
            cancelled.extend(endpoint_commands.send_next(&far, endpoints, shell.as_deref()));
        }
        if let Some(shell) = shell.as_deref_mut() {
            for request_id in cancelled {
                repaint |= shell.cancel_endpoint_request(&request_id);
            }
        }
    }
    // Nothing that is drawn here waits for these, so no change of the machine in front holds them.
    for machine in shell.as_ref().map(|shell| shell.asked_elsewhere()).unwrap_or_default() {
        if endpoints.active_id() == &machine {
            continue;
        }
        for request_id in endpoint_commands.send_next(&machine, endpoints, shell.as_deref()) {
            if let Some(shell) = shell.as_deref_mut() {
                repaint |= shell.cancel_endpoint_request(&request_id);
            }
        }
    }
    Ok((replay_mouse, repaint))
}

pub(super) fn client_shell_resize_message(
    shell: &shell::ClientShellState,
    cols: u16,
    rows: u16,
    cell_width_px: u32,
    cell_height_px: u32,
    pixel_mouse: bool,
) -> ClientMessage {
    ClientMessage::ClientShellResize {
        cell_width_px,
        cell_height_px,
        surface_size: shell.surface_size(cols, rows),
        pixel_mouse,
    }
}

/// Asks the other machines for their panes in the tab in front, when what they have to draw
/// changed, and gives the terminal the modes that all programs in the tab want.
pub(super) fn sync_far_panes(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    handing_over: bool,
    host_mouse_capture_active: &std::sync::atomic::AtomicBool,
    host_sgr_pixels_active: &std::sync::atomic::AtomicBool,
) -> Result<Vec<shell::ClientShellAction>, ClientError> {
    let (size, cell) = (state.reported_size, state.reported_cell_size);
    let pixel_mouse = state.pixel_mouse_available();
    let Some(shell) = state.shell.as_mut() else {
        return Ok(Vec::new());
    };
    let now = std::time::Instant::now();
    shell.keep_last_seen(now, false);
    let (writes, says) = shell.send_layout_writes(endpoints, now);
    for (machine, message) in writes {
        endpoints.send_to(&machine, &message);
    }
    let actions = shell.take_written_actions();
    let (messages, redraw) = shell.ask_for_far_panes(endpoints, handing_over, |shell| {
        client_shell_resize_message(shell, size.0, size.1, cell.0, cell.1, pixel_mouse)
    });
    let modes = shell.far_modes();
    let frame = (redraw || says).then(|| shell.compose(size.0, size.1)).flatten();
    for (machine, message) in messages {
        // Its programs ask for the colors of this window.
        if matches!(message, ClientMessage::ClientShellFocus { .. }) {
            state.replay_host_theme(endpoints, &machine);
        }
        endpoints.send_to(&machine, &message);
    }
    if let Some(frame) = frame {
        state.present_frame(frame);
    }
    if modes != state.far_modes {
        state.far_modes = modes;
        apply_mouse_modes(state, host_mouse_capture_active, host_sgr_pixels_active)?;
        sync_client_shell_keyboard_report_all(state)?;
    }
    Ok(actions)
}

pub(super) fn apply_mouse_modes(
    state: &mut ClientState,
    host_mouse_capture_active: &std::sync::atomic::AtomicBool,
    host_sgr_pixels_active: &std::sync::atomic::AtomicBool,
) -> Result<(), ClientError> {
    use std::sync::atomic::Ordering;

    let far = state.far_modes;
    let enabled = super::effective_mouse_capture(
        state.endpoint_mouse_capture_requested || far.mouse,
        state.direct_mouse_capture_preference,
    );
    let sgr_pixels = super::effective_sgr_pixel_mouse(
        enabled,
        state.endpoint_sgr_pixels_requested || far.mouse_pixels,
        state.pixel_mouse_available(),
    );
    if enabled != state.mouse_capture_active
        || sgr_pixels != host_sgr_pixels_active.load(Ordering::Acquire)
    {
        super::set_mouse_capture(enabled, sgr_pixels).map_err(ClientError::ConnectionFailed)?;
    }
    state.mouse_capture_active = enabled;
    host_mouse_capture_active.store(enabled, Ordering::Release);
    host_sgr_pixels_active.store(sgr_pixels, Ordering::Release);
    Ok(())
}

pub(super) fn is_about_far_panes(message: &crate::protocol::ServerMessage) -> bool {
    use crate::protocol::ServerMessage;

    matches!(
        message,
        ServerMessage::ClientShellKeyboardReportAll { .. }
            | ServerMessage::MouseCapture { .. }
            | ServerMessage::PaneSurface(_)
            | ServerMessage::PaneSurfacePatch(_)
    )
}

/// What the engine of another machine says about its panes in the tab in front. The modes count when
/// the main loop comes round.
pub(super) fn receive_about_far_panes(
    state: &mut ClientState,
    machine: &endpoint::ClientEndpointId,
    message: crate::protocol::ServerMessage,
) {
    use crate::protocol::ServerMessage;

    let Some(shell) = state.shell.as_mut() else {
        return;
    };
    match message {
        ServerMessage::ClientShellKeyboardReportAll { enabled } => {
            shell.note_far_modes(machine, |modes| modes.all_keys = enabled);
            return;
        }
        ServerMessage::MouseCapture { enabled, sgr_pixels } => {
            shell.note_far_modes(machine, |modes| {
                (modes.mouse, modes.mouse_pixels) = (enabled, sgr_pixels);
            });
            return;
        }
        _ => {}
    }
    let is_drawn = match shell.receive_far_picture(machine, message) {
        Some(shell::ClientPaneSurfacePatchOutcome::Applied(Some(patch))) => {
            state.present_surface_patch(patch).unwrap_or(false)
        }
        Some(shell::ClientPaneSurfacePatchOutcome::Applied(None)) => false,
        Some(shell::ClientPaneSurfacePatchOutcome::Rejected) | None => true,
    };
    if !is_drawn {
        let (cols, rows) = state.reported_size;
        let frame = state.shell.as_mut().and_then(|shell| shell.compose(cols, rows));
        if let Some(frame) = frame {
            state.present_frame(frame);
        }
    }
}

pub(super) fn sync_client_shell_keyboard_report_all(
    state: &mut ClientState,
) -> Result<(), ClientError> {
    let Some(shell) = state.shell.as_ref() else {
        return Ok(());
    };
    let desired = state.pane_keyboard_report_all
        || state.far_modes.all_keys
        || shell.host_keyboard_report_all_requested();
    if desired == state.keyboard_report_all_active {
        return Ok(());
    }
    crate::terminal_modes::set_host_kitty_keyboard_report_all(&mut io::stdout(), desired)
        .map_err(ClientError::ConnectionFailed)?;
    state.keyboard_report_all_active = desired;
    if let Some(shell) = state.shell.as_mut() {
        shell.set_host_reports_all_keys(desired);
    }
    Ok(())
}

pub(super) fn clear_endpoint_host_effects(
    state: &mut ClientState,
    host_mouse_capture_active: &std::sync::atomic::AtomicBool,
    host_sgr_pixels_active: &std::sync::atomic::AtomicBool,
) {
    state.endpoint_mouse_capture_requested = false;
    state.endpoint_sgr_pixels_requested = false;
    let enabled = if state.shell.is_some() {
        state.shell_mouse_capture_preference
    } else {
        state.direct_mouse_capture_preference
    };
    let sgr_pixels =
        super::effective_sgr_pixel_mouse(enabled, false, state.pixel_mouse_available());
    if enabled != state.mouse_capture_active
        || sgr_pixels != host_sgr_pixels_active.load(std::sync::atomic::Ordering::Acquire)
    {
        let _ = super::set_mouse_capture(enabled, sgr_pixels);
    }
    state.mouse_capture_active = enabled;
    host_mouse_capture_active.store(enabled, std::sync::atomic::Ordering::Release);
    host_sgr_pixels_active.store(sgr_pixels, std::sync::atomic::Ordering::Release);

    state.pane_keyboard_report_all = false;
    let _ = sync_client_shell_keyboard_report_all(state);
    let _ = crate::terminal_effects::write_window_title(&mut std::io::stdout(), None);
}

pub(super) fn apply_client_shell_input_source_changes(
    state: &mut ClientState,
    prefix_input_source: &mut impl crate::platform::PrefixInputSource,
) {
    let changes = state
        .shell
        .as_mut()
        .map(shell::ClientShellState::take_input_source_changes)
        .unwrap_or_default();
    for active in changes {
        if active {
            prefix_input_source.switch_to_ascii();
        } else {
            prefix_input_source.restore();
        }
    }
}

fn install_pending_activation(
    state: &mut ClientState,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    pending: &mut Option<endpoint::PendingEndpointActivation>,
    next_surface_serial: &mut u64,
    activation: endpoint::PendingEndpointActivation,
) {
    // A fresh target epoch must not replay navigation retained by an abandoned handoff.
    // A start there is none, and its answer still counts.
    let goes_on = |id: &str| state.shell.as_ref().is_some_and(|shell| shell.is_elsewhere(id));
    let mut retired = endpoint_commands.retire_lane(activation.target(), goes_on);
    if let Some(source) = activation.source_command_lane() {
        retired.extend(endpoint_commands.retire_lane(source, goes_on));
    }
    if let Some(shell) = state.shell.as_mut() {
        for request_id in retired {
            shell.cancel_endpoint_request(&request_id);
        }
    }
    *next_surface_serial = next_surface_serial.saturating_add(1);
    state.freeze_presentation();
    *pending = Some(activation);
}

fn local_activation_metadata_ready(
    state: &ClientState,
    endpoints: &endpoint::EndpointRegistry,
) -> bool {
    endpoints
        .connection(&endpoint::ClientEndpointId::Local)
        .is_some_and(|connection| {
            state.shell.as_ref().is_some_and(|shell| {
                shell
                    .endpoint_snapshot_identity(
                        &endpoint::ClientEndpointId::Local,
                        connection.generation,
                    )
                    .is_some()
            })
        })
}

pub(super) fn take_ready_local_activation(
    state: &mut ClientState,
    endpoints: &endpoint::EndpointRegistry,
) -> Option<ClientLoopEvent> {
    if !local_activation_metadata_ready(state, endpoints) {
        return None;
    }
    state
        .deferred_local_activation
        .take()
        .map(|intent| ClientLoopEvent::ActivateEndpoint {
            endpoint_id: intent.endpoint_id,
            expected: intent.expected,
            target: intent.target,
            force: false,
        })
}

fn navigator_activation_allowed(
    state: &ClientState,
    endpoints: &endpoint::EndpointRegistry,
    endpoint_id: &endpoint::ClientEndpointId,
    target: Option<&shell::ClientEndpointFocusTarget>,
    expected: Option<&shell::NavigatorStamp>,
) -> bool {
    expected.is_none_or(|stamp| {
        endpoints.accepts(endpoint_id, stamp.generation)
            && state
                .shell
                .as_ref()
                .is_some_and(|shell| shell.navigator_activation_current(endpoint_id, target, stamp))
    })
}

pub(super) fn select_endpoint_for_activation(
    state: &mut ClientState,
    endpoints: &endpoint::EndpointRegistry,
    pending: Option<&endpoint::PendingEndpointActivation>,
    catalog: &mut endpoint::EndpointCatalog,
    path: &std::path::Path,
    intent: &endpoint::EndpointActivationIntent,
) -> bool {
    if !navigator_activation_allowed(
        state,
        endpoints,
        &intent.endpoint_id,
        intent.target.as_ref(),
        intent.expected.as_ref(),
    ) || intent.expected.as_ref().is_some_and(|stamp| {
        pending
            .is_some_and(|p| p.can_retarget(&intent.endpoint_id) && !p.accepts_target_stamp(stamp))
    }) {
        stale_navigator_notice(state, intent.expected.as_ref());
        return false;
    }
    if !catalog.select_endpoint(&intent.endpoint_id) {
        return false;
    }
    if catalog.store_selection_to_path(path).is_err() {
        error!("cannot save which machine this window shows");
    }
    true
}

fn stale_navigator_notice(state: &mut ClientState, expected: Option<&shell::NavigatorStamp>) {
    let (cols, rows) = state.reported_size;
    let frame = state.shell.as_mut().and_then(|shell| {
        if expected.is_some_and(|s| s.palette_command.is_some()) {
            shell.receive_endpoint_unavailable("Endpoint changed; select the command again".into());
            shell.compose(cols, rows)
        } else if shell.reject_stale_navigator_activation() {
            shell.compose(cols, rows)
        } else {
            None
        }
    });
    if let Some(frame) = frame {
        state.present_frozen_chrome(frame);
    }
}

pub(super) fn begin_endpoint_activation(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    pending: &mut Option<endpoint::PendingEndpointActivation>,
    next_surface_serial: &mut u64,
    endpoint_id: endpoint::ClientEndpointId,
    target: Option<shell::ClientEndpointFocusTarget>,
    expected: Option<shell::NavigatorStamp>,
    force: bool,
    now: std::time::Instant,
    scheduled_activation: &mut Option<ClientLoopEvent>,
) -> Result<(), ClientError> {
    if !navigator_activation_allowed(
        state,
        endpoints,
        &endpoint_id,
        target.as_ref(),
        expected.as_ref(),
    ) {
        stale_navigator_notice(state, expected.as_ref());
        return Ok(());
    }
    #[cfg(windows)]
    if target.as_ref().is_some_and(|target| {
        !state
            .shell
            .as_ref()
            .is_some_and(|shell| shell.notification_target_is_current(&endpoint_id, target))
    }) {
        return Ok(());
    }
    state.deferred_local_activation = None;
    if endpoint_id.is_local() && !local_activation_metadata_ready(state, endpoints) {
        if expected.is_some() {
            return Ok(());
        }
        state.deferred_local_activation = Some(endpoint::EndpointActivationIntent {
            expected: None,
            endpoint_id,
            target,
        });
        if let Some(shell) = state.shell.as_mut() {
            shell.receive_endpoint_unavailable(
                "Local is reconnecting; selection will resume when it is ready".into(),
            );
        }
        return Ok(());
    }
    let replace_pending = endpoint_id.is_local()
        && pending
            .as_ref()
            .is_some_and(|activation| !activation.can_retarget(&endpoint_id));
    if !replace_pending {
        if let Some(activation) = pending.as_mut() {
            if activation.can_retarget(&endpoint_id) {
                if expected
                    .as_ref()
                    .is_some_and(|s| !activation.accepts_target_stamp(s))
                {
                    stale_navigator_notice(state, expected.as_ref());
                    return Ok(());
                }
                activation.navigator_scoped = expected.is_some();
                activation.tree_guard = expected
                    .as_ref()
                    .filter(|s| s.tree_target.is_some())
                    .cloned();
                activation.palette_command = expected.as_ref().and_then(|s| s.palette_command);
                let retarget_error = activation.retarget(target, endpoints).err();
                if let Some(error) = retarget_error {
                    rollback_endpoint_activation(state, endpoints, pending, error, false);
                }
            } else {
                // Once rollback starts, even a request for the original target is a new intent.
                // Retain it until restoration finishes; Local can instead abandon this handoff.
                let outcome = activation.supersede(endpoint_id, target, expected, endpoints);
                if let endpoint::ActivationRollback::Unavailable(message) = outcome {
                    *pending = None;
                    present_handoff_unavailable(state, message, None);
                }
            }
            return Ok(());
        }
    }
    let already_active = !replace_pending
        && !force
        && endpoints.active_id() == &endpoint_id
        && endpoints
            .connection(&endpoint_id)
            .is_some_and(|connection| connection.surface_active);
    if already_active {
        if let (Some(shell), Some(target)) = (state.shell.as_mut(), target) {
            let actions = shell.focus_endpoint_target(target, expected.as_ref());
            let (_, repaint) = dispatch_client_shell_actions(
                actions,
                endpoint_commands,
                endpoints,
                Some(shell),
                &mut state.detached_process_children,
                scheduled_activation,
            )?;
            if repaint {
                if let Some(frame) = shell.compose(state.reported_size.0, state.reported_size.1) {
                    state.present_frame(frame);
                }
            }
        }
        return Ok(());
    }
    let Some(shell) = state.shell.as_ref() else {
        return Ok(());
    };
    let resize = client_shell_resize_message(
        shell,
        state.reported_size.0,
        state.reported_size.1,
        state.reported_cell_size.0,
        state.reported_cell_size.1,
        state.pixel_mouse_available(),
    );
    match endpoint::PendingEndpointActivation::prepare(
        shell,
        endpoints,
        endpoint_id.clone(),
        target,
        resize,
        *next_surface_serial,
        now,
    )
    .and_then(|mut activation| {
        activation.navigator_scoped = expected.is_some();
        activation.tree_guard = expected
            .as_ref()
            .filter(|s| s.tree_target.is_some())
            .cloned();
        activation.palette_command = expected.as_ref().and_then(|s| s.palette_command);
        // Preserve the old transaction if Local fails preflight. After retiring it,
        // all send failures belong to the prepared replacement's rollback path.
        if replace_pending {
            if let Some(previous) = pending.take() {
                previous.abandon(endpoints);
            }
        }
        activation.start(endpoints)
    }) {
        Ok(activation) => install_pending_activation(
            state,
            endpoint_commands,
            pending,
            next_surface_serial,
            activation,
        ),
        Err(endpoint::ActivationBeginError::Preflight(error)) => {
            if let Some(shell) = state.shell.as_mut() {
                shell.receive_endpoint_unavailable(format!(
                    "{}: {error}",
                    shell.endpoint_label(&endpoint_id)
                ));
            }
        }
        Err(endpoint::ActivationBeginError::Partial { activation, error }) => {
            // A send error is not evidence that its peer did not observe the write. Freeze and
            // retain the lifecycle object before rollback so no source or target output can be
            // projected until one ownership path has been proved again.
            install_pending_activation(
                state,
                endpoint_commands,
                pending,
                next_surface_serial,
                *activation,
            );
            rollback_endpoint_activation(
                state,
                endpoints,
                pending,
                format!(
                    "{}: {error}",
                    state
                        .shell
                        .as_ref()
                        .map(|shell| shell.endpoint_label(&endpoint_id).to_owned())
                        .unwrap_or_else(|| format!("{endpoint_id:?}"))
                ),
                false,
            );
        }
    }
    Ok(())
}

pub(super) fn complete_endpoint_activation(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    pending: &mut Option<endpoint::PendingEndpointActivation>,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
) -> Result<Option<ClientLoopEvent>, ClientError> {
    let sync_endpoint = pending
        .as_ref()
        .and_then(endpoint::PendingEndpointActivation::presentation_sync_endpoint)
        .cloned();
    if let Some(endpoint_id) = sync_endpoint.as_ref() {
        state.replay_host_theme(endpoints, endpoint_id);
    }
    let completion = {
        let Some(activation) = pending.as_mut() else {
            return Ok(None);
        };
        let Some(shell) = state.shell.as_mut() else {
            return Ok(None);
        };
        match activation.complete(shell, endpoints) {
            Ok(completion) => completion,
            Err(error) => {
                shell.receive_endpoint_unavailable(error);
                return Ok(None);
            }
        }
    };

    if matches!(
        completion,
        endpoint::ActivationCompletion::AwaitingPresentationSync { .. }
    ) {
        // The coherent target frame can replace the frozen source now, but the registry keeps
        // pane input disabled until a second projection epoch has replayed host modes/effects.
        state.unfreeze_presentation();
        let (cleanup, frame) = {
            let shell = state.shell.as_mut().expect("checked client shell");
            (
                shell.take_pending_graphics_cleanup(),
                shell.compose(state.reported_size.0, state.reported_size.1),
            )
        };
        state.present_graphics(&cleanup);
        if let Some(frame) = frame {
            state.present_frame(frame);
        }
        return Ok(None);
    }
    if completion == endpoint::ActivationCompletion::AwaitingPresentationEffects {
        return Ok(None);
    }

    let _ = pending.take();
    endpoints.unfreeze_input();
    let successor = match completion {
        endpoint::ActivationCompletion::RestoredSource {
            error,
            successor: next,
            ..
        } => {
            if next.is_none() {
                if let Some(shell) = state.shell.as_mut() {
                    shell.receive_endpoint_unavailable(error);
                }
            }
            next
        }
        endpoint::ActivationCompletion::Activated => None,
        endpoint::ActivationCompletion::AwaitingPresentationSync { .. }
        | endpoint::ActivationCompletion::AwaitingPresentationEffects => unreachable!(),
    };
    state.unfreeze_presentation();
    if successor.is_none() {
        let active_endpoint = endpoints.active_id().clone();
        let cancelled =
            endpoint_commands.send_next(&active_endpoint, endpoints, state.shell.as_ref());
        if let Some(shell) = state.shell.as_mut() {
            for request_id in cancelled {
                shell.cancel_endpoint_request(&request_id);
            }
        }
    }
    let (cleanup, frame) = {
        let shell = state.shell.as_mut().expect("checked client shell");
        (
            shell.take_pending_graphics_cleanup(),
            shell.compose(state.reported_size.0, state.reported_size.1),
        )
    };
    state.present_graphics(&cleanup);
    if let Some(frame) = frame {
        state.present_frame(frame);
    }
    // A Local selection made while reconnecting is newer than this transaction's successor.
    if let Some(intent) = successor.filter(|_| state.deferred_local_activation.is_none()) {
        return Ok(Some(ClientLoopEvent::ActivateEndpoint {
            endpoint_id: intent.endpoint_id,
            expected: intent.expected,
            target: intent.target,
            force: true,
        }));
    }
    Ok(None)
}

pub(super) fn present_endpoint_connection_failure(
    state: &mut ClientState,
    endpoint_id: &endpoint::ClientEndpointId,
    status: endpoint::ClientEndpointStatus,
    message: String,
) {
    let active_failure = state
        .shell
        .as_ref()
        .is_some_and(|shell| shell.endpoint_is_active(endpoint_id));
    if active_failure {
        state.freeze_presentation();
    }
    let unavailable = state.shell.as_mut().and_then(|shell| {
        shell.set_endpoint_status(endpoint_id, status);
        shell.set_machine_diagnostic(endpoint_id, message.clone());
        let requested = shell.report_machine_retry(endpoint_id);
        (active_failure && status == endpoint::ClientEndpointStatus::Attention && !requested)
            .then(|| format!("{}: {message}", shell.endpoint_label(endpoint_id)))
    });
    if let Some(message) = unavailable {
        present_handoff_unavailable(state, message, Some(endpoint_id));
    } else if let Some(frame) = state
        .shell
        .as_mut()
        .and_then(|shell| shell.compose(state.reported_size.0, state.reported_size.1))
    {
        if active_failure {
            state.present_frozen_chrome(frame);
        } else {
            state.present_frame(frame);
        }
    }
}

pub(super) fn present_handoff_unavailable(
    state: &mut ClientState,
    message: String,
    machine: Option<&endpoint::ClientEndpointId>,
) {
    // An unavailable committed endpoint has no presentation lease. Keep all pane input and late
    // source output blocked, while allowing this client-owned chrome frame through the freeze.
    state.freeze_presentation();
    let frame = state.shell.as_mut().and_then(|shell| {
        if let Some(machine) = machine {
            shell.receive_machine_unavailable(machine, message);
        } else {
            shell.receive_endpoint_unavailable(message);
        }
        shell.compose(state.reported_size.0, state.reported_size.1)
    });
    if let Some(frame) = frame {
        state.present_frozen_chrome(frame);
    }
}

pub(super) fn rollback_endpoint_activation(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    pending: &mut Option<endpoint::PendingEndpointActivation>,
    error: String,
    source_release_rejected: bool,
) {
    let Some(activation) = pending.as_mut() else {
        return;
    };
    match activation.rollback(endpoints, error.clone(), source_release_rejected) {
        endpoint::ActivationRollback::Pending => state.freeze_presentation(),
        endpoint::ActivationRollback::Unavailable(message) => {
            *pending = None;
            // No endpoint has been proven safe to present. Keep pane input frozen, but render
            // the client-owned unavailable chrome rather than silently swallowing the error.
            present_handoff_unavailable(state, message, None);
        }
    }
}

pub(super) fn handle_endpoint_disconnect(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    supervisors: &mut endpoint::EndpointSupervisors,
    pending_activation: &mut Option<endpoint::PendingEndpointActivation>,
    endpoint_id: &endpoint::ClientEndpointId,
    generation: u64,
    now: std::time::Instant,
    notice: &str,
) -> bool {
    supervisors.disconnected(endpoint_id, generation, now);
    #[cfg(unix)]
    state.retire_endpoint_graphics(endpoint_id, generation);
    if pending_activation
        .as_ref()
        .is_some_and(|pending| pending.involves_endpoint(endpoint_id))
    {
        let outcome = pending_activation
            .as_mut()
            .expect("checked pending activation")
            .endpoint_disconnected(
                endpoints,
                endpoint_id,
                format!("endpoint connection was lost while activating {notice}"),
            );
        match outcome {
            endpoint::ActivationRollback::Pending => {}
            endpoint::ActivationRollback::Unavailable(error) => {
                *pending_activation = None;
                present_handoff_unavailable(state, error, None);
            }
        }
    }
    let endpoint_was_active = endpoints.active_id() == endpoint_id;
    let cancelled = endpoint_commands.disconnect(endpoint_id);
    let unavailable = state.shell.as_mut().and_then(|shell| {
        for request_id in cancelled {
            shell.cancel_endpoint_request(&request_id);
        }
        shell.mark_endpoint_disconnected(endpoint_id);
        endpoint_was_active.then(|| format!("{} {notice}", shell.endpoint_label(endpoint_id)))
    });
    if let Some(message) = unavailable {
        present_handoff_unavailable(state, message, Some(endpoint_id));
    } else if let Some(frame) = state
        .shell
        .as_mut()
        .and_then(|shell| shell.compose(state.reported_size.0, state.reported_size.1))
    {
        state.present_frame(frame);
    }
    endpoint_was_active
}

pub(super) fn handle_endpoint_attention(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    supervisors: &mut endpoint::EndpointSupervisors,
    pending_activation: &mut Option<endpoint::PendingEndpointActivation>,
    endpoint_id: &endpoint::ClientEndpointId,
    generation: u64,
    now: std::time::Instant,
    message: String,
) -> bool {
    endpoints.disconnect(endpoint_id);
    supervisors.record_status(
        endpoint_id,
        generation,
        endpoint::ClientEndpointStatus::Attention,
        now,
    );
    #[cfg(unix)]
    state.retire_endpoint_graphics(endpoint_id, generation);
    if pending_activation
        .as_ref()
        .is_some_and(|pending| pending.involves_endpoint(endpoint_id))
    {
        let outcome = pending_activation
            .as_mut()
            .expect("checked pending activation")
            .endpoint_disconnected(
                endpoints,
                endpoint_id,
                "endpoint reported attention while activating".into(),
            );
        if let endpoint::ActivationRollback::Unavailable(error) = outcome {
            *pending_activation = None;
            present_handoff_unavailable(state, error, None);
        }
    }
    let endpoint_was_active = endpoints.active_id() == endpoint_id;
    let cancelled = endpoint_commands.disconnect(endpoint_id);
    let unavailable = state.shell.as_mut().and_then(|shell| {
        for request_id in cancelled {
            shell.cancel_endpoint_request(&request_id);
        }
        shell.set_endpoint_status(endpoint_id, endpoint::ClientEndpointStatus::Attention);
        shell.set_machine_diagnostic(endpoint_id, message.clone());
        endpoint_was_active.then(|| format!("{}: {message}", shell.endpoint_label(endpoint_id)))
    });
    if let Some(message) = unavailable {
        present_handoff_unavailable(state, message, Some(endpoint_id));
    } else if let Some(frame) = state
        .shell
        .as_mut()
        .and_then(|shell| shell.compose(state.reported_size.0, state.reported_size.1))
    {
        state.present_frame(frame);
    }
    endpoint_was_active
}

pub(super) fn install_client_shell_snapshot(
    state: &mut ClientState,
    endpoint_id: &endpoint::ClientEndpointId,
    snapshot: crate::protocol::endpoint::EndpointSnapshot,
    projection_pending: bool,
    endpoints: &mut endpoint::EndpointRegistry,
    prefix_input_source: &mut impl crate::platform::PrefixInputSource,
) -> Result<(), ClientError> {
    let Some(connection) = endpoints.connection(endpoint_id) else {
        return Ok(());
    };
    let generation = connection.generation;
    let project_snapshot =
        !projection_pending && endpoints.active_id() == endpoint_id && connection.surface_active;
    let pixel_mouse_available = state.pixel_mouse_available();
    let (composed, resize, graphics_cleanup) = if let Some(shell) = &mut state.shell {
        let waits_for_selected_surface = projection_pending
            || (endpoints.active_id() == endpoint_id
                && !project_snapshot
                && shell.has_presented_surface());
        let previous_size = shell.surface_size(state.reported_size.0, state.reported_size.1);
        if !waits_for_selected_surface {
            shell.set_endpoint_status(endpoint_id, endpoint::ClientEndpointStatus::Online);
        }
        shell.install_endpoint_snapshot(endpoint_id, generation, snapshot, project_snapshot);
        let graphics_cleanup = shell.take_pending_graphics_cleanup();
        let next_size = shell.surface_size(state.reported_size.0, state.reported_size.1);
        (
            shell.compose(state.reported_size.0, state.reported_size.1),
            (previous_size != next_size).then(|| {
                client_shell_resize_message(
                    shell,
                    state.reported_size.0,
                    state.reported_size.1,
                    state.reported_cell_size.0,
                    state.reported_cell_size.1,
                    pixel_mouse_available,
                )
            }),
            graphics_cleanup,
        )
    } else {
        (None, None, Vec::new())
    };
    apply_client_shell_input_source_changes(state, prefix_input_source);
    state.present_graphics(&graphics_cleanup);
    if let Some(resize) = resize {
        endpoints.send_to(endpoint_id, &resize);
    }
    if let Some(frame) = composed {
        if projection_pending {
            state.present_frame(frame);
        } else {
            state.present_frozen_chrome(frame);
        }
    }
    Ok(())
}

pub(super) fn finish_client_shell_input(
    state: &mut ClientState,
    outcome: shell::ClientShellInput,
    frame: Option<super::frame_output::ComposedFrame>,
    endpoints: &mut endpoint::EndpointRegistry,
    pending_activation: &mut Option<endpoint::PendingEndpointActivation>,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    prefix_input_source: &mut impl crate::platform::PrefixInputSource,
    scheduled_activation: &mut Option<ClientLoopEvent>,
) -> Result<bool, ClientError> {
    apply_client_shell_input_source_changes(state, prefix_input_source);
    if outcome.detach {
        let _ = write_to_server(endpoints, &ClientMessage::Detach);
        return Ok(true);
    }
    if outcome.resize {
        let shell = state.shell.as_ref().expect("shell mode remains active");
        let resize = client_shell_resize_message(
            shell,
            state.reported_size.0,
            state.reported_size.1,
            state.reported_cell_size.0,
            state.reported_cell_size.1,
            state.pixel_mouse_available(),
        );
        if let Some(activation) = pending_activation.as_mut() {
            if let Err(error) = activation.update_resize(resize, endpoints) {
                rollback_endpoint_activation(state, endpoints, pending_activation, error, false);
            }
        } else {
            let _ = write_to_server(endpoints, &resize);
        }
    }
    #[cfg(not(windows))]
    if outcome.query_host_appearance {
        query_host_terminal_appearance();
    }
    if outcome.query_host_theme {
        query_host_terminal_theme();
    }
    sync_client_shell_keyboard_report_all(state)?;
    let (replay, dispatch_repaint) = dispatch_client_shell_actions(
        outcome.actions,
        endpoint_commands,
        endpoints,
        state.shell.as_mut(),
        &mut state.detached_process_children,
        scheduled_activation,
    )?;
    let frame = if dispatch_repaint {
        state
            .shell
            .as_mut()
            .and_then(|shell| shell.compose(state.reported_size.0, state.reported_size.1))
    } else {
        frame
    };
    debug_assert!(
        replay.is_empty(),
        "mouse replay only follows endpoint results"
    );
    let active_endpoint_online = state
        .shell
        .as_ref()
        .is_none_or(|shell| shell.endpoint_is_online(endpoints.active_id()))
        && endpoints.active_surface_available();
    let mut says = false;
    // What is dropped here takes the rest of its line along, also for another program.
    let mut dropped_line = None;
    for request in outcome.requests {
        if let ClientMessage::ClientShellHostTheme { update } = &request {
            state.record_host_theme_update(update);
            if let Some(activation) = pending_activation.as_mut() {
                if let Err(error) = activation.update_host_theme(update.clone(), endpoints) {
                    rollback_endpoint_activation(
                        state,
                        endpoints,
                        pending_activation,
                        error,
                        false,
                    );
                }
                continue;
            }
            if endpoints.active_surface_available() {
                write_to_server(endpoints, &request).map_err(ClientError::ConnectionLost)?;
            }
            continue;
        }
        // Host focus belongs to a pending target even when the source has gone offline or has
        // already had its surface revoked. Route it before the ordinary source-online gate.
        if let ClientMessage::ClientShellFocus { focused } = request {
            if let Some(activation) = pending_activation.as_mut() {
                if let Err(error) = activation.update_host_focus(focused, endpoints) {
                    rollback_endpoint_activation(
                        state,
                        endpoints,
                        pending_activation,
                        error,
                        false,
                    );
                }
                continue;
            }
            if active_endpoint_online {
                write_to_server(endpoints, &ClientMessage::ClientShellFocus { focused })
                    .map_err(ClientError::ConnectionLost)?;
            }
            continue;
        }
        // Pane input and non-focus host effects do not cross the frozen handoff boundary.
        let arrives = active_endpoint_online && pending_activation.is_none();
        let now = std::time::Instant::now();
        let sent = match state.shell.as_mut() {
            Some(shell) => {
                let is_open = pending_activation.is_none();
                send_far(shell, endpoints, request, is_open, &mut dropped_line, now)
            }
            None => Sent::Front(request),
        };
        let request = match sent {
            Sent::Far { to, is_told } => {
                says |= is_told;
                if let Some(machine) = to {
                    tell_tab_used(state, endpoints, &machine, now);
                }
                continue;
            }
            Sent::Front(request) => request,
        };
        let active = endpoints.active_id().clone();
        if let Some(shell) = state.shell.as_mut().filter(|_| pending_activation.is_none()) {
            says |= shell.note_typing(&active, what_is_typed(&request), active_endpoint_online);
        }
        let Some(request) = without_dropped_line(&mut dropped_line, request, arrives, now)
        else {
            continue;
        };
        if endpoints.send(&request) != endpoint::EndpointSendOutcome::Sent {
            let typed = what_is_typed(&request);
            without_dropped_line(&mut dropped_line, request, false, now);
            if let Some(shell) = state.shell.as_mut() {
                says |= shell.note_typing(&active, typed, false);
            }
            continue;
        }
        tell_tab_used(state, endpoints, &active, now);
    }
    if let (Some(shell), Some(_)) = (state.shell.as_mut(), dropped_line) {
        shell.line_is_lost(std::time::Instant::now());
    }
    let (cols, rows) = state.reported_size;
    let notice = state.shell.as_mut().filter(|_| says).and_then(|shell| shell.compose(cols, rows));
    if let Some(frame) = notice.or(frame) {
        if pending_activation.is_some() {
            state.present_frame(frame);
        } else {
            state.present_frozen_chrome(frame);
        }
    }
    Ok(false)
}

/// What became of something that a person typed, pasted or dropped.
pub(super) enum Sent {
    /// It is for the machine in front.
    Front(ClientMessage),
    /// It was for a far place. The machine got it if it is named. Without one it is dropped, and
    /// `is_told` is whether a notice says so now.
    Far { to: Option<endpoint::ClientEndpointId>, is_told: bool },
}

/// Sends input for a program of another machine there, if that one gets it now. Otherwise nobody
/// does, and the rest of its line is dropped too.
pub(super) fn send_far(
    shell: &mut shell::ClientShellState,
    endpoints: &mut endpoint::EndpointRegistry,
    mut request: ClientMessage,
    is_open: bool,
    dropped_line: &mut Option<std::time::Instant>,
    now: std::time::Instant,
) -> Sent {
    let Some(far) = shell.far_input(&mut request) else {
        return Sent::Front(request);
    };
    let typed = what_is_typed(&request);
    let Some((machine, pane)) = far.to else {
        without_dropped_line(dropped_line, request, false, now);
        return Sent::Far { to: None, is_told: typed.is_some() && shell.far_is_empty() };
    };
    let generation = endpoints.connection(&machine).map(|connection| connection.generation);
    let takes = generation.is_some_and(|generation| shell.far_takes_keys(&machine, generation, pane.as_deref()));
    let request = without_dropped_line(dropped_line, request, is_open && takes, now);
    let mut is_there = generation.is_some();
    let mut to = None;
    if let Some(request) = request {
        if endpoints.send_to(&machine, &request) == endpoint::EndpointSendOutcome::Sent {
            to = Some(machine.clone());
        } else {
            without_dropped_line(dropped_line, request, false, now);
            is_there = false;
        }
    }
    let is_told = match typed {
        Some(_) if is_there => {
            shell.far_is_early(&machine, !takes) | (takes && shell.note_typing(&machine, typed, true))
        }
        _ => shell.note_typing(&machine, typed, is_there),
    };
    Sent::Far { to, is_told }
}

/// Whoever uses one part of a tab uses all of it: each of its programs gets its size here.
fn tell_tab_used(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    by: &endpoint::ClientEndpointId,
    now: std::time::Instant,
) {
    let messages = state.shell.as_mut().map(|shell| shell.tell_tab_used(by, now));
    for (machine, message) in messages.into_iter().flatten() {
        endpoints.send_to(&machine, &message);
    }
}

/// The request as it goes to the machine, if it `arrives` there. When typing was dropped, the rest
/// of its line goes too: an Enter alone could run something.
fn without_dropped_line(
    dropped: &mut Option<std::time::Instant>,
    mut request: ClientMessage,
    arrives: bool,
    now: std::time::Instant,
) -> Option<ClientMessage> {
    let mut open = dropped.is_some_and(|last| now - last <= crate::core::PAUSE);
    let (ClientMessage::ClientShellPaneInput { events, .. }
    | ClientMessage::ClientShellPopupInput { events, .. }) = &mut request
    else {
        // A picture or a file is a part of the line.
        open |= !arrives;
        *dropped = open.then_some(now);
        return (!open).then_some(request);
    };
    events.retain(|event| match types(event) {
        Typed::Nothing => arrives,
        Typed::Line => !std::mem::take(&mut open) && arrives,
        Typed::Part => {
            open |= !arrives;
            !open
        }
    });
    *dropped = if !open { None } else { Some(now) };
    (!events.is_empty()).then_some(request)
}

/// Whether this has keys, and whether that is only an Enter.
fn what_is_typed(request: &ClientMessage) -> Option<shell::Keys> {
    use crate::protocol::{ClientKeyCode as Code, ClientPaneInputEvent as Event};
    let (ClientMessage::ClientShellPaneInput { events, .. }
    | ClientMessage::ClientShellPopupInput { events, .. }) = request
    else {
        let is_brought = matches!(
            request,
            ClientMessage::ClipboardImage { .. } | ClientMessage::DroppedFiles { .. }
        );
        return is_brought.then_some(shell::Keys::Any);
    };
    let mut keys = events.iter().filter(|event| !matches!(types(event), Typed::Nothing)).peekable();
    keys.peek()?;
    let is_enter = keys.all(|event| matches!(event, Event::Key { code: Code::Enter, .. }));
    Some(if is_enter { shell::Keys::Enter } else { shell::Keys::Any })
}

enum Typed {
    Nothing,
    /// Something of a line.
    Part,
    /// The end of one.
    Line,
}

fn types(event: &crate::protocol::ClientPaneInputEvent) -> Typed {
    use crate::protocol::{ClientKeyCode as Code, ClientKeyKind, ClientPaneInputEvent as Event};
    const CONTROL: u8 = crossterm::event::KeyModifiers::CONTROL.bits();
    match event {
        Event::Mouse { .. } => Typed::Nothing,
        Event::Key { kind, .. } if *kind == ClientKeyKind::Release => Typed::Nothing,
        Event::Key {
            code: Code::Enter, ..
        } => Typed::Line,
        Event::Key {
            code: Code::Char('c'),
            modifiers,
            ..
        } if modifiers & CONTROL != 0 => Typed::Line,
        Event::Key { .. } | Event::TextCommit(_) | Event::Paste(_) => Typed::Part,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine goes away and comes back in the middle of a line.
    #[test]
    fn of_a_line_that_was_dropped_no_part_arrives_later() {
        use crate::protocol::{
            ClientKeyCode as Code, ClientKeyKind, ClientPaneInputEvent as Event,
        };
        let key = |code: Code| Event::Key {
            code,
            modifiers: 0,
            kind: ClientKeyKind::Press,
            repeat_count: 1,
            shifted_codepoint: None,
            generated_text: None,
            tracks_release: false,
            physical_key_id: None,
            windows_record: None,
        };
        let text = |text: &str| {
            let keys = text.chars().map(|one| match one {
                '\r' => key(Code::Enter),
                one => key(Code::Char(one)),
            });
            keys.collect::<Vec<_>>()
        };
        let begun = std::time::Instant::now();
        let mut dropped = None;
        let mut types = |typed: &str, arrives, after_ms| {
            let request = ClientMessage::ClientShellPaneInput {
                pane_id: "w1:p1".into(),
                events: text(typed),
            };
            let now = begun + std::time::Duration::from_millis(after_ms);
            match without_dropped_line(&mut dropped, request, arrives, now) {
                Some(ClientMessage::ClientShellPaneInput { events, .. }) => events,
                None => Vec::new(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(types("ls\rab", true, 0), text("ls\rab"));
        assert_eq!(types("cd", false, 10), []);
        assert_eq!(types("ef", true, 20), [], "still the same line");
        assert_eq!(types("\r", true, 30), [], "an Enter alone runs something");
        assert_eq!(types("ls\r", true, 40), text("ls\r"));

        assert_eq!(types("x\r", false, 50), []);
        assert_eq!(types("ls", true, 60), text("ls"), "that line had ended");
        assert_eq!(types("x", false, 70), []);
        assert_eq!(types("y\rls\r", true, 80), text("ls\r"));
        assert_eq!(types("x", false, 90), []);
        assert_eq!(types("ls", true, 1200), text("ls"), "a person began again");
    }

    #[test]
    fn host_color_reaches_server_before_first_snapshot() {
        #[derive(Clone)]
        struct Capture(std::sync::Arc<std::sync::Mutex<Vec<ClientMessage>>>);

        impl endpoint::EndpointTransport for Capture {
            fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
                self.0.lock().unwrap().push(message.clone());
                Ok(())
            }
        }

        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut endpoints = endpoint::EndpointRegistry::new(
            Capture(sent.clone()),
            1,
            endpoint::EndpointNegotiation::new(Vec::new(), Vec::new()),
        );
        let mut state = ClientState::test_new();
        assert!(!state
            .shell
            .as_ref()
            .unwrap()
            .endpoint_is_online(&endpoint::ClientEndpointId::Local));
        let outcome = state.shell.as_mut().unwrap().handle_raw_events(vec![
            crate::raw_input::RawInputEvent::HostDefaultColor {
                kind: crate::terminal_theme::DefaultColorKind::Background,
                color: crate::terminal_theme::RgbColor {
                    r: 0x11,
                    g: 0x22,
                    b: 0x33,
                },
            },
        ]);
        let mut pending_activation = None;
        let mut endpoint_commands = endpoint_commands::EndpointCommands::default();
        let mut prefix_input_source = crate::platform::RealPrefixInputSource::default();
        let mut scheduled_activation = None;
        finish_client_shell_input(
            &mut state,
            outcome,
            None,
            &mut endpoints,
            &mut pending_activation,
            &mut endpoint_commands,
            &mut prefix_input_source,
            &mut scheduled_activation,
        )
        .unwrap();

        assert_eq!(
            *sent.lock().unwrap(),
            vec![ClientMessage::ClientShellHostTheme {
                update: crate::protocol::ClientHostThemeUpdate::DefaultColor {
                    kind: crate::protocol::ClientHostDefaultColorKind::Background,
                    color: crate::protocol::ClientHostColor {
                        r: 0x11,
                        g: 0x22,
                        b: 0x33,
                    },
                },
            }]
        );

        let local = endpoint::ClientEndpointId::Local;
        assert!(endpoints.set_surface_active(&local, false));
        let outcome = state.shell.as_mut().unwrap().handle_raw_events(vec![
            crate::raw_input::RawInputEvent::HostDefaultColor {
                kind: crate::terminal_theme::DefaultColorKind::Foreground,
                color: crate::terminal_theme::RgbColor { r: 4, g: 5, b: 6 },
            },
        ]);
        finish_client_shell_input(
            &mut state,
            outcome,
            None,
            &mut endpoints,
            &mut pending_activation,
            &mut endpoint_commands,
            &mut prefix_input_source,
            &mut scheduled_activation,
        )
        .unwrap();
        assert_eq!(sent.lock().unwrap().len(), 1);

        assert!(endpoints.set_surface_active(&local, true));
        state.replay_host_theme(&mut endpoints, &local);
        let messages = sent.lock().unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[1], messages[0]);
        assert_eq!(
            messages[2],
            ClientMessage::ClientShellHostTheme {
                update: crate::protocol::ClientHostThemeUpdate::DefaultColor {
                    kind: crate::protocol::ClientHostDefaultColorKind::Foreground,
                    color: crate::protocol::ClientHostColor { r: 4, g: 5, b: 6 },
                },
            }
        );
    }
}
