use anyhow::Result;
use crossterm::event::{KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Size;

use crate::sync::encrypted::{self, InvitationCheck, LocalPhase};
use crate::tui::app::App;
use crate::tui::overlay::{
    AutomaticSyncService, InvitationKind, OverlayState, SecretText, SyncAction, SyncDialogOutcome,
    SyncDialogState, SyncDialogView, SyncPage, handle_sync_dialog_key, paste_into_sync_dialog,
    sync_actions,
};
use crate::tui::store::DaemonService;
use crate::tui::sync_operations::{OperationEvent, OperationKind, OperationResult};

impl App {
    /// Opens the Sync dialog from `:sync`, `C s` or the header indicator.
    pub(in crate::tui) fn show_sync_dialog(&mut self) {
        self.pending_shortcut.clear();
        self.overlay = Some(OverlayState::Sync(SyncDialogState::default()));
    }

    pub(super) async fn handle_sync_dialog_key(
        &mut self,
        state: SyncDialogState,
        key: KeyEvent,
        terminal_size: Size,
    ) -> Result<()> {
        let actions = sync_actions(&state, &self.store.sync_status, &self.sync_ops.activity);
        let scroll_cap = self.sync_dialog_scroll_cap(&state, terminal_size);
        let outcome = handle_sync_dialog_key(state, key, &actions, scroll_cap);
        self.apply_sync_dialog_outcome(outcome).await
    }

    pub(super) async fn handle_sync_dialog_mouse(
        &mut self,
        mut state: SyncDialogState,
        mouse: MouseEvent,
        terminal_size: Size,
    ) -> Result<()> {
        let scroll_cap = self.sync_dialog_scroll_cap(&state, terminal_size);
        let outcome = match mouse.kind {
            MouseEventKind::ScrollDown => {
                state.scroll = state.scroll.saturating_add(1).min(scroll_cap);
                SyncDialogOutcome::Retained(state)
            }
            MouseEventKind::ScrollUp => {
                state.scroll = state.scroll.saturating_sub(1);
                SyncDialogOutcome::Retained(state)
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let hit = crate::tui::ui::sync_dialog_hit(
                    &self.theme,
                    &self.sync_dialog_view(&state),
                    terminal_size,
                    mouse.column,
                    mouse.row,
                );
                match hit {
                    crate::tui::ui::SyncDialogHit::Action(index) => {
                        let actions =
                            sync_actions(&state, &self.store.sync_status, &self.sync_ops.activity);
                        match actions.get(index) {
                            Some(&action) => {
                                state.selected = index;
                                SyncDialogOutcome::Run(state, action)
                            }
                            None => SyncDialogOutcome::Retained(state),
                        }
                    }
                    crate::tui::ui::SyncDialogHit::CloudLink => {
                        if let Err(error) = crate::tui::platform::open_url_in_default_browser(
                            "https://cloud.aventasks.dev/",
                        ) {
                            self.set_warning(format!("Could not open Aven Cloud: {error:#}"));
                        }
                        SyncDialogOutcome::Retained(state)
                    }
                    crate::tui::ui::SyncDialogHit::Inside => SyncDialogOutcome::Retained(state),
                    // Clicking away closes the view; unsubmitted forms are
                    // discarded and running work continues.
                    crate::tui::ui::SyncDialogHit::Outside => SyncDialogOutcome::Closed,
                }
            }
            _ => SyncDialogOutcome::Retained(state),
        };
        self.apply_sync_dialog_outcome(outcome).await
    }

    pub(super) fn handle_sync_dialog_paste(&mut self, mut state: SyncDialogState, text: &str) {
        paste_into_sync_dialog(&mut state, text);
        self.overlay = Some(OverlayState::Sync(state));
    }

    async fn apply_sync_dialog_outcome(&mut self, outcome: SyncDialogOutcome) -> Result<()> {
        match outcome {
            SyncDialogOutcome::Retained(state) => self.overlay = Some(OverlayState::Sync(state)),
            SyncDialogOutcome::Closed => {}
            SyncDialogOutcome::Run(state, action) => self.run_sync_action(state, action).await?,
            SyncDialogOutcome::ShowConflicts(state) => {
                if self.store.sync_status.conflicts > 0 {
                    self.clear_detail_session();
                    self.open_conflict_list().await?;
                } else {
                    self.overlay = Some(OverlayState::Sync(state));
                    self.set_info("no unresolved conflicts");
                }
            }
        }
        Ok(())
    }

    async fn run_sync_action(&mut self, state: SyncDialogState, action: SyncAction) -> Result<()> {
        let home = SyncDialogState {
            details: state.details,
            ..SyncDialogState::default()
        };
        let next = match action {
            SyncAction::SyncNow => {
                self.begin_sync();
                state
            }
            SyncAction::SyncAutomatically => {
                let service = automatic_sync_service(
                    user_service_db(self.intake.config()).as_deref(),
                    self.store.database_path(),
                );
                SyncDialogState::page(SyncPage::ConfirmAutomaticSync { service })
            }
            SyncAction::ConfirmAutomaticSync => {
                Box::pin(self.turn_on_automatic_sync()).await?;
                home
            }
            // The Add device page replaces the dialog at once, and Esc
            // returns to this page; admission keeps waiting after it closes.
            // An open invitation shows its QR code again instead of a new one.
            SyncAction::AddDevice | SyncAction::ShowInvitation => {
                self.show_pairing_invitation_from(state);
                return Ok(());
            }
            SyncAction::CancelInvitation => {
                self.cancel_pairing_invitation().await?;
                home
            }
            // On the top-level page, Back dismisses a setup refusal to
            // return to the usual choices, or closes the dialog when there
            // is nothing to dismiss.
            SyncAction::Back if state.page == SyncPage::Home => {
                if !self.sync_ops.clear_failure(OperationKind::Setup) {
                    return Ok(());
                }
                home
            }
            SyncAction::Back => home,
            SyncAction::SetUp => invitation_page(InvitationKind::Setup),
            SyncAction::ResumeSetup if matches!(state.page, SyncPage::Invitation { .. }) => {
                self.submit_invitation(state).await?
            }
            SyncAction::ResumeSetup if self.sync_ops.has_setup_invitation() => {
                self.start_sync_operation(OperationKind::Setup, None);
                home
            }
            SyncAction::ResumeSetup => invitation_page(InvitationKind::Setup),
            SyncAction::Join => {
                // The engine's fresh-target check reads without changing data.
                let config = self.intake.config().clone();
                match encrypted::ensure_join_available(&self.store.database(), &config).await {
                    Ok(()) => invitation_page(InvitationKind::Join),
                    Err(error) => {
                        self.sync_ops.record_refusal(OperationKind::Join, &error);
                        home
                    }
                }
            }
            SyncAction::ResumeJoin => {
                self.start_sync_operation(OperationKind::Join, None);
                home
            }
            SyncAction::NewJoinInvitation => invitation_page(InvitationKind::Join),
            SyncAction::Continue => self.submit_invitation(state).await?,
            SyncAction::ConfirmSetup | SyncAction::ConfirmJoin => {
                match state.page {
                    SyncPage::ConfirmSetup { invitation, .. } => {
                        self.start_sync_operation(OperationKind::Setup, Some(invitation))
                    }
                    SyncPage::ConfirmJoin {
                        invitation,
                        replace,
                        ..
                    } => self.start_operation(OperationKind::Join, Some(invitation), replace),
                    _ => return Ok(()),
                }
                home
            }
            SyncAction::ManageDevices => {
                self.start_sync_operation(OperationKind::ListDevices, None);
                SyncDialogState::page(SyncPage::Devices)
            }
            SyncAction::RefreshDevices => {
                self.start_sync_operation(OperationKind::ListDevices, None);
                state
            }
            SyncAction::Cancel => SyncDialogState::page(SyncPage::Devices),
            SyncAction::Device(index) => self.select_device(state, index),
            SyncAction::CopyDeviceId => {
                self.copy_selected_device_id(&state);
                state
            }
            SyncAction::ConfirmRemove => {
                if let SyncPage::ConfirmRemove { device } = state.page {
                    self.start_sync_operation(OperationKind::RemoveDevice(device), None);
                }
                SyncDialogState::page(SyncPage::Devices)
            }
            SyncAction::ResumeRemoval(device) => {
                self.start_sync_operation(OperationKind::RemoveDevice(device), None);
                state
            }
            SyncAction::FinishRemoval => {
                self.start_sync_operation(OperationKind::FinishRemoval, None);
                state
            }
        };
        self.overlay = Some(OverlayState::Sync(next));
        Ok(())
    }

    async fn turn_on_automatic_sync(&mut self) -> Result<()> {
        let target = AutomaticSyncTarget::for_user(self.intake.config())?;
        self.turn_on_automatic_sync_at(target).await
    }

    /// Turns on `sync.enabled` in the config file and installs the
    /// background service when this is the database `aven daemon install`
    /// would choose. Another database only gets the command, so the single
    /// service is never repointed from here.
    pub(super) async fn turn_on_automatic_sync_at(
        &mut self,
        target: AutomaticSyncTarget,
    ) -> Result<()> {
        if let Err(error) =
            crate::config_edit::set_scalar(&target.config_path, "sync", "enabled", "true")
        {
            if !self.show_config_write_refusal("Could not turn on automatic sync", &error) {
                self.set_error(format!("couldn't turn on automatic sync: {error:#}"));
            }
            return Ok(());
        }
        let mut config = self.intake.config().clone();
        config.sync.enabled = true;
        self.set_config(config.clone());
        self.store.refresh_sync_status().await?;
        self.daemon_service.ask_again();

        let db_path = self.store.database_path().to_path_buf();
        match automatic_sync_service(target.service_db.as_deref(), &db_path) {
            AutomaticSyncService::Install => {}
            AutomaticSyncService::OtherDatabase(path) => {
                self.set_warning(format!(
                    "automatic sync is on; run `{}` to sync this database",
                    crate::tui::overlay::daemon_install_command(&path)
                ));
                return Ok(());
            }
            AutomaticSyncService::Unsupported => {
                self.set_warning(
                    "automatic sync is on; run `aven daemon` to sync in the background",
                );
                return Ok(());
            }
        }
        let install = target.install;
        let reminders = config.reminders.enabled;
        let installed = tokio::task::spawn_blocking(move || {
            install(crate::daemon::ServiceInstallArgs {
                db_path,
                program: None,
            })
        })
        .await?;
        match installed {
            Ok(_)
                if reminders
                    && !self.reminder_hint.is_asking()
                    && tokio::task::spawn_blocking(crate::notification::not_asked).await? =>
            {
                self.set_success(
                    "automatic sync is on; choose Allow when macOS asks about notifications",
                );
                // The question stays open only while its asker waits, so
                // it waits on a detached thread while the TUI goes on.
                self.start_notification_permission_ask_from_sync();
            }
            Ok(_) => self.set_success("automatic sync is on"),
            Err(error) => self.set_error(format!(
                "automatic sync is on, but the background service didn't start: {error:#}"
            )),
        }
        Ok(())
    }

    /// Validates the pasted invitation with the engine's parser and moves to
    /// its confirmation. Resuming an interrupted setup continues it directly,
    /// since the original attempt was confirmed.
    async fn submit_invitation(&mut self, mut state: SyncDialogState) -> Result<SyncDialogState> {
        let SyncPage::Invitation { kind, input, error } = &mut state.page else {
            return Ok(state);
        };
        let server = match (*kind, input.check()) {
            (InvitationKind::Setup, InvitationCheck::Setup(server))
            | (InvitationKind::Join, InvitationCheck::Device(server)) => server.clone(),
            (_, InvitationCheck::Empty) => {
                *error = Some("Paste the invitation first.");
                return Ok(state);
            }
            // The field already explains why the text can't be used.
            _ => return Ok(state),
        };
        match kind {
            InvitationKind::Setup => {
                let invitation = std::mem::take(input);
                if self.store.sync_status.phase == LocalPhase::SetupIncomplete {
                    self.start_sync_operation(OperationKind::Setup, Some(invitation));
                    return Ok(SyncDialogState::default());
                }
                let preview =
                    encrypted::setup_preview(&self.store.database(), self.intake.config()).await?;
                Ok(SyncDialogState::page(SyncPage::ConfirmSetup {
                    server,
                    preview,
                    invitation,
                }))
            }
            InvitationKind::Join => Ok(SyncDialogState::page(SyncPage::ConfirmJoin {
                server,
                invitation: std::mem::take(input),
                replace: self.store.sync_status.phase == LocalPhase::JoinIncomplete,
            })),
        }
    }

    fn start_sync_operation(&mut self, kind: OperationKind, invitation: Option<SecretText>) {
        self.start_operation(kind, invitation, false);
    }

    /// `replace` continues an unfinished join with an invitation it hasn't
    /// used; other operations ignore it.
    fn start_operation(
        &mut self,
        kind: OperationKind,
        invitation: Option<SecretText>,
        replace: bool,
    ) {
        if self.sync.work_pending() {
            self.set_info("sync is running; try again when it finishes");
            return;
        }
        let database = self.store.database();
        let config = self.intake.config().clone();
        let invitation = invitation.map(SecretText::into_inner);
        let started = match kind {
            OperationKind::Setup => self.sync_ops.start_setup(&database, &config, invitation),
            OperationKind::Join => self
                .sync_ops
                .start_join(&database, &config, invitation, replace),
            OperationKind::ListDevices => self.sync_ops.start_list_devices(&database, &config),
            OperationKind::RemoveDevice(device) => self
                .sync_ops
                .start_remove_device(&database, &config, device),
            OperationKind::FinishRemoval => self.sync_ops.start_finish_removal(&database, &config),
            OperationKind::Sync => false,
        };
        if !started {
            self.set_info("another sync operation is in progress");
        }
    }

    /// Opens removal confirmation for another device. The current device
    /// has no removal action here.
    fn select_device(&mut self, state: SyncDialogState, index: usize) -> SyncDialogState {
        let Some(device) = self.listed_device(index) else {
            return state;
        };
        if device.current {
            self.set_info("remove this device from another device in sync");
            return state;
        }
        if self.sync_ops.work_pending() {
            self.set_info("wait for the current sync operation to finish");
            return state;
        }
        SyncDialogState::page(SyncPage::ConfirmRemove { device: device.id })
    }

    fn listed_device(&self, index: usize) -> Option<&encrypted::Device> {
        self.sync_ops
            .activity
            .devices
            .as_ref()
            .and_then(|snapshot| snapshot.listing.devices.get(index))
    }

    fn copy_selected_device_id(&mut self, state: &SyncDialogState) {
        let actions = sync_actions(state, &self.store.sync_status, &self.sync_ops.activity);
        let Some(SyncAction::Device(index)) = actions.get(state.selected).copied() else {
            self.set_info("select a device to copy its ID");
            return;
        };
        let Some(id) = self
            .listed_device(index)
            .map(|device| hex::encode(device.id))
        else {
            return;
        };
        match crate::tui::platform::copy_to_clipboard(&id) {
            Ok(()) => self.set_success("copied device ID"),
            Err(error) => self.set_warning(format!("could not copy device ID: {error:#}")),
        }
    }

    /// Keeps the background service's state current while the Sync dialog shows
    /// it: asked when the dialog opens and after each refresh.
    pub(super) async fn poll_daemon_service(&mut self) -> bool {
        if !matches!(self.overlay, Some(OverlayState::Sync(_))) {
            // The next dialog says it is checking instead of showing old news.
            self.daemon_service.stop();
            self.store.set_daemon_service(DaemonService::Checking);
            return false;
        }
        let answer = self.daemon_service.poll(self.store.last_refresh).await;
        let changed = answer.filter(|answer| *answer != self.store.sync_status.daemon_service);
        if let Some(service) = changed {
            self.store.set_daemon_service(service);
        }
        changed.is_some()
    }

    /// Applies finished work and stage changes. Joining refreshes once tasks
    /// are installed so they can be browsed while images download.
    pub(super) async fn poll_sync_operations(&mut self) -> Result<bool> {
        let Some(event) = self.sync_ops.poll().await else {
            return Ok(false);
        };
        match event {
            OperationEvent::Stage(OperationKind::Join, encrypted::Stage::CatchingUp) => {
                self.refresh().await?;
            }
            OperationEvent::Stage(..) | OperationEvent::Progressed => {}
            OperationEvent::Finished(kind, result) => {
                let refreshed = if kind.manages_devices() {
                    self.store.refresh_sync_status().await
                } else {
                    self.refresh().await
                };
                if let Some(result) = result
                    && !matches!(self.overlay, Some(OverlayState::Sync(_)))
                {
                    self.notify_sync_operation(&result);
                }
                refreshed?;
            }
        }
        Ok(true)
    }

    fn notify_sync_operation(&mut self, result: &OperationResult) {
        match result {
            OperationResult::SetUp { drain, .. } | OperationResult::Joined { drain, .. } => {
                let done = match result {
                    OperationResult::SetUp { .. } => "sync set up",
                    _ => "joined sync",
                };
                if drain.tasks_current
                    && drain.images == aven_core::sync::client::tail::ImageTransfer::Complete
                {
                    self.set_success(done);
                } else {
                    self.set_warning(format!(
                        "{done}; some work is still waiting, open :sync for details"
                    ));
                }
            }
            OperationResult::Removed(removal) if removal.key_rotation_pending => self.set_warning(
                "device access removed; securing future changes is unfinished, open :sync",
            ),
            OperationResult::Removed(_) => self.set_success("device removed from sync"),
            OperationResult::RemovalFinished {
                key_rotation_pending: true,
            } => self.set_warning("securing future changes is still unfinished; open :sync"),
            OperationResult::RemovalFinished { .. } => self.set_success("future changes secured"),
            OperationResult::Failed(failure) => {
                let what = match failure.kind {
                    OperationKind::Sync => "sync didn't finish",
                    OperationKind::Setup => "setup didn't finish",
                    OperationKind::Join => "joining didn't finish",
                    OperationKind::ListDevices => "couldn't check devices",
                    OperationKind::RemoveDevice(_) | OperationKind::FinishRemoval => {
                        "device removal didn't finish"
                    }
                };
                self.set_error(format!("{what}: open :sync for details"));
            }
        }
    }

    /// Local edits made before joined tasks are installed would make the
    /// engine refuse the installation, so joining pauses them.
    pub(in crate::tui) fn local_edits_paused_by_join(&self) -> bool {
        self.sync_ops.activity.join_awaiting_tasks()
            || self.store.sync_status.phase == LocalPhase::JoinIncomplete
    }

    pub(super) fn sync_dialog_view<'a>(&'a self, state: &'a SyncDialogState) -> SyncDialogView<'a> {
        SyncDialogView {
            state,
            status: &self.store.sync_status,
            activity: &self.sync_ops.activity,
            syncing: self.sync.started_at(),
        }
    }

    fn sync_dialog_scroll_cap(&self, state: &SyncDialogState, terminal_size: Size) -> u16 {
        crate::tui::ui::sync_dialog_scroll_cap(
            &self.theme,
            &self.sync_dialog_view(state),
            terminal_size,
        )
    }
}

fn invitation_page(kind: InvitationKind) -> SyncDialogState {
    SyncDialogState::page(SyncPage::Invitation {
        kind,
        input: SecretText::default(),
        error: None,
    })
}

/// Where turning on automatic sync writes its setting and installs the
/// service.
pub(super) struct AutomaticSyncTarget {
    pub(super) config_path: std::path::PathBuf,
    /// The database a service would serve; `None` where no service can be
    /// installed.
    pub(super) service_db: Option<std::path::PathBuf>,
    pub(super) install:
        fn(crate::daemon::ServiceInstallArgs) -> Result<crate::daemon::InstalledService>,
}

impl AutomaticSyncTarget {
    #[cfg(not(test))]
    fn for_user(config: &crate::config::AppConfig) -> Result<Self> {
        Ok(Self {
            config_path: crate::config::config_file_path()?,
            service_db: user_service_db(config),
            install: crate::daemon::install,
        })
    }

    /// Tests must never edit the user's config or service manager.
    #[cfg(test)]
    fn for_user(_config: &crate::config::AppConfig) -> Result<Self> {
        panic!("tests call turn_on_automatic_sync_at with a temporary target");
    }
}

/// The database `aven daemon install` would serve, where a service can be
/// installed.
fn user_service_db(config: &crate::config::AppConfig) -> Option<std::path::PathBuf> {
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        return None;
    }
    crate::config::resolve_db_path(None, config).ok()
}

fn automatic_sync_service(
    service_db: Option<&std::path::Path>,
    db_path: &std::path::Path,
) -> AutomaticSyncService {
    match service_db {
        None => AutomaticSyncService::Unsupported,
        Some(service_db) if same_path(service_db, db_path) => AutomaticSyncService::Install,
        Some(_) => AutomaticSyncService::OtherDatabase(db_path.to_path_buf()),
    }
}

fn same_path(left: &std::path::Path, right: &std::path::Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}
