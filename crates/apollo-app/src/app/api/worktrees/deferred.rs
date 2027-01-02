use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::api::schema::{
    EventData, EventEnvelope, EventKind, Method, PaneTarget, Request, ResponseResult, WorktreeCreateParams,
    WorktreeRemoveParams,
};
use crate::app::actions::PaneStateUpdate;
use crate::app::App;
use crate::events::{ApiWorktreeAddRequest, ApiWorktreeRemoveRequest, AppEvent, WorktreeTurn};
use crate::layout::PaneId;
use crate::place::place;
use crate::shared::sync::SystemClock;

use super::super::responses::{encode_error, encode_success};
use super::lease::{NotTaken, RepositoryLease};
use super::{absolute_user_path, ask_git, git_space, ApiFailure, WorktreeSource};

impl App {
    pub(crate) fn handle_deferred_worktree_api_request(
        &mut self,
        request: Request,
        respond_to: std::sync::mpsc::Sender<String>,
        client_local: bool,
    ) -> bool {
        match request.method {
            Method::WorktreeList(_) | Method::WorktreeOpen(_) => {
                self.start_api_worktree_read(request, respond_to, client_local);
                true
            }
            Method::WorktreeCreate(_) | Method::WorktreeRemove(_) => {
                self.ask_for_worktree_change(request, respond_to);
                true
            }
            _ => false,
        }
    }

    /// On another machine git is asked first, away from the thread that draws.
    fn ask_for_worktree_change(
        &mut self,
        request: Request,
        respond_to: std::sync::mpsc::Sender<String>,
    ) {
        let folder = match &request.method {
            Method::WorktreeCreate(params) => params.cwd.as_deref(),
            _ => None,
        };
        let folder = folder
            .and_then(|folder| absolute_user_path(folder).ok())
            .filter(|_| !place().is_here());
        let others = self.unknown_git_folders();
        if folder.is_none() && others.is_empty() {
            return self.wait_for_worktree_turn(request, respond_to);
        }
        let event_tx = self.event_tx.clone();
        let spawned = crate::thread_spawn::spawn_named_with(
            "apollo-worktree-ask",
            (request, respond_to),
            move |(request, respond_to)| match ask_git(folder, &others) {
                Ok(()) => {
                    let asked = AppEvent::WorktreeAsked(Box::new((request, respond_to)));
                    let _ = event_tx.blocking_send(asked);
                }
                Err(failure) => Self::send_api_response(respond_to, failure.answer(request.id)),
            },
        );
        if let Err(((request, respond_to), err)) = spawned {
            let failure = worktree_failure(&request.method, err.to_string());
            Self::send_api_response(respond_to, failure.answer(request.id));
        }
    }

    /// Lets one process after the other work on a repository.
    pub(crate) fn wait_for_worktree_turn(
        &mut self,
        mut request: Request,
        respond_to: std::sync::mpsc::Sender<String>,
    ) {
        if let Method::WorktreeCreate(params) = &mut request.method {
            params.branch.get_or_insert_with(|| {
                let seed = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|duration| duration.as_micros().min(u128::from(u64::MAX)) as u64)
                    .unwrap_or(0);
                crate::worktree::generated_branch_slug(seed)
            });
        }
        let (Some(store), Some(me)) = (self.store(), self.my_name()) else {
            return self.start_api_worktree_change(request, respond_to, None);
        };
        // A place in the list, or what is in front, can mean another workspace after the wait.
        let about = match &mut request.method {
            Method::WorktreeCreate(params) => self.worktree_create_target(params).map(|target| {
                if let Some(ws_idx) = target.source.workspace_idx.filter(|_| params.cwd.is_none()) {
                    params.workspace_id = Some(self.public_workspace_id(ws_idx));
                }
                WorktreeSubject {
                    repo_key: target.source.repo_key,
                    repo_root: target.source.source_repo_root,
                    checkout: target.checkout_path,
                }
            }),
            Method::WorktreeRemove(params) => {
                self.worktree_remove_target(params, None).map(|(ws_idx, space)| {
                    params.workspace_id = self.public_workspace_id(ws_idx);
                    WorktreeSubject::of(&space)
                })
            }
            _ => return,
        };
        let about = match about {
            Ok(about) => about,
            Err(err) => return Self::send_api_response(respond_to, err.answer(request.id)),
        };
        let me = format!("{me}-{}", self.next_api_worktree_operation_id());
        let event_tx = self.event_tx.clone();
        let spawned = crate::thread_spawn::spawn_named_with(
            "apollo-worktree-turn",
            (request, respond_to),
            move |(request, respond_to)| {
                let clock = Arc::new(SystemClock);
                let checkout = crate::worktree::canonical_or_original(&about.checkout);
                let place_of_branch = checkout.clone();
                let trust = match &request.method {
                    Method::WorktreeCreate(params) => params.trust_repository,
                    Method::WorktreeRemove(params) => params.trust_repository,
                    _ => false,
                };
                // Nothing ends or waits for a repository that doesn't answer.
                let turn = crate::worktree::repository_answers(&about.repo_root, trust)
                    .map_err(NotTaken::Failed)
                    .and_then(|()| {
                        // Its branch belongs to the answer.
                        let _ = ask_git(Some(place_of_branch), &[]);
                        RepositoryLease::take(store, clock, &about.repo_key, &me, &checkout)
                    });
                let failure = match turn {
                    Ok(lease) => {
                        let _ = event_tx.blocking_send(AppEvent::WorktreeTurn(Box::new(
                            WorktreeTurn {
                                request,
                                respond_to,
                                about,
                                lease,
                            },
                        )));
                        return;
                    }
                    Err(NotTaken::InProgress) => operation_in_progress(),
                    Err(NotTaken::Failed(why)) => worktree_failure(&request.method, why),
                };
                Self::send_api_response(respond_to, failure.answer(request.id));
            },
        );
        if let Err(((request, respond_to), err)) = spawned {
            let failure = worktree_failure(&request.method, err.to_string());
            Self::send_api_response(respond_to, failure.answer(request.id));
        }
    }

    pub(crate) fn handle_worktree_turn(&mut self, turn: WorktreeTurn) {
        let (request, respond_to) = (turn.request, turn.respond_to);
        // The one before may have changed what this one is about.
        if let Err(error) = self.follow_layout() {
            crate::logging::failing!(
                "layout",
                "cannot follow the layout: {}",
                crate::logging::known(&error)
            );
        }
        let turn = Some((turn.about, turn.lease));
        self.start_api_worktree_change(request, respond_to, turn);
    }

    fn start_api_worktree_change(
        &mut self,
        request: Request,
        respond_to: std::sync::mpsc::Sender<String>,
        turn: Option<(WorktreeSubject, RepositoryLease)>,
    ) {
        match request.method {
            Method::WorktreeCreate(params) => {
                self.start_api_worktree_create(request.id, params, respond_to, turn);
            }
            Method::WorktreeRemove(params) => {
                self.start_api_worktree_remove(request.id, params, respond_to, turn);
            }
            _ => {}
        }
    }

    fn send_api_response(respond_to: std::sync::mpsc::Sender<String>, response: String) {
        let _ = respond_to.send(response);
    }

    fn next_api_worktree_operation_id(&mut self) -> u64 {
        let id = self.next_api_worktree_operation_id;
        self.next_api_worktree_operation_id = self.next_api_worktree_operation_id.saturating_add(1);
        id
    }

    fn api_create_source_workspace_idx(&self, api: &ApiWorktreeAddRequest) -> Option<usize> {
        let Some(source_workspace_id) = api.source_workspace_id.as_ref() else {
            return self.find_parent_workspace_by_key(&api.repo_key);
        };
        let Some(ws_idx) = self
            .state
            .workspaces
            .iter()
            .position(|ws| &ws.id == source_workspace_id)
        else {
            return self.find_parent_workspace_by_key(&api.repo_key);
        };
        let workspace = &self.state.workspaces[ws_idx];
        if let Some(expected) = api.source_existing_membership.as_ref() {
            if workspace.worktree_space() == Some(expected) {
                return Some(ws_idx);
            }
            return self.find_parent_workspace_by_key(&api.repo_key);
        }

        if let Some(current) = workspace.worktree_space() {
            let expected = crate::workspace::WorktreeSpaceMembership {
                key: api.repo_key.clone(),
                label: api.repo_name.clone(),
                repo_root: api.source_repo_root.clone(),
                checkout_path: api.source_checkout_path.clone(),
                is_linked_worktree: false,
            };
            if current == &expected {
                return Some(ws_idx);
            }
            return self.find_parent_workspace_by_key(&api.repo_key);
        }
        let git_space = workspace.git_space().cloned().or_else(|| {
            workspace
                .resolved_identity_cwd_from(&self.state.terminals, &self.terminal_runtimes)
                .and_then(|folder| git_space(&folder).ok().flatten())
        });
        if git_space.is_some_and(|space| {
            !space.is_linked_worktree
                && space.key == api.repo_key
                && crate::worktree::canonical_or_original(&space.repo_root)
                    == crate::worktree::canonical_or_original(&api.source_repo_root)
        }) {
            Some(ws_idx)
        } else {
            self.find_parent_workspace_by_key(&api.repo_key)
        }
    }

    /// What a request to create a worktree is about, or why it can't be done.
    fn worktree_create_target(
        &mut self,
        params: &WorktreeCreateParams,
    ) -> Result<CreateTarget, ApiFailure> {
        let branch = params.branch.as_deref().unwrap_or_default().trim().to_string();
        if branch.is_empty() {
            return Err(ApiFailure::new("invalid_request", "branch is required"));
        }
        let source = self.resolve_worktree_source(params.workspace_id.clone(), params.cwd.clone())?;
        let checkout_path = match &params.path {
            Some(path) => absolute_user_path(path)?,
            None => crate::worktree::default_checkout_path(
                &self.state.worktree_directory,
                &source.repo_name,
                &branch,
            ),
        };
        let checkout_key = crate::worktree::canonical_or_original(&checkout_path);
        if self
            .pending_api_worktree_creates
            .contains_key(&checkout_key)
            || self
                .pending_api_worktree_remove_paths
                .contains_key(&checkout_key)
        {
            return Err(operation_in_progress());
        }
        Ok(CreateTarget {
            source,
            branch,
            checkout_path,
            checkout_key,
        })
    }

    fn start_api_worktree_create(
        &mut self,
        id: String,
        params: WorktreeCreateParams,
        respond_to: std::sync::mpsc::Sender<String>,
        turn: Option<(WorktreeSubject, RepositoryLease)>,
    ) {
        let (about, lease) = turn.unzip();
        let target = self.worktree_create_target(&params).and_then(|target| {
            let same = about.is_none_or(|about| {
                about.repo_key == target.source.repo_key
                    && about.checkout == target.checkout_path
            });
            same.then_some(target).ok_or_else(changed_meanwhile)
        });
        let target = match target {
            Ok(target) => target,
            Err(err) => return Self::send_api_response(respond_to, err.answer(id)),
        };
        let CreateTarget {
            source,
            branch,
            checkout_path,
            checkout_key,
        } = target;
        let base = params.base.unwrap_or_else(|| "HEAD".into());
        let operation_id = self.next_api_worktree_operation_id();
        self.pending_api_worktree_creates
            .insert(checkout_key.clone(), operation_id);

        let parent_dir = place().parent(&checkout_path);
        let source_workspace_id = source
            .workspace_idx
            .and_then(|idx| self.state.workspaces.get(idx).map(|ws| ws.id.clone()));
        let source_existing_membership = source_workspace_id.as_ref().and_then(|workspace_id| {
            self.state
                .workspaces
                .iter()
                .find(|ws| &ws.id == workspace_id)
                .and_then(|ws| ws.worktree_space().cloned())
        });
        let api_request = ApiWorktreeAddRequest {
            id,
            operation_id,
            checkout_key,
            source_workspace_id,
            source_existing_membership,
            source_checkout_path: source.source_checkout_path,
            source_repo_root: source.source_repo_root,
            repo_key: source.repo_key,
            repo_name: source.repo_name,
            label: params.label,
            focus: params.focus,
            respond_to,
            lease,
        };
        let source_checkout_path = api_request.source_checkout_path.clone();
        let event_tx = self.event_tx.clone();
        let finished = crate::events::WorktreeAddResult {
            path: checkout_path,
            api_request: Some(api_request),
            result: Ok(()),
        };
        let spawned = crate::thread_spawn::spawn_named_with(
            "apollo-worktree-add",
            finished,
            move |mut finished| {
                finished.result = if let Some(parent_dir) = parent_dir {
                    place().make_folder(&parent_dir).map_err(|err| err.to_string())
                } else {
                    Ok(())
                }
                .and_then(|()| {
                    crate::worktree::run_worktree_add_command(
                        &source_checkout_path,
                        &finished.path,
                        &branch,
                        &base,
                        params.trust_repository,
                    )
                });
                if finished.result.is_ok() {
                    let _ = ask_git(Some(finished.path.clone()), &[]);
                    finished.path = crate::workspace::checkout_root(&finished.path);
                }
                let _ = event_tx.blocking_send(AppEvent::WorktreeAddFinished(Box::new(finished)));
            },
        );
        if let Err((mut finished, err)) = spawned {
            finished.result = Err(format!("could not start worktree creation: {err}"));
            self.queue_worktree_spawn_failure(AppEvent::WorktreeAddFinished(Box::new(finished)));
        }
    }

    /// Reports a worker that never started through the normal completion path,
    /// so pending-operation and runtime cleanup stay in one place.
    fn queue_worktree_spawn_failure(&self, finished: AppEvent) {
        tracing::error!("cannot start a thread for a worktree");
        match self.event_tx.try_send(finished) {
            Ok(()) => {}
            // The event loop drains this channel, so wait for room on a task
            // instead of dropping the only completion for this request.
            Err(tokio::sync::mpsc::error::TrySendError::Full(finished)) => {
                let event_tx = self.event_tx.clone();
                tokio::spawn(async move {
                    let _ = event_tx.send(finished).await;
                });
            }
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {}
        }
    }

    /// The workspace and the checkout that a request to remove a worktree is about, or why it
    /// can't be done. After a wait it must still be `about` the same checkout.
    fn worktree_remove_target(
        &self,
        params: &WorktreeRemoveParams,
        about: Option<&WorktreeSubject>,
    ) -> Result<(usize, crate::workspace::WorktreeSpaceMembership), ApiFailure> {
        let ws_idx = self
            .parse_workspace_id(&params.workspace_id)
            .ok_or_else(|| {
                ApiFailure::new(
                    "workspace_not_found",
                    format!("workspace {} not found", params.workspace_id),
                )
            })?;
        let Some(space) = self
            .state
            .workspaces
            .get(ws_idx)
            .and_then(|ws| ws.worktree_space().cloned())
        else {
            return Err(ApiFailure::new(
                "not_linked_worktree",
                "workspace is not a Apollo-managed worktree checkout",
            ));
        };
        if !space.is_linked_worktree {
            return Err(ApiFailure::new(
                "not_linked_worktree",
                "workspace is not a linked worktree checkout",
            ));
        }
        if about.is_some_and(|about| *about != WorktreeSubject::of(&space)) {
            return Err(changed_meanwhile());
        }
        let checkout_key = crate::worktree::canonical_or_original(&space.checkout_path);
        if self
            .pending_api_worktree_removes
            .contains_key(&self.state.workspaces[ws_idx].id)
            || self
                .pending_api_worktree_remove_paths
                .contains_key(&checkout_key)
            || self
                .pending_api_worktree_creates
                .contains_key(&checkout_key)
            || self
                .state
                .pane_ids_for_workspace(ws_idx)
                .iter()
                .any(|pane_id| {
                    self.pending_worktree_remove_runtime_restores
                        .contains_key(pane_id)
                })
        {
            return Err(operation_in_progress());
        }
        Ok((ws_idx, space))
    }

    /// Everything in the workspace has to be what was read before the yes, in each round anew.
    fn may_end_with_checkout(&mut self, params: &WorktreeRemoveParams, ws_idx: usize) -> Result<(), ApiFailure> {
        if let Some(why) = self.beyond_limit(&Method::WorktreeRemove(params.clone())) {
            return Err(ApiFailure::new("not_named", why));
        }
        let Some(approved) = &params.approved else { return Ok(()) };
        let until = std::time::Instant::now() + super::super::LOOK_FOR_AGENTS;
        let panes = self.state.pane_ids_for_workspace(ws_idx);
        let programs = panes.into_iter().filter_map(|pane| self.state.terminal_id_for_pane(ws_idx, pane));
        let mut programs = programs.filter(|id| !id.is_showing()).collect::<Vec<_>>().into_iter();
        let is_known = programs.all(|id| self.is_approved(id.as_str(), approved, until));
        let starts = self.starts_in(&Method::WorktreeRemove(WorktreeRemoveParams {
            workspace_id: self.public_workspace_id(ws_idx),
            ..params.clone()
        }));
        if is_known && starts.iter().all(|start| approved.starts.contains(start)) {
            return Ok(());
        }
        Err(ApiFailure::new("worktree_changed", "something else runs in the worktree now"))
    }

    fn start_api_worktree_remove(
        &mut self,
        id: String,
        params: WorktreeRemoveParams,
        respond_to: std::sync::mpsc::Sender<String>,
        turn: Option<(WorktreeSubject, RepositoryLease)>,
    ) {
        let (about, lease) = turn.unzip();
        let about = about.as_ref();
        // After the in-flight check: a running removal makes the checkout look dirty.
        let looks = !params.force && crate::place::place().facts().is_windows();
        if let (true, Ok((_, space))) = (looks, self.worktree_remove_target(&params, about)) {
            if crate::worktree::checkout_has_dirty_files(
                &space.checkout_path,
                params.trust_repository,
            )
            .unwrap_or(false)
            {
                Self::send_api_response(
                    respond_to,
                    encode_error(
                        id,
                        "dirty_worktree_requires_force",
                        crate::worktree::worktree_dirty_remove_message(&space.checkout_path),
                    ),
                );
                return;
            }
        }

        let ends =
            Self::should_shutdown_workspace_terminal_runtimes_for_worktree_remove(params.force);
        let (ended, all_ended) = std::sync::mpsc::channel();
        let (mut shutdown_panes, mut notes) = (Vec::new(), Vec::new());
        // Another process may have moved a pane meanwhile. The newest layout says what ends, and
        // it can't change before these programs are told to.
        let claimed = self
            .change_layout_then(
                |app| {
                    let (ws_idx, space) = app.worktree_remove_target(&params, about)?;
                    app.may_end_with_checkout(&params, ws_idx)?;
                    notes = app.notes_of_close(&Method::WorktreeRemove(params.clone()));
                    let owner = lease.as_ref().filter(|_| ends).map(RepositoryLease::owner);
                    let programs = app.claim_panes_for_worktree_remove(ws_idx, owner);
                    Ok((ws_idx, space, programs))
                },
                |app, claimed| {
                    if let (true, Ok((_, _, programs))) = (ends, claimed) {
                        shutdown_panes = app.end_programs_for_worktree_remove(programs, &ended);
                    }
                },
            )
            .unwrap_or_else(|error| Err(ApiFailure::from(error)));
        drop(ended);
        let (ws_idx, space, programs) = match claimed {
            Ok(claimed) => claimed,
            Err(err) => return Self::send_api_response(respond_to, err.answer(id)),
        };
        let panes = programs.iter().map(|(pane_id, _)| *pane_id).collect();
        let programs = programs.into_iter().collect();
        let workspace_internal_id = self.state.workspaces[ws_idx].id.clone();
        let checkout_key = crate::worktree::canonical_or_original(&space.checkout_path);

        let operation_id = self.next_api_worktree_operation_id();
        self.pending_api_worktree_removes
            .insert(workspace_internal_id.clone(), operation_id);
        self.pending_api_worktree_remove_paths
            .insert(checkout_key.clone(), operation_id);
        let workspace_snapshot = self.workspace_info(ws_idx);
        let worktree = self.worktree_info_for_membership(&space, None);
        let command = crate::worktree::build_worktree_remove_command(
            &space.repo_root,
            &space.checkout_path,
            params.force,
            params.trust_repository,
        );
        let api_request = ApiWorktreeRemoveRequest {
            id,
            operation_id,
            checkout_key,
            panes,
            programs,
            shutdown_panes,
            notes,
            respond_to,
            lease,
        };
        let repo_root = space.repo_root;
        let trust_repository = params.trust_repository;
        let event_tx = self.event_tx.clone();
        let finished = crate::events::WorktreeRemoveResult {
            workspace_id: workspace_internal_id,
            path: space.checkout_path,
            workspace: Some(Box::new(workspace_snapshot)),
            worktree: Some(Box::new(worktree)),
            forced: params.force,
            api_request: Some(api_request),
            result: Ok(()),
        };
        let spawned = crate::thread_spawn::spawn_named_with(
            "apollo-worktree-remove",
            finished,
            move |mut finished| {
                // Nobody sends anything here; it closes when the last program is gone.
                let _ = all_ended.recv();
                finished.result = crate::worktree::run_worktree_remove_command_with_recovery(
                    &command,
                    &repo_root,
                    &finished.path,
                    finished.forced,
                    trust_repository,
                );
                let _ =
                    event_tx.blocking_send(AppEvent::WorktreeRemoveFinished(Box::new(finished)));
            },
        );
        if let Err((mut finished, err)) = spawned {
            finished.result = Err(format!("could not start worktree removal: {err}"));
            self.queue_worktree_spawn_failure(AppEvent::WorktreeRemoveFinished(Box::new(finished)));
        }
    }

    pub(crate) fn handle_api_worktree_add_finished(
        &mut self,
        mut result: crate::events::WorktreeAddResult,
    ) {
        let Some(api) = result.api_request.take() else {
            return;
        };
        let checkout_key = api.checkout_key.clone();
        let operation_matches = self
            .pending_api_worktree_creates
            .get(&checkout_key)
            .is_some_and(|operation_id| *operation_id == api.operation_id);
        if !operation_matches {
            Self::send_api_response(
                api.respond_to,
                encode_error(
                    api.id,
                    "stale_worktree_operation",
                    "worktree create completed after the operation was superseded",
                ),
            );
            return;
        }
        self.pending_api_worktree_creates.remove(&checkout_key);

        let response = match &result.result {
            Err(err) => encode_error(api.id, "worktree_create_failed", err),
            Ok(()) => self
                .change_layout(|app| app.open_created_worktree(&api, &result.path))
                .unwrap_or_else(|error| {
                    encode_error(
                        api.id.clone(),
                        "worktree_open_failed",
                        format!("created worktree but failed to open workspace: {error}"),
                    )
                }),
        };
        drop(api.lease);
        Self::send_api_response(api.respond_to, response);
    }

    /// Opens a new checkout as a workspace. It can run again on a newer layout.
    fn open_created_worktree(&mut self, api: &ApiWorktreeAddRequest, path: &Path) -> String {
        let mut source = WorktreeSource {
            workspace_idx: self.api_create_source_workspace_idx(api),
            source_checkout_path: api.source_checkout_path.clone(),
            source_repo_root: api.source_repo_root.clone(),
            repo_key: api.repo_key.clone(),
            repo_name: api.repo_name.clone(),
        };
        let id = api.id.clone();
        if let Err(err) = self.ensure_source_parent_membership(&mut source, true) {
            return err.answer(id);
        }

        let (ws_idx, created_workspace) =
            if let Some(ws_idx) = self.open_workspace_idx_for_checkout(path) {
                if api.focus {
                    self.state.switch_workspace(ws_idx);
                }
                (ws_idx, false)
            } else {
                let membership = super::worktree_membership(&source, path.to_path_buf(), true);
                crate::engine::comes(|coming| {
                    coming.name.clone_from(&api.label);
                    coming.worktree = Some((&membership).into());
                });
                match self.create_workspace_with_options(path.to_path_buf(), api.focus) {
                    Ok(ws_idx) => (ws_idx, true),
                    Err(err) => {
                        return encode_error(
                            id,
                            "worktree_open_failed",
                            format!("created worktree but failed to open workspace: {err}"),
                        );
                    }
                }
            };

        self.mark_worktree_membership(
            &source,
            ws_idx,
            path.to_path_buf(),
            true,
            !created_workspace,
        );
        if let Some(label) = &api.label {
            if let Some(ws) = self.state.workspaces.get_mut(ws_idx) {
                ws.set_custom_name(label.clone());
            }
        }
        self.state.mark_session_dirty();
        if created_workspace {
            self.emit_workspace_open_events(ws_idx);
        }
        let Some(worktree) = self.worktree_info_for_workspace(ws_idx) else {
            return encode_error(
                id,
                "worktree_open_failed",
                "created worktree but failed to record workspace membership",
            );
        };
        self.emit_worktree_created_event(ws_idx, worktree.clone());
        let tab_idx = self.state.workspaces[ws_idx].active_tab;
        encode_success(
            id,
            ResponseResult::WorktreeCreated {
                workspace: self.workspace_info(ws_idx),
                tab: self
                    .tab_info(ws_idx, tab_idx)
                    .expect("created worktree workspace should have an active tab"),
                root_pane: self
                    .root_pane_info(ws_idx, tab_idx)
                    .expect("created worktree workspace should have an active root pane"),
                worktree,
            },
        )
    }

    pub(crate) fn handle_api_worktree_remove_finished(
        &mut self,
        mut result: crate::events::WorktreeRemoveResult,
    ) -> Vec<PaneStateUpdate> {
        let Some(api) = result.api_request.take() else {
            return Vec::new();
        };
        let operation_matches = self
            .pending_api_worktree_removes
            .get(&result.workspace_id)
            .is_some_and(|operation_id| *operation_id == api.operation_id)
            && self
                .pending_api_worktree_remove_paths
                .get(&api.checkout_key)
                .is_some_and(|operation_id| *operation_id == api.operation_id);
        if !operation_matches {
            Self::send_api_response(
                api.respond_to,
                encode_error(
                    api.id,
                    "stale_worktree_operation",
                    "worktree remove completed after the operation was superseded",
                ),
            );
            return Vec::new();
        }
        self.pending_api_worktree_removes
            .remove(&result.workspace_id);
        self.pending_api_worktree_remove_paths
            .remove(&api.checkout_key);

        let mut released = Vec::new();
        let response = self
            .change_layout(|app| {
                app.finish_worktree_remove(&result, &api, &mut released)
            })
            .unwrap_or_else(|error| ApiFailure::from(error).answer(api.id.clone()));
        drop(api.lease);
        let response = super::super::close_notes::with_notes(response, api.notes);
        Self::send_api_response(api.respond_to, response);
        released
    }

    /// Closes the workspace of a removed checkout, or brings its panes back. It can run again on
    /// a newer layout.
    fn finish_worktree_remove(
        &mut self,
        result: &crate::events::WorktreeRemoveResult,
        api: &ApiWorktreeRemoveRequest,
        released: &mut Vec<PaneStateUpdate>,
    ) -> String {
        if let Err(message) = &result.result {
            self.restore_shutdown_worktree_panes(api, &result.path, released);
            let code = if !result.forced && crate::worktree::is_dirty_worktree_remove_error(message)
            {
                "dirty_worktree_requires_force"
            } else {
                "worktree_remove_failed"
            };
            return encode_error(api.id.clone(), code, message);
        }

        let mut workspace_id = result.workspace_id.clone();
        let mut workspace_snapshot = result.workspace.as_deref().cloned();
        let mut worktree = result.worktree.as_deref().cloned();
        if let Some(ws_idx) = self
            .state
            .workspaces
            .iter()
            .position(|ws| ws.id == result.workspace_id)
        {
            let current_matches =
                self.state.workspaces[ws_idx]
                    .worktree_space()
                    .is_some_and(|space| {
                        space.is_linked_worktree && space.checkout_path == result.path
                    });
            if current_matches {
                workspace_id = self.public_workspace_id(ws_idx);
                workspace_snapshot.get_or_insert_with(|| self.workspace_info(ws_idx));
                if worktree.is_none() {
                    worktree = self.state.workspaces[ws_idx]
                        .worktree_space()
                        .cloned()
                        .map(|space| self.worktree_info_for_membership(&space, None));
                }
                let is_another = |pane_id: &PaneId| {
                    let now = self.state.terminal_id_for_pane(ws_idx, *pane_id);
                    now.zip(api.programs.get(pane_id)).is_some_and(|(now, then)| now != *then)
                };
                let (gone, came_later): (Vec<_>, Vec<_>) = self
                    .state
                    .pane_ids_for_workspace(ws_idx)
                    .into_iter()
                    .partition(|pane_id| {
                        (api.panes.contains(pane_id) && !is_another(pane_id)) || self.overlay_panes.contains_key(pane_id)
                    });
                // What starts there now came later, too.
                let workspace_id = workspace_id.clone();
                let starts = self.starts_in(&Method::WorktreeRemove(WorktreeRemoveParams {
                    workspace_id: workspace_id.clone(),
                    force: false,
                    trust_repository: false,
                    approved: None,
                    named: None,
                }));
                if came_later.is_empty() && starts.is_empty() {
                    self.close_removed_linked_worktree_workspace(ws_idx);
                    self.shutdown_detached_terminal_runtimes();
                    self.emit_event(EventEnvelope {
                        event: EventKind::WorkspaceClosed,
                        data: EventData::WorkspaceClosed {
                            workspace_id: workspace_id.clone(),
                            workspace: workspace_snapshot.clone(),
                        },
                    });
                } else {
                    self.close_panes_of_removed_worktree(ws_idx, &gone);
                }
            } else if let Some(snapshot) = workspace_snapshot.as_ref() {
                workspace_id = snapshot.workspace_id.clone();
            }
        } else if let Some(snapshot) = workspace_snapshot.as_ref() {
            workspace_id = snapshot.workspace_id.clone();
        }
        self.restore_shutdown_worktree_panes(api, &result.path, released);

        let Some(worktree) = worktree else {
            return encode_error(
                api.id.clone(),
                "worktree_remove_failed",
                "removed worktree but lost worktree snapshot",
            );
        };
        self.emit_worktree_removed_event(
            workspace_id.clone(),
            workspace_snapshot,
            worktree,
            result.forced,
        );
        encode_success(
            api.id.clone(),
            ResponseResult::WorktreeRemoved {
                workspace_id,
                path: result.path.display().to_string(),
                forced: result.forced,
            },
        )
    }

    /// The checkout is gone and other panes came into the workspace meanwhile: it stays for them.
    fn close_panes_of_removed_worktree(&mut self, ws_idx: usize, panes: &[PaneId]) {
        for pane_id in panes {
            if let Some(pane_id) = self.public_pane_id(ws_idx, *pane_id) {
                if self.close_pane(String::new(), &PaneTarget { pane_id }).is_err() {
                    tracing::error!("a pane of a removed worktree stays");
                }
            }
        }
        self.state.workspaces[ws_idx].worktree_space = None;
        self.state.mark_session_dirty();
        self.emit_workspace_updated(ws_idx);
    }

    fn restore_shutdown_worktree_panes(
        &mut self,
        api: &ApiWorktreeRemoveRequest,
        removed_checkout: &Path,
        released: &mut Vec<PaneStateUpdate>,
    ) {
        let operation_id = api.operation_id;
        let removed_checkout = crate::worktree::canonical_or_original(removed_checkout);
        for &pane_id in &api.shutdown_panes {
            let Some((ws_idx, terminal_id)) = self
                .find_pane(pane_id)
                .map(|(ws_idx, pane)| (ws_idx, pane.attached_terminal_id.clone()))
            else {
                self.pending_worktree_remove_runtime_exits.remove(&pane_id);
                self.pending_worktree_remove_runtime_restores
                    .remove(&pane_id);
                continue;
            };
            let runtime_missing = self.terminal_runtimes.get(&terminal_id).is_none();
            if runtime_missing {
                let workspace = &self.state.workspaces[ws_idx];
                let current_checkout = workspace
                    .worktree_space()
                    .map(|space| &space.checkout_path)
                    .unwrap_or(&workspace.identity_cwd);
                if crate::worktree::canonical_or_original(current_checkout) != removed_checkout {
                    if let Some(terminal) = self.state.terminals.get_mut(&terminal_id) {
                        terminal.cwd = current_checkout.clone();
                    }
                }
                if self
                    .pending_worktree_remove_runtime_exits
                    .contains_key(&pane_id)
                {
                    if self
                        .pending_worktree_remove_runtime_restores
                        .insert(pane_id, operation_id)
                        .is_none()
                    {
                        let event_tx = self.event_tx.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(1)).await;
                            let _ = event_tx
                                .send(AppEvent::WorktreeRuntimeRestoreFailed {
                                    pane_id,
                                    operation_id,
                                })
                                .await;
                        });
                    }
                } else {
                    self.publish_worktree_runtime_agent_release(pane_id, released);
                    if !self.respawn_shell_for_launch_pane(pane_id, false) {
                        self.pending_worktree_remove_runtime_restores
                            .insert(pane_id, operation_id);
                        self.queue_worktree_runtime_restore_failed(pane_id, operation_id);
                    }
                }
            }
        }
    }
}

/// What a request is about while it waits for its turn.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct WorktreeSubject {
    repo_key: String,
    repo_root: PathBuf,
    checkout: PathBuf,
}

impl WorktreeSubject {
    fn of(space: &crate::workspace::WorktreeSpaceMembership) -> Self {
        Self {
            repo_key: space.key.clone(),
            repo_root: space.repo_root.clone(),
            checkout: space.checkout_path.clone(),
        }
    }
}

fn changed_meanwhile() -> ApiFailure {
    ApiFailure::new(
        "stale_worktree_operation",
        "the workspace changed while this waited for its turn; nothing was done",
    )
}

struct CreateTarget {
    source: WorktreeSource,
    branch: String,
    checkout_path: PathBuf,
    checkout_key: PathBuf,
}

fn operation_in_progress() -> ApiFailure {
    ApiFailure::new(
        "worktree_operation_in_progress",
        "worktree operation is already in progress for this checkout",
    )
}

fn worktree_failure(method: &Method, why: String) -> ApiFailure {
    let code = match method {
        Method::WorktreeCreate(_) => "worktree_create_failed",
        _ => "worktree_remove_failed",
    };
    ApiFailure::new(code, why)
}
