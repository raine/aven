use crate::launch;
use crate::launch::{Catalog, LaunchEnv, LaunchEvent, LaunchJob, LaunchMode, Place};
use crate::platform::agent_service::{self, AgentStatus, LoginItem};
use crate::platform::{self, Notifier, background};
use crate::session::Session;
use crate::sync_ops;
use crate::sync_ops::{SyncOp, SyncRequest, SyncWork};
use crate::toast::{Subject, Toast, ToastAction};
use anyhow::{Context as _, Result, anyhow};
use aven_core::attachments::{ImageOptimizationPolicy, object_path};
use aven_core::choices::{TaskSource, TaskStatus};
use aven_core::db::Database;
use aven_core::ids::{TaskId, WorkspaceId, new_id};
use aven_core::local_state::OnboardingStatus;
use aven_core::metadata::TaskMetadataInput;
use aven_core::operations::{
    AttachmentAddInput, RecurrenceTemplateUpdate, TaskAttachmentAddInput, TaskDraft,
};
use aven_core::projects::{normalize_key, prefix_base};
use aven_core::query::{
    RecurrenceHistoryKind, RecurrenceSeriesLifecycleFilter, SortDirection, TaskAvailabilityFilter,
    TaskFilters, TaskListItem, TaskQueryMode, TaskSearchQuery, TaskSort,
};
use aven_core::queue::{
    STALE_ACTIVE_DAYS, STALE_TODO_DAYS, TriageReason, now_seconds, triage_reason,
    triage_review_current,
};
use aven_core::recurrence::{RecurrenceDuePolicy, RecurrenceProjectionState, RecurrenceSeriesId};
use aven_core::refs::DisplayRefContext;
use aven_core::sync::client::engine::{LocalPhase, local_phase};
use aven_core::sync::client::keys::ProtectedStorage;
use aven_host::attachments::preview::{cached_preview_path, load_preview_png};
use aven_host::config::{
    AppConfig, BackgroundIntent, RemindersConfig, config_file_path, resolve_blob_dir,
};
use aven_host::config_edit;
use aven_host::gist::create_secret_gist;
use aven_host::host::{self, Delivery, Election, Host, HostState, Role, RoundReport, Seat};
use aven_host::notify::{self, Deliver, DeliveryLock};
use aven_host::schedule_input::{ParsedScheduleInput, parse_schedule_input};
use aven_host::store::task_selection::TaskSelection;
use aven_host::store::{
    ClosedTaskVisibility, EpicContext, PendingTaskAttachment, PriorityMutation, RefreshScope,
    SelectionRestore, TaskDateField, TaskLayout, TaskOrder, TaskProjectionOrigin, TaskQuery,
    TaskScope, TaskScopeTarget, TaskTextField, TaskViewState, TuiStore, committed_mutation_error,
    mutation_committed, recurrence_draft, task_creation_committed,
};
use aven_host::sync::encrypted::{DaemonRound, DaemonSync};
use aven_host::sync::error_explanations::ErrorAction;
use aven_host::sync::scheduler::{ROUND_BUDGET, SyncScheduler};
use aven_host::time_input::{parse_available_at_input, parse_due_on_input};
use chrono::{Local, SecondsFormat, Utc};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use tokio::sync::{Notify, Semaphore, mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::{
    Instant, MissedTickBehavior, interval, interval_at, sleep, sleep_until, timeout,
};

use super::model::*;
use super::prefs::*;
use super::rows::*;

const SYNC_BUSY: &str = "Sync is busy. Try again when it finishes";
const JOIN_PAUSE: &str = "Joining sync: local changes wait until synced tasks are downloaded";
/// How often outside writes are looked for.
const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// How far back settings count notifications that weren't shown because
/// notifications were off.
const NOTIFICATIONS_OFF_WINDOW: i64 = 7 * 24 * 60 * 60;
/// How often the app looks for notifications another process queued, such
/// as the daemon's reminders and the CLI's.
const DELIVERY_POLL: Duration = Duration::from_secs(2);
/// Dates and availability change with the clock, with no write to notice. This
/// also bounds how long the list can miss anything else.
const CLOCK_INTERVAL: Duration = Duration::from_secs(60);
/// Coalesces a burst of local changes into one sync round.
const SYNC_DEBOUNCE: Duration = Duration::from_millis(700);
/// How often a quit looks at user-started sync work.
const QUIT_POLL: Duration = Duration::from_millis(50);
/// How long a quit waits for a sync round to end before leaving it unfinished,
/// as a killed daemon would.
const QUIT_SYNC_BUDGET: Duration = Duration::from_secs(3);

pub(crate) fn failed(title: &str, error: &impl std::fmt::Display) -> Toast {
    Toast::error(title).detail(capitalised(&error.to_string()))
}

/// A message from the shared store, which writes it for the terminal.
fn said(message: &str) -> Toast {
    Toast::done(capitalised(message))
}

fn join_paused() -> Toast {
    Toast::info("Joining sync").detail("Local changes wait until synced tasks are downloaded")
}

pub(crate) fn attachment_input(
    image: &PendingImage,
    alt: String,
    optimization_policy: ImageOptimizationPolicy,
) -> AttachmentAddInput {
    AttachmentAddInput {
        filename: Some(image.name.clone()),
        alt_text: Some(alt).filter(|alt| !alt.is_empty()),
        declared_media_type: None,
        bytes: image.bytes.to_vec(),
        optimization_policy,
        dedupe_existing: false,
    }
}

/// The composer fields an agent's task fills.
pub(crate) fn intake_task(result: aven_host::task_intake::TaskIntakeResult) -> NewTask {
    let task = result.task;
    let schedule = crate::draft::schedule_text(
        task.available_at.as_deref().unwrap_or_default(),
        task.due_on.as_deref().unwrap_or_default(),
        result.recurrence.as_ref(),
    );
    NewTask {
        title: task.title,
        description: task.description,
        project: task.project,
        status: task.status,
        priority: task.priority,
        labels: task.labels,
        metadata: task
            .metadata
            .into_iter()
            .map(|field| (field.key, field.value))
            .collect(),
        is_epic: task.is_epic,
        schedule,
        images: Vec::new(),
        replaces: None,
        first_project: None,
    }
}

/// What an unreviewed create says, as the launcher says it.
fn created_toast(reference: &str, title: &str) -> Toast {
    Toast::done("Task created").detail(format!("{reference} \u{b7} {title}"))
}

fn metadata_inputs(fields: &[(String, String)]) -> Vec<TaskMetadataInput> {
    fields
        .iter()
        .map(|(key, value)| TaskMetadataInput {
            expected_field_id: None,
            key: key.clone(),
            value: value.clone(),
        })
        .collect()
}

/// The name the first project takes: the workspace's, unless it still has the
/// name every database starts with.
pub fn first_project_name(workspace: &str) -> String {
    match normalize_key(workspace).as_str() {
        "" | "default" => "Personal".to_string(),
        _ => workspace.to_string(),
    }
}

/// The prefix core gives a project with this name in a workspace with no
/// other projects.
pub fn first_project_prefix(name: &str) -> String {
    prefix_base(&normalize_key(name))
}

/// Whether the welcome should show. The marker is shared with the terminal
/// app, and a database that already has tasks gets it without a welcome.
async fn welcome_due(database: &Database) -> bool {
    let status = match database.onboarding_status().await {
        Ok(status) => status,
        Err(error) => {
            tracing::warn!(%error, "could not read the welcome state");
            return false;
        }
    };
    match status {
        OnboardingStatus::Due => true,
        OnboardingStatus::Complete => false,
        OnboardingStatus::Established => {
            if let Err(error) = database.complete_onboarding().await {
                tracing::warn!(%error, "could not record the welcome as done");
            }
            false
        }
    }
}

/// Opens the store a launch resolves to: the queue's selected workspace on the
/// default view.
pub async fn open_store(path: &Path, config: &AppConfig) -> Result<TuiStore> {
    open_store_in_view(path, config, None).await
}

fn initial_view(saved: Option<&SavedView>) -> TaskViewState {
    let mut state = TaskViewState {
        direction: SortDirection::Desc,
        ..TaskViewState::default()
    };
    if let Some(saved) = saved {
        if let Some((query, ..)) = crate::actions::VIEWS
            .iter()
            .find(|view| view.1 == saved.view)
        {
            state.set_query(*query);
            state.reset_projection_origin();
            if saved.columns && supports_columns(*query) {
                state.layout = TaskLayout::Columns;
            }
        }
        state.scope = saved
            .project
            .clone()
            .map_or(TaskScope::Workspace, TaskScope::Project);
    }
    state
}

async fn open_store_in_view(
    path: &Path,
    config: &AppConfig,
    saved: Option<&SavedView>,
) -> Result<TuiStore> {
    crate::startup::mark("database-start");
    let database = Database::open(path).await?;
    crate::startup::mark("database-ready");
    let workspace = database.restore_queue_workspace().await?;
    let mut store = TuiStore::open(
        database,
        workspace,
        initial_view(saved),
        config.clone(),
        RefreshScope::Shown,
    )
    .await?;
    crate::startup::mark("projection-ready");
    // Core has no desktop source, and this one makes no claim.
    store.task_source = TaskSource::Unknown;
    Ok(store)
}

async fn catalog(database: &Database, workspace: &WorkspaceId) -> Result<Vec<CatalogTask>> {
    let names = database
        .list_task_names_from_current_projection(workspace, TaskSort::Updated, SortDirection::Desc)
        .await?;
    Ok(names
        .into_iter()
        .map(|task| CatalogTask {
            project: task
                .display_ref
                .split('-')
                .next()
                .unwrap_or_default()
                .to_string(),
            id: task.id,
            reference: task.display_ref,
            project_key: task.project_key,
            title: task.title,
            status: task.status,
            is_epic: task.is_epic,
        })
        .collect())
}

/// The newest read of the open database's catalog.
struct CatalogRead {
    workspace: WorkspaceId,
    /// The database's commit version from before the read, when it is watched.
    commits: Option<i64>,
    task: JoinHandle<()>,
    failed: Arc<AtomicBool>,
}

/// How many saving launcher jobs run their agent at once. More wait.
const LAUNCH_TURNS: usize = 3;

struct Actor {
    store: TuiStore,
    database: PathBuf,
    config: AppConfig,
    replies: mpsc::UnboundedSender<Reply>,
    sync_wake: Arc<Notify>,
    sync_stop: Arc<Notify>,
    storage: Option<Arc<dyn ProtectedStorage>>,
    /// The launch database's config, which other databases start from.
    launch_config: AppConfig,
    /// Where `launch_config` is read from, and when it last changed there.
    config_file: Option<(PathBuf, Option<SystemTime>)>,
    launch_path: PathBuf,
    /// The config the background host follows, sent on every change.
    host_config: watch::Sender<AppConfig>,
    /// The running version, which a host started here records.
    version: String,
    background_sync: Option<JoinHandle<()>>,
    /// Posts the open database's queued notifications from this process.
    notifications: Arc<dyn Deliver>,
    /// Set while user-started work holds the sync slot.
    sync_busy: Arc<AtomicBool>,
    invitation: Option<JoinHandle<()>>,
    handled: u64,
    /// The task the view has selected, which refreshes keep in the list.
    selected: Option<TaskId>,
    /// Tasks listed although the view lost them, because they were selected or
    /// just finished. They go once selection is elsewhere.
    lingering: Vec<TaskId>,
    arrange: Arrange,
    /// Views last shown as columns.
    column_views: Vec<TaskQuery>,
    /// What each write in the undo history said, newest last.
    undoable: Vec<Toast>,
    /// Review marks a keep replaced, for taking the keep back.
    kept: HashMap<TaskId, Option<i64>>,
    /// Turns for launcher jobs that save, so few agents run at once.
    launch_turns: Arc<Semaphore>,
    /// Reviews in flight, by job id.
    launch_reviews: HashMap<u64, JoinHandle<()>>,
    /// Add Task's agent jobs started on the open database, whose tasks may
    /// still be created here, with the key of the workspace each read for.
    fills: HashMap<u64, String>,
    catalog: Option<CatalogRead>,
    /// Whether the open database still waits for the welcome.
    welcome: bool,
    /// Desktop's executable, when this app keeps the agent in line with the
    /// switches.
    agent_app: Option<PathBuf>,
    /// Held while the agent changes, so changes run one at a time.
    agent_turn: Arc<tokio::sync::Mutex<()>>,
}

/// What a write reports once the list has caught up.
#[derive(Default)]
struct Outcome {
    created: Option<TaskId>,
    message: Option<Toast>,
    go: Option<Go>,
    undo: bool,
    /// A replaced series to ask about stopping.
    stop: Option<RecurrenceSeriesId>,
}

impl Outcome {
    fn saved(message: Toast) -> Self {
        Self {
            message: Some(message),
            undo: true,
            ..Self::default()
        }
    }

    fn with_go(self, label: &'static str, command: Command) -> Self {
        Self {
            go: Some(Go { label, command }),
            ..self
        }
    }

    /// A write core keeps no undo entry for.
    fn final_write(self) -> Self {
        Self {
            undo: false,
            ..self
        }
    }

    /// A change the undo history takes, with nothing to announce.
    fn quiet() -> Self {
        Self {
            undo: true,
            ..Self::default()
        }
    }
}

impl Actor {
    fn new(
        store: TuiStore,
        database: PathBuf,
        config: AppConfig,
        replies: mpsc::UnboundedSender<Reply>,
        sync_wake: Arc<Notify>,
        storage: Option<Arc<dyn ProtectedStorage>>,
    ) -> Self {
        Self {
            store,
            launch_path: database.clone(),
            database,
            launch_config: config.clone(),
            config_file: None,
            host_config: watch::channel(hosted(&config)).0,
            version: env!("CARGO_PKG_VERSION").to_string(),
            config,
            replies,
            sync_wake,
            sync_stop: Arc::new(Notify::new()),
            storage,
            background_sync: None,
            notifications: Arc::new(Notifier),
            sync_busy: Arc::new(AtomicBool::new(false)),
            invitation: None,
            handled: 0,
            selected: None,
            lingering: Vec::new(),
            arrange: Arrange::default(),
            column_views: Vec::new(),
            undoable: Vec::new(),
            kept: HashMap::new(),
            launch_turns: Arc::new(Semaphore::new(LAUNCH_TURNS)),
            launch_reviews: HashMap::new(),
            fills: HashMap::new(),
            catalog: None,
            welcome: false,
            agent_app: None,
            agent_turn: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// The database the agent hosts, when it is the open one.
    fn agent_database(&self) -> Option<Database> {
        (self.database == self.launch_path).then(|| self.store.database())
    }

    /// Installs, repairs or removes the agent as the launch config asks, then
    /// sends what runs. Off the actor's task: launchd can take seconds.
    fn reconcile_agent(&self) {
        let Some(app) = self.agent_app.clone() else {
            return;
        };
        let config = self.launch_config.clone();
        let db_path = self.launch_path.clone();
        let database = self.agent_database();
        let replies = self.replies.clone();
        let turn = self.agent_turn.clone();
        tokio::spawn(async move {
            let _turn = turn.lock().await;
            let (reconciled, app) = {
                let config = config.clone();
                tokio::task::spawn_blocking(move || {
                    (background::reconcile(&config, db_path, &app), app)
                })
                .await
                .expect("reconciling the agent panicked")
            };
            let started = matches!(reconciled, Ok(background::Reconciled::Started));
            if let Err(error) = reconciled {
                tracing::warn!(error = %format!("{error:#}"), "could not update the agent");
                let _ = replies.send(Reply {
                    request: 0,
                    body: ReplyBody::Notice(failed(
                        "Could not update the background agent",
                        &error,
                    )),
                });
            }
            let mut status = background_status(Some(app.clone()), &config, database.clone()).await;
            // launchd starts the process a moment after bootstrap returns.
            for _ in 0..AGENT_START_POLLS {
                if !started || status.agent != AgentShown::NotRunning {
                    break;
                }
                tokio::time::sleep(AGENT_START_POLL).await;
                status = background_status(Some(app.clone()), &config, database.clone()).await;
            }
            let _ = replies.send(Reply {
                request: 0,
                body: ReplyBody::Background(status),
            });
        });
    }

    /// Records `intent` in the config file and the launch config.
    fn set_background(&mut self, intent: BackgroundIntent) -> Result<()> {
        if self.launch_config.background != Some(intent) {
            background::set_intent(intent)?;
        }
        self.launch_config.background = Some(intent);
        self.config.background = Some(intent);
        Ok(())
    }

    fn send(&self, body: ReplyBody) {
        let _ = self.replies.send(Reply {
            request: self.handled,
            body,
        });
    }

    /// Starts background work for the open database: as its host when this
    /// app gets the host lock, otherwise as a client that only syncs.
    fn spawn_background_sync(&mut self) {
        crate::startup::mark("background-sync-start");
        self.host_config.send_replace(hosted(&self.config));
        let blob_dir = self.blob_dir();
        self.background_sync = Some(tokio::spawn(run_background(Background {
            database: self.store.database(),
            path: self.database.clone(),
            hostable: self.database == self.launch_path && blob_dir.is_ok(),
            config: self.host_config.subscribe(),
            blob_dir: blob_dir.unwrap_or_default(),
            version: self.version.clone(),
            storage: self.storage.clone(),
            wake: self.sync_wake.clone(),
            stop: self.sync_stop.clone(),
            replies: self.replies.clone(),
            notifications: self.notifications.clone(),
            deliver: Arc::new(Notify::new()),
        })));
    }

    fn sync_work(&self) -> SyncWork {
        SyncWork {
            database: self.store.database(),
            path: self.database.clone(),
            config: self.config.clone(),
            storage: self.storage.clone(),
            replies: self.replies.clone(),
            request: self.handled,
        }
    }

    async fn sync_request(&mut self, request: SyncRequest) {
        let work = self.sync_work();
        match request {
            SyncRequest::Run(op) => self.run_sync_op(work, op),
            SyncRequest::Preview => {
                tokio::spawn(async move { work.preview().await });
            }
            SyncRequest::CheckJoin => {
                tokio::spawn(async move { work.check_join().await });
            }
            SyncRequest::LoadDevices => {
                tokio::spawn(async move { work.load_devices().await });
            }
            SyncRequest::Invite => {
                if !self
                    .invitation
                    .as_ref()
                    .is_some_and(|task| !task.is_finished())
                {
                    self.invitation = Some(tokio::spawn(async move { work.invite().await }));
                }
            }
            SyncRequest::CancelInvitation => {
                if work.cancel_invitation().await
                    && let Some(task) = self.invitation.take()
                {
                    task.abort();
                }
            }
        }
    }

    fn run_sync_op(&mut self, work: SyncWork, op: SyncOp) {
        if self.sync_busy.swap(true, Ordering::SeqCst) {
            self.send(ReplyBody::Notice(Toast::info(SYNC_BUSY)));
            return;
        }
        let busy = self.sync_busy.clone();
        tokio::spawn(async move {
            let finished = work.run(op).await;
            busy.store(false, Ordering::SeqCst);
            work.send(finished);
        });
    }

    async fn settings_data(&self) -> Result<SettingsData> {
        let database = self.store.database();
        Ok(SettingsData {
            workspaces: database
                .list_workspaces()
                .await?
                .into_iter()
                .map(|workspace| WorkspaceEntry {
                    key: workspace.key,
                    name: workspace.name,
                })
                .collect(),
            projects: self
                .store
                .projects
                .iter()
                .map(|project| ProjectEntry {
                    key: project.key.clone(),
                    name: project.name.clone(),
                    prefix: project.prefix.clone(),
                })
                .collect(),
            labels: self
                .store
                .label_usage()
                .await?
                .into_iter()
                .map(|usage| (usage.name, usage.task_count))
                .collect(),
            fields: database
                .list_metadata_fields(&self.store.active_workspace.id)
                .await?
                .into_iter()
                .map(|usage| (usage.field.key, usage.task_count))
                .collect(),
            commands: self
                .config
                .tui
                .commands
                .iter()
                .map(|command| (command.name.clone(), command.description.clone()))
                .collect(),
            reminders: (&self.config.reminders).into(),
            agent: launch::agent_setup(&self.config.agent.task_intake),
            background: background_settings(
                self.agent_app.is_some(),
                &self.launch_config,
                self.agent_database(),
            )
            .await,
        })
    }

    async fn send_settings(&self) {
        match self.settings_data().await {
            Ok(data) => self.send(ReplyBody::Settings(Box::new(data))),
            Err(error) => self.send(ReplyBody::Notice(failed("Could not load settings", &error))),
        }
    }

    async fn edit_settings(&mut self, edit: SettingsEdit) -> Result<String> {
        let database = self.store.database();
        Ok(match edit {
            SettingsEdit::NewWorkspace(name) => {
                let workspace = database.create_workspace(&name).await?;
                format!("Created workspace {}", workspace.name)
            }
            SettingsEdit::RenameWorkspace(key, name) => {
                let workspace = database.rename_workspace(&key, &name).await?;
                format!("Renamed workspace to {}", workspace.name)
            }
            SettingsEdit::NewProject { name, prefix } => {
                let prefix = (!prefix.is_empty()).then_some(prefix.as_str());
                let outcome = (self.store.database())
                    .create_project(&self.store.active_workspace, &name, prefix)
                    .await?;
                if !outcome.created {
                    return Err(anyhow!("Project {name} already exists"));
                }
                self.sync_wake.notify_one();
                self.store.refresh(None).await?;
                format!("Created project {name}")
            }
            SettingsEdit::EditProject { key, name, prefix } => {
                self.store.rename_project(&key, &name, &prefix).await?;
                format!("Saved project {name}")
            }
            SettingsEdit::DeleteProject(key) => {
                let result = self.store.delete_project(&key).await?;
                capitalised(&result.message)
            }
            SettingsEdit::NewLabel(name) => {
                self.store.create_label(name).await?;
                "Label created".to_string()
            }
            SettingsEdit::RenameLabel(old, new) => {
                self.store.rename_label(&old, new.clone()).await?;
                format!("Renamed label to {new}")
            }
            SettingsEdit::RenameField(old, new) => {
                database
                    .rename_metadata_field(&self.store.active_workspace, &old, &new)
                    .await?;
                format!("Renamed field to {new}")
            }
            SettingsEdit::Reminders(reminders) => {
                let config = RemindersConfig {
                    enabled: reminders.enabled,
                    digest_time: reminders.digest_time.clone(),
                    due_digest: reminders.due_digest,
                    available: reminders.available,
                };
                config.digest_time()?;
                let path = config_file_path()?;
                let current = &self.config.reminders;
                let bool_text = |value: bool| if value { "true" } else { "false" };
                for (key, old, new) in [
                    ("enabled", current.enabled, reminders.enabled),
                    ("due_digest", current.due_digest, reminders.due_digest),
                    ("available", current.available, reminders.available),
                ] {
                    if old != new {
                        config_edit::set_scalar(&path, "reminders", key, bool_text(new))?;
                    }
                }
                if current.digest_time != reminders.digest_time {
                    let quoted = format!("\"{}\"", reminders.digest_time);
                    config_edit::set_scalar(&path, "reminders", "digest_time", &quoted)?;
                }
                let turned_on = reminders.enabled && !current.enabled;
                let switched = reminders.enabled != current.enabled;
                self.config.reminders = config.clone();
                self.launch_config.reminders = config;
                self.host_config.send_replace(hosted(&self.config));
                if turned_on && self.agent_app.is_some() {
                    self.set_background(BackgroundIntent::On)?;
                }
                if switched {
                    self.reconcile_agent();
                }
                "Reminders saved".to_string()
            }
            SettingsEdit::SyncWhenQuit(on) => {
                let path = config_file_path()?;
                let value = if on { "true" } else { "false" };
                config_edit::set_scalar(&path, "sync", "enabled", value)?;
                self.launch_config.sync.enabled = on;
                self.config.sync.enabled = on;
                if on && self.agent_app.is_some() {
                    self.set_background(BackgroundIntent::On)?;
                }
                self.reconcile_agent();
                if on {
                    "Sync continues after Aven quits".to_string()
                } else {
                    "Sync runs only while Aven is open".to_string()
                }
            }
            SettingsEdit::TurnOnBackground => {
                self.set_background(BackgroundIntent::On)?;
                self.reconcile_agent();
                "Background agent turned on".to_string()
            }
        })
    }

    /// Takes up edits made to the config file since it was last read, and
    /// says whether it did. A file that no longer reads leaves the config as
    /// it was.
    fn reread_config(&mut self) -> bool {
        let Some((path, changed)) = self.config_file.as_mut() else {
            return false;
        };
        let now = modified(path);
        if now == *changed {
            return false;
        }
        *changed = now;
        let path = path.clone();
        match AppConfig::load_from_path(&path) {
            Ok(config) => {
                self.config = sync_ops::config_for(&self.database, &self.launch_path, &config);
                if config.desktop.keys != self.launch_config.desktop.keys {
                    self.send(ReplyBody::Keys(config.desktop.keys.clone()));
                }
                self.launch_config = config;
                self.host_config.send_replace(hosted(&self.config));
                true
            }
            Err(error) => {
                eprintln!("aven-desktop: {error:#}");
                false
            }
        }
    }

    /// Sends settings and the launcher's catalog again when the config file
    /// changed, so open Settings and an open launcher follow the edit as soon
    /// as it is saved.
    async fn watch_config(&mut self) {
        if !self.reread_config() {
            return;
        }
        self.reconcile_agent();
        self.send_settings().await;
        if let Ok(catalog) = self.launcher_catalog().await {
            self.send(ReplyBody::Launcher(Box::new(catalog)));
        }
    }

    /// Replaces the open database. The old one stays open if the new one fails.
    async fn switch_database(&mut self, path: PathBuf) -> Result<()> {
        if self.sync_busy.load(Ordering::SeqCst) {
            return Err(anyhow!(SYNC_BUSY));
        }
        let config = sync_ops::config_for(&path, &self.launch_path, &self.launch_config);
        let store = open_store(&path, &config).await?;
        if let Some(task) = self.background_sync.take() {
            task.abort();
        }
        if let Some(task) = self.invitation.take() {
            task.abort();
        }
        if let Some(read) = self.catalog.take() {
            read.task.abort();
        }
        let previous = (self.database.clone(), self.store.tasks.len());
        self.store.database().close().await;
        self.store = store;
        self.watch_outside_writes().await;
        self.fills.clear();
        self.database = path.clone();
        self.config = config;
        self.selected = None;
        self.arrange = Arrange::default();
        self.undoable.clear();
        self.kept.clear();
        self.welcome = welcome_due(&self.store.database()).await;
        self.spawn_background_sync();
        self.send(ReplyBody::DatabaseOpened {
            path,
            tasks: self.store.tasks.len(),
            previous: Some(previous),
        });
        Ok(())
    }

    async fn open_database(&mut self, path: PathBuf) -> bool {
        let opened = match sync_ops::check_database_path(&path) {
            Ok(()) => self.switch_database(path.clone()).await,
            Err(error) => Err(error),
        };
        match opened {
            Ok(()) => {
                self.outside_change().await;
                self.send_settings().await;
                true
            }
            Err(error) => {
                self.send(ReplyBody::DatabaseFailed(DatabaseError::new(path, &error)));
                false
            }
        }
    }

    async fn restore(&mut self, archive: PathBuf) {
        if self.sync_busy.load(Ordering::SeqCst) {
            self.send(ReplyBody::Notice(Toast::info(SYNC_BUSY)));
            return;
        }
        match sync_ops::restore_to_new(&self.database, &self.launch_config, &archive).await {
            Ok(path) => {
                if self.open_database(path).await {
                    self.send(ReplyBody::Notice(Toast::done("Backup restored")));
                }
            }
            Err(error) => self.send(ReplyBody::Notice(failed("Could not restore", &error))),
        }
    }

    async fn backup(&self) -> Result<PathBuf> {
        let path =
            sync_ops::write_backup(&self.store.database(), &self.database, &self.blob_dir()?)
                .await?;
        Ok(path)
    }

    async fn export(&self) -> Result<PathBuf> {
        let path = sync_ops::write_export(&self.store.database(), &self.database).await?;
        Ok(path)
    }

    /// Edits made before joined tasks are installed would make the engine
    /// refuse the installation, so joining pauses them.
    async fn paused_by_join(&self) -> bool {
        matches!(
            local_phase(&self.store.database()).await,
            Ok(LocalPhase::JoinIncomplete)
        )
    }

    async fn metadata_matches(&self, filter: &MetaFilter) -> Result<HashSet<TaskId>> {
        let keys = vec![filter.key.clone()];
        let filters = TaskFilters {
            has_metadata: if filter.present {
                keys.clone()
            } else {
                Vec::new()
            },
            missing_metadata: if filter.present { Vec::new() } else { keys },
            ..self.store.view_state.filters()
        };
        let items = self
            .store
            .database()
            .list_task_summary_items_from_current_projection(
                &self.store.active_workspace.id,
                filters,
                TaskQueryMode::Flat,
                TaskSort::Updated,
                SortDirection::Desc,
                None,
            )
            .await?;
        Ok(items.into_iter().map(|item| item.task.id).collect())
    }

    /// Sends the catalog unless the newest read still holds: only a commit or
    /// another workspace changes it. Reads off the actor, because the read
    /// covers every task and commands should not queue behind it.
    async fn send_catalog(&mut self) {
        let database = self.store.database();
        let workspace = self.store.active_workspace.id.clone();
        // Before the read, so a commit during it causes another.
        let commits = database.commit_version().await.ok().flatten();
        if let Some(read) = &self.catalog
            && commits.is_some()
            && read.commits == commits
            && read.workspace == workspace
            && !read.failed.load(Ordering::SeqCst)
        {
            return;
        }
        // An older catalog must not arrive after this one. Stopped out here,
        // because the new task may itself be stopped before it starts.
        let previous = self.catalog.take().map(|read| read.task);
        if let Some(previous) = &previous {
            previous.abort();
        }
        let failed = Arc::new(AtomicBool::new(false));
        let replies = self.replies.clone();
        let request = self.handled;
        let task = tokio::spawn({
            let workspace = workspace.clone();
            let failed = failed.clone();
            async move {
                if let Some(previous) = previous {
                    let _ = previous.await;
                }
                match catalog(&database, &workspace).await {
                    Ok(catalog) => {
                        let body = ReplyBody::Catalog(catalog);
                        let _ = replies.send(Reply { request, body });
                    }
                    Err(error) => {
                        tracing::warn!(%error, "could not read the task catalog");
                        failed.store(true, Ordering::SeqCst);
                    }
                }
            }
        });
        self.catalog = Some(CatalogRead {
            workspace,
            commits,
            task,
            failed,
        });
    }

    async fn send_list(&mut self) {
        self.arrange.allowed = match self.arrange.metadata.clone() {
            Some(filter) => self.metadata_matches(&filter).await.ok(),
            None => None,
        };
        let mut list = arranged_snapshot(&self.store, Local::now(), &self.arrange);
        // Tasks from anywhere, such as a join or the CLI, end the welcome.
        if self.welcome {
            self.welcome = welcome_due(&self.store.database()).await;
        }
        list.welcome = self.welcome;
        if let Ok(fields) = self.store.metadata_fields().await {
            list.fields = fields.into_iter().map(|field| field.key).collect();
        }
        self.send(ReplyBody::List(Box::new(list)));
        self.send_catalog().await;
    }

    /// A desktop launch has no directory to infer a project from, so a new task
    /// joins the scoped project or the first one.
    fn project_for_new_task(&self) -> Option<String> {
        if let TaskScope::Project(project) = &self.store.view_state.scope {
            return Some(project.clone());
        }
        self.store
            .projects
            .first()
            .map(|project| project.key.clone())
    }

    /// A workspace with no projects gets one for its first task. Inference from
    /// the working directory is skipped: a desktop launch has none worth using,
    /// and the welcome has already shown the name.
    async fn create_first_project(&mut self, name: Option<&str>) -> Result<String> {
        let name = name.map_or_else(
            || first_project_name(&self.store.active_workspace.name),
            str::to_string,
        );
        let outcome = (self.store.database())
            .create_project(&self.store.active_workspace, &name, None)
            .await?;
        self.store.refresh(None).await?;
        Ok(outcome.project.key)
    }

    /// Refreshes the projection. Hiding the selected task is left for the next
    /// refresh after selection moves on, so its row stays under the cursor.
    async fn refresh(&mut self) -> Result<()> {
        let selected = self.selected.clone();
        let kept = self.rows_to_keep(None);
        // Before the load, so a failed one is not tried again at every poll.
        self.lingering.clear();
        self.store.refresh(selected.as_ref()).await?;
        self.put_back(kept).await
    }

    /// Where the rows are that stay listed through a load, even if the view no
    /// longer has them: the selected one and `finished`.
    fn rows_to_keep(&self, finished: Option<&TaskId>) -> Vec<(usize, TaskId)> {
        let kept = |id: &TaskId| self.selected.as_ref() == Some(id) || finished == Some(id);
        let rows = self.store.tasks.iter().map(|item| &item.task.id);
        rows.enumerate()
            .filter(|(_, id)| kept(id))
            .map(|(at, id)| (at, id.clone()))
            .collect()
    }

    async fn put_back(&mut self, kept: Vec<(usize, TaskId)>) -> Result<()> {
        self.lingering.clear();
        // The session keeps finished rows itself, in its Done group.
        let gathers_done = !view_info(&self.store, &self.arrange).lists_closed();
        for (at, id) in kept {
            if self.store.tasks.iter().all(|item| item.task.id != id)
                && let Some(item) = self.store.load_task_item(&id).await?
                && !item.task.deleted
            {
                if !(gathers_done && item.task.status.is_terminal()) {
                    self.lingering.push(id);
                }
                self.store.insert_task(at.min(self.store.tasks.len()), item);
            }
        }
        Ok(())
    }

    /// Whether a row the view lost is still listed without being selected.
    fn left_a_row(&self) -> bool {
        let mut rows = self.lingering.iter();
        rows.any(|id| self.selected.as_ref() != Some(id))
    }

    /// Runs `steps` that each ask the store for a load, then loads once.
    async fn loading_once<T>(
        &mut self,
        steps: impl AsyncFnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        if !self.store.hold_loads() {
            return Box::pin(steps(self)).await;
        }
        // Boxed, so the steps' futures don't grow every command's.
        let done = Box::pin(steps(self)).await;
        let loaded = self.store.release_loads().await;
        let done = done?;
        loaded?;
        Ok(done)
    }

    /// Like [`Self::loading_once`] for writes, which stand when the load after
    /// them fails.
    async fn writing_once<T>(
        &mut self,
        writes: impl AsyncFnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.store.hold_loads();
        let done = Box::pin(writes(self)).await;
        let loaded = self.store.release_loads().await;
        let done = done?;
        loaded.map_err(committed_mutation_error)?;
        Ok(done)
    }

    /// Resolves a task, bringing back one the view keeps but the store dropped.
    async fn selection(&mut self, id: &TaskId) -> Result<TaskSelection> {
        if self.store.tasks.iter().all(|item| &item.task.id != id)
            && let Some(item) = self.store.load_task_item(id).await?
        {
            self.store.insert_task(self.store.tasks.len(), item);
        }
        let index = self.store.tasks.iter().position(|item| &item.task.id == id);
        index
            .and_then(|index| {
                TaskSelection::resolve(&self.store.tasks, &BTreeSet::new(), Some(index))
            })
            .ok_or_else(|| anyhow!("That task is no longer in this view"))
    }

    fn subject(&self, id: &TaskId) -> Option<Subject> {
        let item = self.store.tasks.iter().find(|item| item.task.id == *id)?;
        Some(Subject {
            reference: item.display_ref.clone(),
            project_key: item.task.project_key.clone(),
        })
    }

    fn blob_dir(&self) -> Result<PathBuf> {
        resolve_blob_dir(&self.database, &self.config)
    }

    /// Images with a local preview built on demand, as the TUI does.
    async fn images(&self, item: &TaskListItem) -> Vec<Image> {
        let Ok(blob_dir) = self.blob_dir() else {
            return Vec::new();
        };
        let quota = self.config.local.attachment_lifecycle.preview_quota_bytes;
        let mut images = Vec::new();
        for attachment in item.attachments.iter().filter(|image| !image.deleted) {
            let built = load_preview_png(&blob_dir, &attachment.sha256, quota).await;
            images.push(Image {
                id: attachment.attachment_id.clone(),
                name: attachment.filename.clone().unwrap_or_default(),
                alt: attachment.alt_text.clone().unwrap_or_default(),
                preview: built
                    .ok()
                    .and_then(|_| cached_preview_path(&blob_dir, &attachment.sha256).ok()),
            });
        }
        images
    }

    /// An epic's children by id, without those that cannot be read. One bad
    /// child fails a batch, so a failed batch is read again child by child.
    async fn child_items(
        &self,
        item: &TaskListItem,
        display_refs: &DisplayRefContext,
    ) -> HashMap<TaskId, TaskListItem> {
        let ids: Vec<TaskId> = (item.epic_children.iter())
            .map(|link| link.task_id.clone())
            .collect();
        if ids.is_empty() {
            return HashMap::new();
        }
        let store = &self.store;
        let batch = store.load_task_items_with_display_refs(&ids, display_refs);
        let items = match batch.await {
            Ok(items) => items,
            Err(_) => {
                let mut items = Vec::new();
                for id in &ids {
                    let child = store.load_task_item_with_display_refs(id, display_refs);
                    items.extend(child.await.ok().flatten());
                }
                items
            }
        };
        items
            .into_iter()
            .map(|item| (item.task.id.clone(), item))
            .collect()
    }

    /// An epic's children with what `kidRow` says about each. A child that
    /// cannot be read stays out of the section until the next load.
    async fn children(&self, item: &TaskListItem, display_refs: &DisplayRefContext) -> Vec<Child> {
        let today = Local::now().date_naive();
        let items = self.child_items(item, display_refs).await;
        let mut children = Vec::new();
        for link in &item.epic_children {
            let Some(child) = items.get(&link.task_id) else {
                continue;
            };
            let blocker = child
                .depends_on
                .iter()
                .find(|blocker| blocker.unresolved)
                .map(|blocker| blocker.display_ref.clone());
            let hidden = child
                .task
                .available_at
                .as_deref()
                .and_then(parse_local_timestamp)
                .filter(|at| *at > Local::now());
            let note = match (&hidden, &blocker) {
                (Some(at), _) => {
                    format!("Hidden until {}", available_text(&at.to_rfc3339(), today))
                }
                (None, Some(_)) if child.task.status == TaskStatus::Active => "Blocked".to_string(),
                (None, Some(blocker)) => format!("Waits on {blocker}"),
                (None, None) => String::new(),
            };
            let waiting = hidden.is_some() || blocker.is_some();
            children.push(Child {
                link: dependency(link),
                group: child_group(child.task.status, waiting),
                note,
                due: child
                    .task
                    .due_on
                    .as_deref()
                    .map(|due| due_text(due, today))
                    .unwrap_or_default(),
            });
        }
        children
    }

    async fn send_series(&mut self, id: &RecurrenceSeriesId) {
        match self.series_detail(id).await {
            Ok(detail) => self.send(ReplyBody::Series(Box::new(detail))),
            Err(error) => self.send(ReplyBody::RefreshFailed(error.to_string())),
        }
    }

    async fn series_detail(&self, id: &RecurrenceSeriesId) -> Result<SeriesDetail> {
        const HISTORY: usize = 20;
        let detail = self.store.recurrence_detail_for_series(id).await?;
        let history = self
            .store
            .recurrence_history_for_series(id, Utc::now(), 0, HISTORY)
            .await?;
        let series = &detail.series;
        let current = detail.current_occurrence.as_ref();
        let slot = detail.summary.current_slot_on.clone();
        let reference = detail.summary.current_task_ref.clone();
        Ok(SeriesDetail {
            id: id.clone(),
            reference: detail.summary.series_ref.clone(),
            title: series.title.clone(),
            description: series.description.clone(),
            state: series.state,
            rule: detail.summary.rule_label.clone(),
            schedule: series_schedule(series),
            due: match series.due_policy {
                RecurrenceDuePolicy::SameDay => "Same day".to_string(),
                RecurrenceDuePolicy::None => "None".to_string(),
            },
            timezone: series.timezone.to_string(),
            after: slot.as_deref().and_then(|slot| slot_after(series, slot)),
            current: current
                .and_then(|occurrence| occurrence.task_id.clone())
                .zip(slot.zip(reference))
                .map(|(id, (slot, reference))| Occurrence {
                    id,
                    reference,
                    slot,
                }),
            // Matches the TUI's availability rule for skipping.
            skippable: current.is_some_and(|occurrence| {
                occurrence.outcome.is_none()
                    && occurrence.projection_state == RecurrenceProjectionState::Projected
            }),
            history: history
                .items
                .iter()
                .map(|entry| {
                    let kind = match entry.kind {
                        RecurrenceHistoryKind::Completed => "completed",
                        RecurrenceHistoryKind::Skipped => "skipped",
                        RecurrenceHistoryKind::Missed => "missed",
                        RecurrenceHistoryKind::Paused => "paused",
                    };
                    (entry.slot_on.clone().unwrap_or_default(), kind.to_string())
                })
                .collect(),
        })
    }

    /// Resolves exactly `ids`, refusing if any of them is gone, so a write can
    /// never land on tasks that took their place.
    async fn marked(&mut self, ids: &[TaskId]) -> Result<TaskSelection> {
        for id in ids {
            if self.store.tasks.iter().all(|item| &item.task.id != id)
                && let Some(item) = self.store.load_task_item(id).await?
            {
                self.store.insert_task(self.store.tasks.len(), item);
            }
        }
        let marks: BTreeSet<TaskId> = ids.iter().cloned().collect();
        TaskSelection::resolve(&self.store.tasks, &marks, None)
            .filter(|selection| selection.len() == marks.len())
            .ok_or_else(|| anyhow!("A marked task is no longer available"))
    }

    async fn bulk(&mut self, ids: &[TaskId], bulk: &Bulk) -> Result<Outcome> {
        let selection = self.marked(ids).await?;
        let message = match bulk {
            Bulk::Status(status) => {
                let done = self
                    .store
                    .mutate_status_selection(&selection, *status, false);
                done.await?.message
            }
            Bulk::Priority(priority) => {
                let change = PriorityMutation::Set(*priority);
                self.store
                    .mutate_priority_selection(&selection, change)
                    .await?
                    .message
            }
            Bulk::Schedule {
                available_at,
                due_on,
            } => {
                let mut messages = Vec::new();
                if let Some(value) = available_at {
                    let field = TaskDateField::Availability;
                    let done =
                        self.store
                            .mutate_date_selection(&selection, field, value.clone(), false);
                    messages.push(done.await?.message);
                }
                if let Some(value) = due_on {
                    let field = TaskDateField::Due;
                    let done =
                        self.store
                            .mutate_date_selection(&selection, field, value.clone(), false);
                    messages.push(done.await?.message);
                }
                messages.join(" · ")
            }
            Bulk::Project(project) => {
                self.store
                    .mutate_project_selection(&selection, project.clone())
                    .await?
                    .message
            }
            Bulk::Labels { selected, partial } => {
                self.store
                    .mutate_labels_selection(&selection, selected.clone(), partial.clone())
                    .await?
                    .message
            }
            Bulk::Deleted(deleted) => {
                let done = self
                    .store
                    .mutate_deleted_selection(&selection, *deleted, false);
                let message = done.await?.message;
                if *deleted {
                    return Ok(Outcome::saved(said(&message))
                        .with_go("Show deleted", Command::FilterDeleted(DeletedFilter::Show)));
                }
                message
            }
            Bulk::Epic(epic) => return self.add_to_epic(ids, epic).await,
        };
        Ok(Outcome::saved(said(&message)))
    }

    async fn epic_context(&self, epic: &TaskId) -> Result<EpicContext> {
        let item = self
            .store
            .load_task_item(epic)
            .await?
            .ok_or_else(|| anyhow!("That epic no longer exists"))?;
        Ok(EpicContext {
            epic_id: item.task.id,
            display_ref: item.display_ref,
            project_key: item.task.project_key,
        })
    }

    /// Core takes one child at a time, so each leaves its own undo entry.
    async fn add_to_epic(&mut self, ids: &[TaskId], epic: &TaskId) -> Result<Outcome> {
        let context = self.epic_context(epic).await?;
        let mut last = String::new();
        for (at, id) in ids.iter().enumerate() {
            let added = self
                .store
                .add_epic_child(context.clone(), id.clone())
                .await?;
            last = added.message.message;
            if added.changed && at + 1 < ids.len() {
                self.undoable.push(said(&last));
            }
        }
        Ok(Outcome::saved(if ids.len() == 1 {
            said(&last)
        } else {
            Toast::done(format!(
                "Added {} tasks to {}",
                ids.len(),
                context.display_ref
            ))
        }))
    }

    async fn review(&self, exclude: &[TaskId]) -> Result<(Vec<ReviewCard>, usize)> {
        let store = &self.store;
        let scope = self.store.view_state.scope.clone();
        let project = match &scope {
            TaskScope::Workspace => None,
            TaskScope::Project(project) => Some(project.clone()),
        };
        let items = store
            .database()
            .list_task_items(
                &store.active_workspace.id,
                TaskFilters {
                    project: project.clone(),
                    statuses: ["inbox", "todo", "active"].map(str::to_string).to_vec(),
                    exclude_epics: true,
                    availability: TaskAvailabilityFilter::Available,
                    ..TaskFilters::default()
                },
                TaskQueryMode::Flat,
                TaskSort::Created,
                SortDirection::Asc,
            )
            .await?;
        let reviews = store.database().triage_reviews().await?;
        let now = now_seconds();
        let candidates: Vec<(TaskListItem, TriageReason)> = items
            .into_iter()
            .filter(|item| !exclude.contains(&item.task.id))
            .filter_map(|item| {
                let reason = triage_reason(&item.task, &item.queue, now)?;
                let reviewed = reviews.get(item.task.id.as_str()).copied();
                (!triage_review_current(reason, reviewed, now)).then_some((item, reason))
            })
            .collect();
        let total = candidates.len();
        let cards: Vec<ReviewCard> = review_page(candidates)
            .into_iter()
            .map(|(item, reason)| ReviewCard {
                id: item.task.id,
                why: match reason {
                    TriageReason::Inbox => "In the inbox, needs a decision".to_string(),
                    _ => {
                        let days = item.queue.idle_days.unwrap_or(0);
                        format!("No activity for {days} days")
                    }
                },
                stale: reason != TriageReason::Inbox,
            })
            .collect();
        let more = total - cards.len();
        Ok((cards, more))
    }

    async fn keep(&mut self, id: &TaskId) -> Result<Outcome> {
        let item = self
            .store
            .load_task_item(id)
            .await?
            .ok_or_else(|| anyhow!("That task no longer exists"))?;
        let now = now_seconds();
        let previous = self
            .store
            .database()
            .set_triage_review(id.as_str(), Some(now), now)
            .await?;
        self.kept.insert(id.clone(), previous);
        let window = match item.task.status {
            TaskStatus::Active => Some(STALE_ACTIVE_DAYS),
            TaskStatus::Todo => Some(STALE_TODO_DAYS),
            _ => None,
        };
        let subject = Some(Subject {
            reference: item.display_ref,
            project_key: item.task.project_key,
        });
        let kept =
            Toast::done(format!("Stays {}", status_label(item.task.status))).subject(subject);
        Ok(Outcome::saved(match window {
            Some(days) => kept.detail(format!("Back in triage in {days} days")),
            None => kept,
        })
        .final_write())
    }

    async fn unkeep(&mut self, id: &TaskId) -> Result<Outcome> {
        let Some(previous) = self.kept.remove(id) else {
            return Ok(Outcome::default());
        };
        let now = now_seconds();
        self.store
            .database()
            .set_triage_review(id.as_str(), previous, now)
            .await?;
        Ok(Outcome::saved(Toast::done("Keep undone")).final_write())
    }

    /// The report goes through `gh` off the actor, as publishing can take a while.
    async fn publish_gist(&mut self, id: &TaskId) {
        let blob_dir = self.blob_dir();
        let report = match blob_dir {
            Ok(blob_dir) => self.store.task_full_report(&blob_dir, id).await,
            Err(error) => Err(error),
        };
        let report = match report {
            Ok(Some(report)) => report,
            Ok(None) => {
                let message = "could not prepare gist: that task no longer exists";
                self.send(ReplyBody::Gist(Err(message.to_string())));
                return;
            }
            Err(error) => {
                let message = format!("could not prepare gist: {error:#}");
                self.send(ReplyBody::Gist(Err(message)));
                return;
            }
        };
        let markdown = aven_host::task_render::task_gist_markdown(&report);
        let filename = aven_host::task_render::gist_filename(&report);
        let description = aven_host::task_render::gist_description(&report);
        let replies = self.replies.clone();
        let request = self.handled;
        tokio::spawn(async move {
            let run = tokio::task::spawn_blocking(move || {
                create_secret_gist(OsStr::new("gh"), &markdown, &filename, &description)
            })
            .await;
            let result = run
                .map_err(anyhow::Error::from)
                .and_then(|result| result)
                .map_err(|error| format!("gist creation failed: {error:#}"));
            let body = ReplyBody::Gist(result);
            let _ = replies.send(Reply { request, body });
        });
    }

    async fn send_detail(&mut self, id: &TaskId) {
        let read = async {
            let display_refs = self.store.detail_display_refs().await?;
            let item = self
                .store
                .load_task_item_with_display_refs(id, &display_refs)
                .await?;
            Ok::<_, anyhow::Error>(item.map(|item| (item, display_refs)))
        };
        match read.await {
            Ok(Some((item, display_refs))) => {
                let images = self.images(&item).await;
                let mut detail = detail_with(&item, Local::now(), images);
                detail.children = self.children(&item, &display_refs).await;
                // Conflicts on a recurring task can sit on its series.
                detail.conflicts = self
                    .store
                    .conflict_targets_for(&item)
                    .await
                    .unwrap_or_default();
                self.send(ReplyBody::Detail(Box::new(detail)));
            }
            Ok(None) => {}
            Err(error) => self.send(ReplyBody::RefreshFailed(error.to_string())),
        }
    }

    /// Keeps each view's column choice.
    async fn show_view(&mut self, query: TaskQuery) -> Result<()> {
        self.loading_once(async |actor| actor.switch_view(query).await)
            .await
    }

    async fn switch_view(&mut self, query: TaskQuery) -> Result<()> {
        if self.store.view_state.layout == TaskLayout::Columns {
            let current = self.store.view_state.query;
            self.column_views.retain(|view| *view != current);
            self.column_views.push(current);
        } else {
            let current = self.store.view_state.query;
            self.column_views.retain(|view| *view != current);
        }
        if self.store.view_state.layout != TaskLayout::List {
            let mut state = self.store.view_state.clone();
            state.layout = TaskLayout::List;
            self.store
                .restore_view_state_with_restore(state, &SelectionRestore::Default)
                .await?;
        }
        self.store
            .show_view_restoring(query, &SelectionRestore::Default)
            .await?;
        if query == TaskQuery::Queue {
            self.arrange.order = ViewOrder::default();
        }
        if self.column_views.contains(&query) {
            self.set_columns(true).await?;
        }
        Ok(())
    }

    async fn show_recurring(&mut self, lifecycle: RecurrenceSeriesLifecycleFilter) -> Result<()> {
        self.loading_once(async |actor| {
            if actor.store.view_state.query != TaskQuery::Recurring {
                actor.switch_view(TaskQuery::Recurring).await?;
            }
            actor
                .set_filters(|state| state.recurring.lifecycle = lifecycle)
                .await
        })
        .await
    }

    async fn set_columns(&mut self, on: bool) -> Result<()> {
        let mut state = self.store.view_state.clone();
        state.layout = if on {
            TaskLayout::Columns
        } else {
            TaskLayout::List
        };
        self.store
            .restore_view_state_with_restore(state, &SelectionRestore::Default)
            .await?;
        Ok(())
    }

    async fn set_filters(&mut self, change: impl FnOnce(&mut TaskViewState)) -> Result<()> {
        let mut state = self.store.view_state.clone();
        change(&mut state);
        self.store
            .restore_view_state_with_restore(state, &SelectionRestore::Default)
            .await?;
        Ok(())
    }

    async fn search(&mut self, input: &SearchInput) -> Result<()> {
        let text = input.text.trim().to_string();
        let results = self
            .store
            .database()
            .search_task_items(
                &self.store.active_workspace.id,
                TaskSearchQuery {
                    text: text.clone(),
                    project: input.project.clone(),
                    metadata: Vec::new(),
                    has_metadata: Vec::new(),
                    missing_metadata: Vec::new(),
                    include_deleted: input.deleted,
                    limit: 100,
                },
            )
            .await?;
        let mut state = self.store.view_state.clone();
        state.scope = input
            .project
            .clone()
            .map_or(TaskScope::Workspace, TaskScope::Project);
        state.set_query(TaskQuery::Search);
        state.layout = TaskLayout::List;
        state.projection_origin = TaskProjectionOrigin::Search {
            query: text,
            task_ids: results
                .iter()
                .map(|result| result.item.task.id.clone())
                .collect(),
        };
        state.filter_modifiers = Default::default();
        self.arrange.metadata = None;
        self.store
            .restore_view_state_with_restore(state, &SelectionRestore::Default)
            .await?;
        Ok(())
    }

    /// Recent actions lists changes, not the tasks still loaded behind them.
    fn listed(&self, id: &TaskId) -> bool {
        self.store.view_state.query != TaskQuery::RecentActions
            && self.store.tasks.iter().any(|item| item.task.id == *id)
    }

    /// Widens the view one step at a time until the task is in it, then falls
    /// back to showing it alone.
    async fn goto(&mut self, id: &TaskId) -> Result<()> {
        let item = self
            .store
            .load_task_item(id)
            .await?
            .ok_or_else(|| anyhow!("That task no longer exists"))?;
        if item.task.deleted {
            self.set_filters(|state| {
                state.filter_modifiers.include_deleted = true;
                state.filter_modifiers.deleted_only = false;
            })
            .await?;
        }
        if self.listed(id) {
            return Ok(());
        }
        self.set_filters(|state| state.scope = TaskScope::Workspace)
            .await?;
        if self.listed(id) {
            return Ok(());
        }
        let home = if is_deferred(&item, Local::now()) {
            TaskQuery::Upcoming
        } else if item.task.status.is_terminal() {
            TaskQuery::Done
        } else {
            TaskQuery::Queue
        };
        self.show_view(home).await?;
        if self.listed(id) {
            return Ok(());
        }
        let deleted = item.task.deleted;
        self.arrange.metadata = None;
        self.set_filters(|state| {
            state.filter_modifiers = Default::default();
            state.filter_modifiers.include_deleted = deleted;
        })
        .await?;
        if self.listed(id) {
            self.send(ReplyBody::Notice(Toast::info(
                "Filters cleared to show this task",
            )));
            return Ok(());
        }
        self.store.show_task_by_id(id.clone()).await?;
        Ok(())
    }

    /// Runs a command that changes what is shown, not what is stored.
    async fn navigate(&mut self, command: &Command) -> Result<()> {
        match command {
            Command::ShowView(query) => self.show_view(*query).await,
            Command::ShowDue => {
                self.loading_once(async |actor| {
                    actor.switch_view(TaskQuery::Overdue).await?;
                    actor
                        .set_filters(|state| state.filter_modifiers.due_today = true)
                        .await
                })
                .await
            }
            Command::SetClosed(closed) => {
                let closed = if *closed {
                    ClosedTaskVisibility::Included
                } else {
                    ClosedTaskVisibility::Default
                };
                self.set_filters(|state| state.filter_modifiers.closed = closed)
                    .await
            }
            Command::ShowRecurring(lifecycle) => self.show_recurring(*lifecycle).await,
            Command::OpenSeries(id) => {
                let lifecycle = self.store.view_state.recurring.lifecycle;
                self.show_recurring(lifecycle).await?;
                if self
                    .store
                    .recurrence_series
                    .iter()
                    .all(|item| item.series.id != *id)
                {
                    self.show_recurring(RecurrenceSeriesLifecycleFilter::All)
                        .await?;
                }
                self.send(ReplyBody::SelectSeries(id.clone()));
                Ok(())
            }
            Command::ShowProject(project) => {
                let target = project
                    .clone()
                    .map_or(TaskScopeTarget::Workspace, TaskScopeTarget::Project);
                self.store
                    .show_scope_restoring(target, &SelectionRestore::Default)
                    .await?;
                Ok(())
            }
            Command::SwitchWorkspace(key) => {
                self.arrange = Arrange::default();
                self.store.switch_workspace(key.clone()).await?;
                Ok(())
            }
            Command::FilterLabel(label) => {
                let label = label.clone();
                self.set_filters(|state| state.filter_modifiers.label = label)
                    .await
            }
            Command::FilterPriority(priority) => {
                let priority = priority.map(|priority| priority.to_string());
                self.set_filters(|state| state.filter_modifiers.priority = priority)
                    .await
            }
            Command::FilterDeleted(filter) => {
                let filter = *filter;
                self.set_filters(|state| {
                    let modifiers = &mut state.filter_modifiers;
                    modifiers.include_deleted = filter == DeletedFilter::Show;
                    modifiers.deleted_only = filter == DeletedFilter::Only;
                })
                .await
            }
            Command::FilterMetadata(filter) => {
                self.arrange.metadata = filter.clone();
                Ok(())
            }
            Command::ClearFilters => {
                self.arrange.metadata = None;
                self.set_filters(|state| state.filter_modifiers = Default::default())
                    .await
            }
            Command::SetOrder(order) => {
                self.arrange.order = *order;
                let from_queue = self.store.view_state.query == TaskQuery::Queue;
                let core = match order {
                    ViewOrder::Priority | ViewOrder::Available => TaskOrder::Priority,
                    ViewOrder::Due => TaskOrder::DueOn,
                    ViewOrder::Created => TaskOrder::Created,
                    ViewOrder::Updated => TaskOrder::Updated,
                    ViewOrder::Project => TaskOrder::Project,
                    ViewOrder::Title => TaskOrder::Title,
                };
                self.loading_once(async |actor| {
                    let store = &mut actor.store;
                    store
                        .set_order_restoring(core, &SelectionRestore::Default)
                        .await?;
                    if from_queue && actor.column_views.contains(&TaskQuery::Open) {
                        actor.set_columns(true).await?;
                    }
                    Ok(())
                })
                .await
            }
            Command::ReverseOrder => {
                let from_queue = self.store.view_state.query == TaskQuery::Queue;
                self.loading_once(async |actor| {
                    let store = &mut actor.store;
                    store
                        .reverse_sort_restoring(&SelectionRestore::Default)
                        .await?;
                    if from_queue && actor.column_views.contains(&TaskQuery::Open) {
                        actor.set_columns(true).await?;
                    }
                    Ok(())
                })
                .await
            }
            Command::SetGroup(group) => {
                self.arrange.group = *group;
                Ok(())
            }
            Command::SetColumns(on) => self.set_columns(*on).await,
            Command::Search(input) => self.search(input).await,
            Command::Goto(id) => {
                self.goto(id).await?;
                self.selected = Some(id.clone());
                self.send(ReplyBody::Select(id.clone()));
                Ok(())
            }
            _ => Ok(()),
        }
    }

    async fn add_image(
        &mut self,
        id: &TaskId,
        image: &PendingImage,
        alt: String,
        optimization: ImageOptimizationPolicy,
    ) -> Result<()> {
        let blob_dir = self.blob_dir()?;
        let policy = self.config.local.attachment_lifecycle.policy();
        self.store
            .attachment_worker_context()
            .add_ordered_attachment(
                &blob_dir,
                policy,
                id,
                Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true),
                TaskAttachmentAddInput {
                    attachment_id: new_id(),
                    input: attachment_input(image, alt, optimization),
                },
            )
            .await?;
        Ok(())
    }

    /// Core keeps no way to change alt text, so the image is added again with the
    /// new text and the old copy is removed. Its stored bytes are kept as they
    /// are, whatever the optimization setting.
    async fn set_image_alt(&mut self, id: &TaskId, image: &str, alt: &str) -> Result<()> {
        let item = self
            .store
            .load_task_item(id)
            .await?
            .ok_or_else(|| anyhow!("That task no longer exists"))?;
        let attachment = item
            .attachments
            .iter()
            .find(|attachment| attachment.attachment_id == image)
            .ok_or_else(|| anyhow!("That image no longer exists"))?;
        let path = object_path(&self.blob_dir()?, &attachment.sha256)?;
        let bytes = std::fs::read(path).context("This image has not finished downloading")?;
        let pending = PendingImage {
            name: attachment.filename.clone().unwrap_or_default(),
            bytes: Arc::new(bytes),
            pasted: false,
        };
        self.add_image(
            id,
            &pending,
            alt.to_string(),
            ImageOptimizationPolicy::Preserve,
        )
        .await?;
        self.store.delete_attachment(image).await
    }

    /// Creates `task`. An unreviewed task says which task it made in the
    /// launcher's words and leaves the selection where it is.
    async fn create(&mut self, task: &NewTask, unreviewed: bool) -> Result<Outcome> {
        let parsed = parse_schedule_input(&task.schedule)?;
        if task.replaces.is_some() && !matches!(parsed, ParsedScheduleInput::Recurring { .. }) {
            anyhow::bail!("A replacement needs a repeating schedule");
        }
        let project = match task.project.clone().or_else(|| self.project_for_new_task()) {
            Some(project) => project,
            None => {
                self.create_first_project(task.first_project.as_deref())
                    .await?
            }
        };
        let project = Some(project);
        let (available_at, due_on) = match parsed {
            ParsedScheduleInput::None => (None, None),
            ParsedScheduleInput::Once {
                available_at,
                due_on,
            } => (
                Some(available_at)
                    .filter(|at| !at.is_empty())
                    .map(|at| parse_available_at_input(&at))
                    .transpose()?
                    .filter(|at| !at.is_empty()),
                Some(due_on)
                    .filter(|due| !due.is_empty())
                    .map(|due| parse_due_on_input(&due))
                    .transpose()?
                    .filter(|due| !due.is_empty()),
            ),
            ParsedScheduleInput::Recurring { .. } => {
                return self.create_recurring(task, project, unreviewed).await;
            }
        };
        let deferred = available_at.is_some();
        let draft = TaskDraft {
            title: task.title.clone(),
            description: task.description.clone(),
            project,
            status: task.status.clone(),
            priority: task.priority.clone(),
            source: TaskSource::Unknown,
            labels: task.labels.clone(),
            metadata: metadata_inputs(&task.metadata),
            available_at,
            due_on,
            is_epic: task.is_epic,
        };
        let completion = if task.images.is_empty() {
            self.store.create_task_completion(draft, None).await?
        } else {
            let setting = self.config.local.image_optimization;
            let attachments = task
                .images
                .iter()
                .map(|image| {
                    let input = attachment_input(image, String::new(), image.optimization(setting));
                    PendingTaskAttachment::new(new_id(), input)
                })
                .collect();
            let blob_dir = self.blob_dir()?;
            let policy = self.config.local.attachment_lifecycle.policy();
            self.store
                .create_task_with_attachments_completion(
                    draft,
                    None,
                    &blob_dir,
                    policy,
                    attachments,
                )
                .await?
        }
        .committed()?;
        if unreviewed {
            // It arrives on its own time, so undo stays with what the user did.
            let outcome = Outcome {
                undo: false,
                ..Outcome::saved(created_toast(&completion.reference, &task.title))
            };
            return Ok(if deferred {
                outcome.with_go("View in Upcoming", Command::ShowView(TaskQuery::Upcoming))
            } else {
                outcome.with_go("View task", Command::Goto(completion.task))
            });
        }
        let item = completion
            .selected
            .and_then(|index| self.store.tasks.get(index));
        let created = item.map(|item| item.task.id.clone());
        let subject = item.map(|item| Subject {
            reference: item.display_ref.clone(),
            project_key: item.task.project_key.clone(),
        });
        let outcome = Outcome {
            created: created.clone(),
            ..Outcome::saved(Toast::done("Created").subject(subject))
        };
        Ok(match created {
            Some(id) if !deferred => outcome.with_go("View task", Command::Goto(id)),
            _ => outcome.with_go("View in Upcoming", Command::ShowView(TaskQuery::Upcoming)),
        })
    }

    async fn create_recurring(
        &mut self,
        task: &NewTask,
        project: Option<String>,
        unreviewed: bool,
    ) -> Result<Outcome> {
        let schedule = crate::draft::recurrence_schedule(&task.schedule)?;
        let status = task.status.clone().unwrap_or_else(|| "todo".to_string());
        let mut draft = recurrence_draft(
            task.title.clone(),
            task.description.clone(),
            project,
            task.priority.clone(),
            status,
            task.labels.clone(),
            schedule,
        );
        draft.metadata = metadata_inputs(&task.metadata);
        let (message, _, reference) = self
            .store
            .create_recurrence_series_with_ref(draft, None)
            .await?;
        let message = if unreviewed {
            created_toast(&reference, &task.title)
        } else {
            said(&message)
        };
        Ok(Outcome {
            stop: task.replaces.clone(),
            undo: !unreviewed,
            ..Outcome::saved(message)
        }
        .with_go("View in Upcoming", Command::ShowView(TaskQuery::Upcoming)))
    }

    /// Runs a write and reports what it did. An error that `mutation_committed`
    /// or `task_creation_committed` accepts means the write stands.
    async fn mutate(&mut self, command: &Command) -> Result<Outcome> {
        if self.paused_by_join().await {
            anyhow::bail!(JOIN_PAUSE);
        }
        let outcome = match command {
            Command::Bulk(ids, bulk) => {
                self.writing_once(async |actor| actor.bulk(ids, bulk).await)
                    .await?
            }
            Command::CreateChild(epic, title) => {
                let context = self.epic_context(epic).await?;
                let draft = TaskDraft {
                    title: title.clone(),
                    description: String::new(),
                    project: None,
                    status: None,
                    priority: "none".to_string(),
                    source: TaskSource::Unknown,
                    labels: Vec::new(),
                    metadata: Vec::new(),
                    available_at: None,
                    due_on: None,
                    is_epic: false,
                };
                let (message, ..) = self
                    .store
                    .create_task_for_epic(draft, None, &context)
                    .await?;
                Outcome::saved(said(&message))
            }
            Command::AddChild(epic, child) => {
                let context = self.epic_context(epic).await?;
                let added = self.store.add_epic_child(context, child.clone()).await?;
                Outcome::saved(said(&added.message.message))
            }
            Command::RemoveChild(child) => {
                let item = self
                    .store
                    .load_task_item(child)
                    .await?
                    .ok_or_else(|| anyhow!("That task no longer exists"))?;
                let target = self
                    .store
                    .resolve_epic_child_target_for_item(&item)
                    .ok_or_else(|| anyhow!("That task is not in an epic"))?;
                let removed = self.store.remove_epic_child(target).await?;
                Outcome::saved(said(&removed.message.message))
            }
            Command::PauseSeries(id) => {
                let selected = self.selected.clone();
                let paused = self.store.pause_recurrence(id, selected.as_ref()).await?;
                Outcome::saved(said(&paused.message)).final_write()
            }
            Command::ResumeSeries(id) => {
                let selected = self.selected.clone();
                let resumed = self.store.resume_recurrence(id, selected.as_ref()).await?;
                Outcome::saved(said(&resumed.message)).final_write()
            }
            Command::SkipSeries(id) => {
                let detail = self.store.recurrence_detail_for_series(id).await?;
                let current = detail.current_occurrence.as_ref();
                let task = current.and_then(|current| current.task_id.as_ref());
                let (Some(current), Some(task)) = (current, task) else {
                    return Err(anyhow!("series has no current occurrence to skip"));
                };
                let skipped = self.store.skip_recurrence(id, task, current.slot_on);
                Outcome::saved(said(&skipped.await?.message)).final_write()
            }
            Command::StopSeries(id, skip) => {
                let selected = self.selected.clone();
                let stopped = self.store.stop_recurrence(id, selected.as_ref(), *skip);
                Outcome::saved(said(&stopped.await?.message)).final_write()
            }
            Command::SetTemplate(id, description) => {
                let selected = self.selected.clone();
                let update = RecurrenceTemplateUpdate {
                    description: Some(description.clone()),
                    ..RecurrenceTemplateUpdate::default()
                };
                let saved = self
                    .store
                    .update_recurrence_template(id, update, selected.as_ref());
                Outcome::saved(said(&saved.await?.message)).final_write()
            }
            Command::ResolveConflict(target, value) => {
                let resolved = self
                    .store
                    .resolve_conflict_value((**target).clone(), value.clone());
                Outcome::saved(said(&resolved.await?.message)).final_write()
            }
            Command::Keep(id) => self.keep(id).await?,
            Command::Unkeep(id) => self.unkeep(id).await?,
            Command::SetStatus(id, status) => {
                let listed = self.store.tasks.iter().any(|item| item.task.id == *id);
                let selection = self.selection(id).await?;
                let subject = self.subject(id);
                let kept = self.rows_to_keep(status.is_terminal().then_some(id));
                self.writing_once(async |actor| {
                    let store = &mut actor.store;
                    store
                        .mutate_status_selection(&selection, *status, false)
                        .await
                })
                .await?;
                self.put_back(kept)
                    .await
                    .map_err(committed_mutation_error)?;
                // One the view never had is only there to join the Done group.
                if !listed && self.store.tasks.iter().any(|item| item.task.id == *id) {
                    self.lingering.push(id.clone());
                }
                let open = (self.store.tasks.iter())
                    .find(|item| item.task.id == *id && item.task.is_epic)
                    .filter(|_| status.is_terminal())
                    .map(|item| (item.task.title.clone(), epic_progress(item)));
                let change = match status {
                    TaskStatus::Done => "Marked done".to_string(),
                    TaskStatus::Canceled => "Canceled".to_string(),
                    status => format!("Moved to {}", status_label(*status)),
                };
                let saved = Toast::done(change).subject(subject);
                Outcome::saved(match open.filter(|(_, progress)| progress.open > 0) {
                    Some((title, progress)) => {
                        saved.detail(format!("{title} still has {} open tasks", progress.open))
                    }
                    None => saved,
                })
            }
            Command::SetPriority(id, priority) => {
                let selection = self.selection(id).await?;
                self.store
                    .mutate_priority_selection(&selection, PriorityMutation::Set(*priority))
                    .await?;
                let name = priority_label(*priority);
                Outcome::saved(
                    Toast::done(format!("Priority set to {name}")).subject(self.subject(id)),
                )
            }
            Command::SetTitle(id, title) => {
                let selection = self.selection(id).await?;
                self.store
                    .mutate_text_selection(&selection, TaskTextField::Title, title.clone())
                    .await?;
                Outcome::quiet()
            }
            Command::SetDescription(id, text) => {
                let selection = self.selection(id).await?;
                self.store
                    .mutate_text_selection(&selection, TaskTextField::Description, text.clone())
                    .await?;
                Outcome::quiet()
            }
            Command::SetSchedule {
                id,
                available_at,
                due_on,
            } => self.set_schedule(id, available_at, due_on).await?,
            Command::SetProject(id, project) => {
                let selection = self.selection(id).await?;
                self.store
                    .mutate_project_selection(&selection, project.clone())
                    .await?;
                let name = self
                    .store
                    .projects
                    .iter()
                    .find(|entry| entry.key == *project)
                    .map_or(project.as_str(), |entry| entry.name.as_str());
                Outcome::saved(Toast::done(format!("Moved to {name}")).subject(self.subject(id)))
            }
            Command::SetLabels(id, labels) => {
                let selection = self.selection(id).await?;
                self.store
                    .mutate_labels_selection(&selection, labels.clone(), Vec::new())
                    .await?;
                Outcome::quiet()
            }
            Command::SetDeleted(id, deleted) => {
                let selection = self.selection(id).await?;
                let subject = self.subject(id);
                self.writing_once(async |actor| {
                    let store = &mut actor.store;
                    store
                        .mutate_deleted_selection(&selection, *deleted, false)
                        .await
                })
                .await?;
                if *deleted {
                    Outcome::saved(Toast::done("Deleted").subject(subject))
                        .with_go("Show deleted", Command::FilterDeleted(DeletedFilter::Show))
                } else {
                    Outcome::saved(Toast::done("Restored").subject(subject))
                }
            }
            Command::AddBlocker(id, other) => {
                let selection = self.selection(id).await?;
                self.store
                    .add_dependency_to_selection(&selection, other)
                    .await?;
                Outcome::quiet()
            }
            Command::RemoveBlocker(id, other) => {
                let selection = self.selection(id).await?;
                self.store
                    .remove_dependency_from_selection(&selection, other)
                    .await?;
                Outcome::saved(Toast::done("Blocker removed").subject(self.subject(id)))
            }
            Command::AddRelated(id, other) => {
                let selection = self.selection(id).await?;
                self.store
                    .add_related_to_selection(&selection, other)
                    .await?;
                Outcome::quiet()
            }
            Command::RemoveRelated(id, other) => {
                let selection = self.selection(id).await?;
                self.store
                    .remove_related_from_selection(&selection, other)
                    .await?;
                Outcome::saved(Toast::done("Link removed").subject(self.subject(id)))
            }
            Command::SetMetadata(id, key, value) => {
                let selection = self.selection(id).await?;
                let fields = self.store.metadata_fields().await?;
                let field = fields
                    .iter()
                    .find(|field| field.key == *key)
                    .ok_or_else(|| anyhow!("{key} is not a defined field"))?;
                self.store
                    .mutate_metadata(&selection, field, value.clone())
                    .await?;
                let change = if value.is_some() { "Saved" } else { "Removed" };
                Outcome::saved(Toast::done(format!("{change} {key}")).subject(self.subject(id)))
            }
            Command::AddNote(id, body) => {
                self.store.add_note_to_task(id, body.clone()).await?;
                Outcome::quiet()
            }
            Command::DeleteNote(id, note) => {
                self.store.delete_note(id, note).await?;
                Outcome::saved(Toast::done("Note deleted"))
            }
            Command::AddImage(id, image) => {
                let optimization = image.optimization(self.config.local.image_optimization);
                self.add_image(id, image, String::new(), optimization)
                    .await?;
                Outcome::saved(Toast::done("Image added").subject(self.subject(id))).final_write()
            }
            Command::DeleteImage(id, image) => {
                self.store.delete_attachment(image).await?;
                Outcome::saved(Toast::done("Image removed").subject(self.subject(id))).final_write()
            }
            Command::SetImageAlt(id, image, alt) => {
                self.set_image_alt(id, image, alt).await?;
                Outcome::default()
            }
            Command::Undo => Outcome {
                message: Some(
                    self.undo()
                        .await?
                        .unwrap_or_else(|| Toast::info("Nothing to undo")),
                ),
                ..Outcome::default()
            },
            Command::Create(task) => self.create(task, false).await?,
            Command::CreateUnreviewed { kept, task } => {
                let read_for = self.fills.remove(&kept.job);
                let active = &self.store.active_workspace.key;
                if read_for.as_ref() != Some(&kept.workspace) || kept.workspace != *active {
                    anyhow::bail!("Aven moved to another workspace before the task was created");
                }
                self.create(task, true).await?
            }
            _ => Outcome::default(),
        };
        Ok(outcome)
    }

    async fn set_schedule(
        &mut self,
        id: &TaskId,
        available_at: &Option<Option<String>>,
        due_on: &Option<Option<String>>,
    ) -> Result<Outcome> {
        let selection = self.selection(id).await?;
        let subject = self.subject(id);
        let kept = self.rows_to_keep(None);
        let today = Local::now().date_naive();
        let mut changes = Vec::new();
        self.writing_once(async |actor| {
            let store = &mut actor.store;
            if let Some(at) = available_at {
                let field = TaskDateField::Availability;
                store
                    .mutate_date_selection(&selection, field, at.clone(), false)
                    .await?;
                changes.push(at.as_deref().map_or_else(
                    || "available now".to_string(),
                    |at| format!("hidden until {}", available_text(at, today).to_lowercase()),
                ));
            }
            if let Some(due) = due_on {
                let field = TaskDateField::Due;
                store
                    .mutate_date_selection(&selection, field, due.clone(), false)
                    .await?;
                changes.push(due.as_deref().map_or_else(
                    || "due date cleared".to_string(),
                    |due| format!("due {}", due_text(due, today).to_lowercase()),
                ));
            }
            Ok(())
        })
        .await?;
        self.put_back(kept)
            .await
            .map_err(committed_mutation_error)?;
        let outcome =
            Outcome::saved(Toast::done(capitalised(&changes.join(", "))).subject(subject));
        Ok(match available_at {
            Some(Some(_)) => {
                outcome.with_go("View in Upcoming", Command::ShowView(TaskQuery::Upcoming))
            }
            _ => outcome,
        })
    }

    async fn undo(&mut self) -> Result<Option<Toast>> {
        let at = self
            .selected
            .as_ref()
            .and_then(|id| self.store.tasks.iter().position(|item| item.task.id == *id));
        let Some(undone) = self.store.undo_last(at).await? else {
            return Ok(None);
        };
        Ok(Some(self.undoable.pop().map_or_else(
            || said(&undone.message),
            |change| {
                Toast::done("Undone")
                    .subject(change.subject)
                    .detail(change.title)
            },
        )))
    }

    fn preview(&self, input: SearchInput) {
        let database = self.store.database();
        let workspace = self.store.active_workspace.id.clone();
        let replies = self.replies.clone();
        let request = self.handled;
        tokio::spawn(async move {
            let lookup = |project: Option<String>| {
                let database = database.clone();
                let workspace = workspace.clone();
                let text = input.text.trim().to_string();
                async move {
                    database
                        .search_task_preview_set_from_current_projection(
                            &workspace,
                            TaskSearchQuery {
                                text,
                                project,
                                metadata: Vec::new(),
                                has_metadata: Vec::new(),
                                missing_metadata: Vec::new(),
                                include_deleted: input.deleted,
                                limit: 50,
                            },
                        )
                        .await
                }
            };
            let Ok(found) = lookup(input.project.clone()).await else {
                return;
            };
            let elsewhere = match &input.project {
                Some(_) => lookup(None).await.map_or(0, |all| {
                    all.total_matches.saturating_sub(found.total_matches)
                }),
                None => 0,
            };
            let hits = found
                .items
                .iter()
                .map(|hit| SearchHit {
                    id: hit.task_id.clone(),
                    reference: hit.display_ref.clone(),
                    project: hit
                        .display_ref
                        .split('-')
                        .next()
                        .unwrap_or_default()
                        .to_string(),
                    project_key: hit.project_key.clone(),
                    title: hit.title.clone(),
                    status: status_of(&hit.status),
                    snippet: hit.snippet.clone(),
                    deleted: hit.deleted,
                    is_epic: hit.is_epic,
                })
                .collect();
            let body = ReplyBody::Search(SearchResults {
                hits,
                total: found.total_matches,
                elsewhere,
            });
            let _ = replies.send(Reply { request, body });
        });
    }

    /// Runs the agent on the test note off the actor, keeping only its reply.
    fn test_agent(&self) {
        let config = self.config.agent.task_intake.clone();
        let refused = match launch::agent_setup(&config) {
            None => Some("No agent is set up.".to_string()),
            Some(setup) if !setup.runnable => Some(format!(
                "Couldn\u{2019}t start `{}`: it isn\u{2019}t on PATH.",
                setup.command
            )),
            Some(_) => None,
        };
        if let Some(message) = refused {
            self.send(ReplyBody::AgentTest(Err(message)));
            return;
        }
        let started = std::time::Instant::now();
        let intake = self
            .store
            .spawn_task_intake(config, AGENT_TEST_NOTE.to_string(), None);
        let replies = self.replies.clone();
        let request = self.handled;
        tokio::spawn(async move {
            let result = intake
                .await
                .map_err(anyhow::Error::from)
                .and_then(|run| run)
                .map(|result| AgentTest {
                    task: Box::new(intake_task(result)),
                    elapsed: started.elapsed(),
                })
                .map_err(|error| format!("{error:#}"));
            let _ = replies.send(Reply {
                request,
                body: ReplyBody::AgentTest(result),
            });
        });
    }

    async fn launcher_catalog(&self) -> Result<Catalog> {
        let database = self.store.database();
        let mut places = Vec::new();
        for workspace in database.list_workspaces().await? {
            let projects = database
                .list_project_items(&workspace.id)
                .await?
                .into_iter()
                .map(|project| NavEntry {
                    name: project.name,
                    key: project.key,
                    prefix: project.prefix,
                    count: project.open_count,
                })
                .collect();
            places.push(Place {
                labels: database.list_labels(&workspace.id, None).await?,
                key: workspace.key,
                name: workspace.name,
                projects,
            });
        }
        Ok(Catalog {
            active: self.store.active_workspace.key.clone(),
            places,
            agent: launch::has_agent(&self.config.agent.task_intake),
        })
    }

    /// Starts `job` off the actor, or says why it cannot start. Saving jobs
    /// take turns and outlive the launcher; reviews run until done or
    /// cancelled.
    async fn launch(&mut self, job: LaunchJob) {
        let id = job.id;
        let review = matches!(job.mode, LaunchMode::Review | LaunchMode::Fill);
        let refused = match launch::refusal(&self.config.agent.task_intake, &job) {
            Some(reason) => Some(reason),
            None if !review && self.paused_by_join().await => Some(
                "Joining sync. Tasks can be added once synced tasks are downloaded.".to_string(),
            ),
            None => self.blob_dir().err().map(|error| format!("{error:#}")),
        };
        if let Some(reason) = refused {
            self.send(ReplyBody::Launch(LaunchEvent::Refused(id, reason)));
            return;
        }
        let env = LaunchEnv {
            database: self.store.database(),
            intake: self.config.agent.task_intake.clone(),
            blob_dir: self.blob_dir().unwrap_or_default(),
            policy: self.config.local.attachment_lifecycle.policy(),
            image_optimization: self.config.local.image_optimization,
        };
        let replies = self.replies.clone();
        let request = self.handled;
        if review {
            if job.mode == LaunchMode::Fill {
                self.fills.insert(id, job.workspace.clone());
            }
            let task = tokio::spawn(async move {
                let body = ReplyBody::Launch(launch::run(&env, job).await);
                let _ = replies.send(Reply { request, body });
            });
            self.launch_reviews.retain(|_, task| !task.is_finished());
            self.launch_reviews.insert(id, task);
            return;
        }
        self.send(ReplyBody::Launch(LaunchEvent::Accepted(id)));
        let turns = self.launch_turns.clone();
        let wake = self.sync_wake.clone();
        tokio::spawn(async move {
            let Ok(_turn) = turns.acquire_owned().await else {
                return;
            };
            let event = launch::run(&env, job).await;
            if matches!(event, LaunchEvent::Created(_)) {
                wake.notify_one();
            }
            let _ = replies.send(Reply {
                request,
                body: ReplyBody::Launch(event),
            });
        });
    }

    async fn copy_report(&mut self, id: &TaskId) -> Result<String> {
        let blob_dir = self.blob_dir()?;
        let report = self
            .store
            .task_full_report(&blob_dir, id)
            .await?
            .ok_or_else(|| anyhow!("That task no longer exists"))?;
        Ok(aven_host::task_render::task_markdown(&report))
    }

    async fn handle(&mut self, request: Request) {
        self.handled = request.id;
        self.reread_config();
        match request.command {
            Command::Refresh => self.outside_change().await,
            Command::RefreshView => {
                self.selected = None;
                self.outside_change().await;
            }
            Command::LoadDetail(id) => {
                self.selected = Some(id.clone());
                self.send_detail(&id).await;
            }
            Command::Peek(id) => self.send_detail(&id).await,
            Command::Preview(input) => self.preview(input),
            Command::TestAgent => {
                self.send_settings().await;
                self.test_agent();
            }
            Command::LoadLauncher => match self.launcher_catalog().await {
                Ok(catalog) => self.send(ReplyBody::Launcher(Box::new(catalog))),
                Err(error) => self.send(ReplyBody::Notice(failed(
                    "Could not load the launcher",
                    &error,
                ))),
            },
            Command::Launch(job) => self.launch(*job).await,
            Command::CancelLaunch(id) => {
                self.fills.remove(&id);
                if let Some(review) = self.launch_reviews.remove(&id) {
                    review.abort();
                }
            }
            Command::LoadSeries(id) => self.send_series(&id).await,
            Command::StartReview(exclude) => match self.review(&exclude).await {
                Ok((cards, more)) => self.send(ReplyBody::Review(cards, more)),
                Err(error) => {
                    self.send(ReplyBody::Notice(failed("Could not start triage", &error)))
                }
            },
            Command::PublishGist(id) => self.publish_gist(&id).await,
            Command::Sync(request) => self.sync_request(request).await,
            Command::LoadSettings => {
                self.reconcile_agent();
                self.send_settings().await;
            }
            Command::Backup => {
                let message = match self.backup().await {
                    Ok(path) => Toast::done("Backup written").detail(path.display().to_string()),
                    Err(error) => failed("Could not back up", &error),
                };
                self.send(ReplyBody::Notice(message));
            }
            Command::Export => {
                let message = match self.export().await {
                    Ok(path) => {
                        Toast::done("JSON export written").detail(path.display().to_string())
                    }
                    Err(error) => failed("Could not export", &error),
                };
                self.send(ReplyBody::Notice(message));
            }
            Command::Restore(archive) => self.restore(archive).await,
            Command::OpenDatabase(path) => {
                self.open_database(path).await;
            }
            Command::ReopenView {
                query,
                project,
                columns,
                selected,
            } => self.reopen_view(query, project, columns, selected).await,
            Command::Quit => self.quit().await,
            Command::FinishWelcome => {
                if let Err(error) = self.store.database().complete_onboarding().await {
                    tracing::warn!(%error, "could not record the welcome as done");
                }
                self.welcome = false;
                self.send_list().await;
            }
            Command::Settings(_) if self.paused_by_join().await => {
                self.send(ReplyBody::Notice(join_paused()));
            }
            Command::Settings(edit) => {
                match self.edit_settings(edit).await {
                    Ok(message) => {
                        self.outside_change().await;
                        self.send_settings().await;
                        self.send(ReplyBody::Notice(Toast::done(message)));
                    }
                    Err(error) => {
                        self.send_settings().await;
                        self.send(ReplyBody::Notice(failed("Could not save", &error)));
                    }
                }
                self.sync_wake.notify_one();
            }
            Command::CopyReport(id) => match self.copy_report(&id).await {
                Ok(text) => self.send(ReplyBody::Copied(text)),
                Err(error) => self.send(ReplyBody::Notice(failed(
                    "Could not copy task as Markdown",
                    &error,
                ))),
            },
            Command::SaveImage(image, path) => {
                let message = match self.save_image(&image, path).await {
                    Ok(()) => Toast::done("Saved a copy"),
                    Err(error) => failed("Could not save the image", &error),
                };
                self.send(ReplyBody::Notice(message));
            }
            command if command.is_navigation() => {
                if !matches!(command, Command::Goto(_)) {
                    self.selected = None;
                }
                let loaded = self.store.last_refresh;
                match self.navigate(&command).await {
                    Ok(()) => {
                        if self.store.last_refresh != loaded {
                            self.lingering.clear();
                        }
                        self.send_list().await;
                    }
                    Err(error) => {
                        self.send(ReplyBody::SaveFailed(command, error.to_string()));
                        self.send_list().await;
                    }
                }
            }
            command => {
                match self.mutate(&command).await {
                    Ok(outcome) => {
                        // These save without refreshing the projection.
                        let refreshed = match command {
                            Command::AddNote(..)
                            | Command::Keep(_)
                            | Command::Unkeep(_)
                            | Command::DeleteNote(..)
                            | Command::AddImage(..)
                            | Command::DeleteImage(..)
                            | Command::SetImageAlt(..) => self.refresh().await,
                            _ => Ok(()),
                        };
                        match refreshed {
                            Ok(()) => self.send_list().await,
                            Err(error) => {
                                self.store.forget_covered_writes();
                                self.send(ReplyBody::SavedRefreshFailed(error.to_string()));
                            }
                        }
                        self.finish_write(&command, outcome);
                    }
                    Err(error) if mutation_committed(&error) || task_creation_committed(&error) => {
                        self.store.forget_covered_writes();
                        self.send(ReplyBody::SavedRefreshFailed(error.to_string()));
                    }
                    Err(error) => {
                        self.send(ReplyBody::SaveFailed(command, error.to_string()));
                        self.send_list().await;
                    }
                }
                self.sync_wake.notify_one();
            }
        }
    }

    pub(crate) async fn reopen_view(
        &mut self,
        query: Option<TaskQuery>,
        project: Option<String>,
        columns: bool,
        selected: Option<TaskId>,
    ) {
        let scope = project.map_or(TaskScopeTarget::Workspace, TaskScopeTarget::Project);
        let _ = self
            .store
            .show_scope_restoring(scope, &SelectionRestore::Default)
            .await;
        if let Some(query) = query {
            let _ = self.show_view(query).await;
            if columns && supports_columns(query) {
                let _ = self.set_columns(true).await;
            }
        }
        let selected = selected.filter(|id| self.listed(id));
        self.selected = selected.clone();
        self.send_list().await;
        if let Some(id) = selected {
            self.send(ReplyBody::Select(id));
        }
    }

    /// Every earlier write has returned by now, so its text is stored or handed
    /// back. A background round gets `QUIT_SYNC_BUDGET` to end, because `run_sync`
    /// only looks at the stop signal between rounds.
    async fn quit(&mut self) {
        self.sync_stop.notify_one();
        let background = self.background_sync.take();
        let rounds = async {
            if let Some(sync) = background {
                let _ = sync.await;
            }
            while self.sync_busy.load(Ordering::SeqCst) {
                sleep(QUIT_POLL).await;
            }
        };
        let _ = timeout(QUIT_SYNC_BUDGET, rounds).await;
        self.send(ReplyBody::Stopped);
    }

    fn finish_write(&mut self, command: &Command, outcome: Outcome) {
        let undo = outcome.undo && self.store.available_undo().is_some();
        if undo && !matches!(command, Command::Undo) {
            self.undoable.push(
                outcome
                    .message
                    .clone()
                    .unwrap_or_else(|| Toast::done("Last change")),
            );
        }
        if let Some(id) = outcome.created {
            self.send(ReplyBody::Created(id));
        }
        if let Some(id) = outcome.stop {
            self.send(ReplyBody::AskStop(id));
        }
        if let Some(message) = outcome.message {
            let action = outcome.go.map(ToastAction::Go);
            self.send(ReplyBody::Saved(message.action(action).undo(undo)));
        }
    }

    async fn save_image(&self, image: &str, path: PathBuf) -> Result<()> {
        self.store
            .save_attachment(&self.blob_dir()?, image, path)
            .await
            .map_err(|error| anyhow!("{error:?}"))?;
        Ok(())
    }

    /// Without the watch, the clock's refresh still picks up outside writes.
    async fn watch_outside_writes(&mut self) {
        if let Err(error) = self.store.watch_outside_writes().await {
            tracing::warn!(error = %format!("{error:#}"), "could not watch for outside writes");
        }
    }

    async fn outside_change(&mut self) {
        match self.refresh().await {
            Ok(()) => self.send_list().await,
            Err(error) => self.send(ReplyBody::RefreshFailed(error.to_string())),
        }
    }

    /// Handles a request that `waiting` ones follow. The session only shows the
    /// newest details it asked for, so older ones are not read. Everything else
    /// about their request still happens in its turn.
    async fn handle_before(&mut self, request: Request, waiting: &VecDeque<Request>) {
        let replaced = request.command.loads_detail()
            && waiting.iter().any(|next| next.command.loads_detail());
        if !replaced {
            return self.handle(request).await;
        }
        self.handled = request.id;
        if let Command::LoadDetail(id) = request.command {
            self.selected = Some(id);
        }
    }

    async fn run(mut self, mut requests: mpsc::UnboundedReceiver<Request>) {
        let mut waiting = VecDeque::new();
        self.watch_outside_writes().await;
        let mut poll = interval(POLL_INTERVAL);
        poll.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // The first tick lets what launch asked for go ahead of a full refresh.
        let mut clock = interval_at(Instant::now() + POLL_INTERVAL, CLOCK_INTERVAL);
        clock.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let loaded = self.store.last_refresh;
            tokio::select! {
                request = next_request(&mut waiting, &mut requests) => {
                    let Some(request) = request else { break };
                    while let Ok(next) = requests.try_recv() {
                        waiting.push_back(next);
                    }
                    self.handle_before(request, &waiting).await;
                }
                _ = clock.tick() => self.outside_change().await,
                _ = poll.tick() => {
                    self.watch_config().await;
                    let outside = self.store.outside_writes().await.unwrap_or(false);
                    if outside || self.left_a_row() {
                        self.outside_change().await;
                    }
                }
            }
            // Any load read the clock too, so the next one is due a full
            // interval later.
            if self.store.last_refresh != loaded {
                clock.reset();
            }
        }
    }
}

/// The oldest request, from those already taken off the channel first.
async fn next_request(
    waiting: &mut VecDeque<Request>,
    requests: &mut mpsc::UnboundedReceiver<Request>,
) -> Option<Request> {
    match waiting.pop_front() {
        Some(request) => Some(request),
        None => requests.recv().await,
    }
}

/// How long [`Actor::reconcile_agent`] waits for a started agent to run.
const AGENT_START_POLLS: usize = 20;
const AGENT_START_POLL: Duration = Duration::from_millis(250);

/// What runs while Aven is quit. `app` is set when this app manages the
/// agent; other copies don't ask launchd about it. Only
/// [`Actor::reconcile_agent`] reads the agent, so its reads are ordered with
/// its changes.
async fn background_status(
    app: Option<PathBuf>,
    config: &AppConfig,
    database: Option<Database>,
) -> BackgroundStatus {
    let agent = match &app {
        Some(_) => match tokio::task::spawn_blocking(agent_service::agent_status).await {
            Ok(Ok(status)) => agent_shown(&status, background::wants_agent(config)),
            Ok(Err(error)) => {
                tracing::warn!(error = %format!("{error:#}"), "could not read the agent");
                AgentShown::Unknown
            }
            Err(_) => AgentShown::Unknown,
        },
        None => AgentShown::Unknown,
    };
    let waiting_for = match (agent, &database) {
        (AgentShown::Running, Some(database)) => match host::host_state(database).await {
            Ok(state) => agent_waits_for(&state, std::process::id()),
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "could not read the background host");
                None
            }
        },
        _ => None,
    };
    BackgroundStatus {
        agent: if waiting_for.is_some() {
            AgentShown::Waiting
        } else {
            agent
        },
        waiting_for,
        ..background_settings(app.is_some(), config, database).await
    }
}

/// What keeps a running agent from taking over sync and reminders when this
/// app quits, if anything: a host other than the agent and this app, or one
/// that stopped responding. While this app hosts, the agent waits for it to
/// quit, which is what it is for.
fn agent_waits_for(state: &HostState, own_pid: u32) -> Option<String> {
    let name = |status: &aven_core::local_state::HostStatus| {
        format!(
            "{} (process {})",
            host::describe_role(&status.role).replace('`', ""),
            status.pid
        )
    };
    match state {
        HostState::Running(status)
            if status.role != Role::Daemon.as_str() && status.pid != own_pid =>
        {
            Some(format!(
                "{} runs sync and reminders; the agent takes over when it stops",
                name(status)
            ))
        }
        HostState::Unresponsive(Some(status)) => Some(format!(
            "{} stopped responding and keeps the agent from syncing; restart it",
            name(status)
        )),
        HostState::Unresponsive(None) => Some(
            "Another Aven process stopped responding and keeps the agent from syncing; restart it"
                .to_string(),
        ),
        _ => None,
    }
}

/// [`background_status`] without the agent's state.
async fn background_settings(
    managed: bool,
    config: &AppConfig,
    database: Option<Database>,
) -> BackgroundStatus {
    let (last_sync, notifications_off) = match database {
        Some(database) => {
            let since = notify::unix_now() - NOTIFICATIONS_OFF_WINDOW;
            (
                database.background_sync_at().await.ok().flatten(),
                database
                    .failed_notifications_since(notify::NOTIFICATIONS_OFF, since)
                    .await
                    .unwrap_or_default(),
            )
        }
        None => (None, 0),
    };
    BackgroundStatus {
        managed,
        sync_when_quit: config.sync.enabled,
        reminders: config.reminders.enabled,
        wanted: background::wants_agent(config),
        agent: AgentShown::Unknown,
        waiting_for: None,
        last_sync,
        notifications_off,
    }
}

fn agent_shown(status: &AgentStatus, wanted: bool) -> AgentShown {
    if status.login_item == LoginItem::TurnedOff && (wanted || status.installed) {
        AgentShown::TurnedOff
    } else if status.running {
        AgentShown::Running
    } else if wanted {
        AgentShown::NotRunning
    } else {
        AgentShown::Off
    }
}

/// The config a host in this app runs on. The daemon's enable flag is not
/// read: a running app syncs on its own, and `NotSetUp` idles a local database.
fn hosted(config: &AppConfig) -> AppConfig {
    let mut config = config.clone();
    config.sync.enabled = true;
    config
}

/// What the open database's background work needs.
struct Background {
    database: Database,
    path: PathBuf,
    /// Whether this is the configured database, the one the daemon hosts.
    /// Only it is hosted here.
    hostable: bool,
    config: watch::Receiver<AppConfig>,
    blob_dir: PathBuf,
    version: String,
    storage: Option<Arc<dyn ProtectedStorage>>,
    wake: Arc<Notify>,
    stop: Arc<Notify>,
    replies: mpsc::UnboundedSender<Reply>,
    notifications: Arc<dyn Deliver>,
    /// Asks for queued notifications to be delivered now.
    deliver: Arc<Notify>,
}

impl Background {
    fn send(&self, body: ReplyBody) {
        let _ = self.replies.send(Reply { request: 0, body });
    }

    fn sync(&self) -> DaemonSync {
        self.storage
            .clone()
            .map_or_else(DaemonSync::default, DaemonSync::with_storage)
    }
}

/// Hosts the database while this app holds its host lock. Until it gets the
/// lock it syncs as a client and tries again now and then, so it takes over
/// once another host stops.
async fn run_background(mut background: Background) {
    let _delivery = AbortOnDrop(tokio::spawn(deliver_here(
        background.database.clone(),
        background.notifications.clone(),
        background.deliver.clone(),
    )));
    let mut told_unresponsive = false;
    loop {
        if background.hostable
            && let Some(seat) = try_to_host(&background, &mut told_unresponsive).await
        {
            return host_here(background, seat).await;
        }
        let config = background.config.borrow_and_update().clone();
        let retry = background
            .hostable
            .then(|| Instant::now() + host::CLIENT_RETRY);
        if !config.sync_is_allowed() {
            tokio::select! {
                () = background.stop.notified() => return,
                () = sleep_until(retry.unwrap_or_else(far_future)) => continue,
            }
        }
        match run_sync(
            background.database.clone(),
            config,
            background.storage.clone(),
            background.wake.clone(),
            background.stop.clone(),
            background.replies.clone(),
            retry,
        )
        .await
        {
            Client::Stopped => return,
            Client::Elect => {}
        }
    }
}

fn far_future() -> Instant {
    Instant::now() + Duration::from_secs(365 * 24 * 60 * 60)
}

/// Takes the host lock if it can. Tells the user, once, about a host that
/// keeps this app from hosting and stopped responding.
async fn try_to_host(background: &Background, told_unresponsive: &mut bool) -> Option<Seat> {
    match host::elect(&background.path).await {
        Ok(Election::Won(seat)) => return Some(seat),
        Ok(Election::Taken) => {
            if let Ok(HostState::Unresponsive(status)) =
                host::host_state(&background.database).await
                && !*told_unresponsive
            {
                *told_unresponsive = true;
                background.send(ReplyBody::Notice(unresponsive_host(status.as_ref())));
            }
        }
        Err(error) => {
            tracing::warn!(error = %format!("{error:#}"), "could not take the host lock");
        }
    }
    None
}

fn unresponsive_host(status: Option<&aven_core::local_state::HostStatus>) -> Toast {
    let detail = match status {
        Some(status) => format!(
            "{} (process {}) still holds the database\u{2019}s background work but stopped \
             checking in. Sync and reminders may not run until it is restarted.",
            host::describe_role(&status.role).replace('`', ""),
            status.pid
        ),
        None => "Another process holds the database\u{2019}s background work but has not \
                 checked in. Sync and reminders may not run until it is restarted."
            .to_string(),
    };
    Toast::error("Aven\u{2019}s background process stopped responding").detail(detail)
}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Delivers the database's queued notifications from this process for as
/// long as the app runs, once it holds the delivery lock. Clicks on Aven's
/// notifications go to whichever process last talked to the notification
/// service, which is then this app.
async fn deliver_here(database: Database, service: Arc<dyn Deliver>, asked: Arc<Notify>) {
    let mut lock = None;
    loop {
        if lock.is_none() {
            lock = match DeliveryLock::try_take(database.path()) {
                Ok(lock) => lock,
                Err(error) => {
                    tracing::warn!(error = %format!("{error:#}"), "could not take the delivery lock");
                    None
                }
            };
        }
        if lock.is_some()
            && database
                .outbox_has_work(notify::unix_now())
                .await
                .unwrap_or(false)
            && let Err(error) = notify::drain(&database, &service).await
        {
            tracing::warn!(error = %format!("{error:#}"), "notification delivery failed");
        }
        tokio::select! {
            () = asked.notified() => {}
            () = sleep(DELIVERY_POLL) => {}
        }
    }
}

/// Runs the database's host in this app until it quits.
async fn host_here(background: Background, seat: Seat) {
    let replies = background.replies.clone();
    let report = move |body: ReplyBody| {
        let _ = replies.send(Reply { request: 0, body });
    };
    let host = Host {
        database: background.database.clone(),
        seat,
        role: Role::Desktop,
        version: background.version.clone(),
        config: background.config.clone(),
        blob_dir: background.blob_dir.clone(),
        sync: background.sync(),
        delivery: Delivery::Elsewhere(background.deliver.clone()),
        rounds: Box::new(move |round| {
            report(ReplyBody::Sync(match round {
                RoundReport::Completed(outcome) => {
                    if outcome.received_changes > 0 {
                        report(ReplyBody::SyncArrived(outcome.received_changes));
                    }
                    SyncHealth::Synced
                }
                RoundReport::NotSetUp => SyncHealth::NotSetUp,
                RoundReport::Deferred => SyncHealth::Waiting,
                RoundReport::VaultDeleted => SyncHealth::VaultDeleted,
                RoundReport::Failed(error) => SyncHealth::Failed(sync_ops::explain(
                    ErrorAction::General,
                    error,
                    "Sync couldn't finish. Try again.",
                )),
            }));
        }),
        wake: background.wake.clone(),
        debounce: SYNC_DEBOUNCE,
        executable: None,
    };
    let stop = background.stop.clone();
    if let Err(error) = host.run(stop.notified()).await {
        tracing::warn!(error = %format!("{error:#}"), "the background host stopped");
    }
}

/// How client syncing ended.
#[derive(Debug, PartialEq, Eq)]
enum Client {
    Stopped,
    /// It is time to try to become the host.
    Elect,
}

/// Runs background rounds while another process hosts the database, until the
/// app quits or `elect_at` comes.
async fn run_sync(
    database: Database,
    config: AppConfig,
    storage: Option<Arc<dyn ProtectedStorage>>,
    wake: Arc<Notify>,
    stop: Arc<Notify>,
    replies: mpsc::UnboundedSender<Reply>,
    elect_at: Option<Instant>,
) -> Client {
    let interval = Duration::from_secs(config.sync_interval_seconds());
    let mut scheduler = SyncScheduler::new(interval, Instant::now());
    let mut sync = storage.map_or_else(DaemonSync::default, DaemonSync::with_storage);
    let report = |health: SyncHealth| {
        let _ = replies.send(Reply {
            request: 0,
            body: ReplyBody::Sync(health),
        });
    };
    let elect_at = elect_at.unwrap_or_else(far_future);
    loop {
        tokio::select! {
            biased;
            () = stop.notified() => return Client::Stopped,
            () = sleep_until(elect_at) => return Client::Elect,
            () = wake.notified() => {
                sleep(SYNC_DEBOUNCE).await;
                scheduler.wake(false, Instant::now());
            }
            () = sleep_until(scheduler.next_sync()) => {
                scheduler.round_started();
                let round = sync.round(&database, &config, ROUND_BUDGET).await;
                let now = Instant::now();
                match round {
                    Ok(DaemonRound::Completed(outcome)) => {
                        scheduler.completed(outcome.more_work_ready(), now);
                        report(SyncHealth::Synced);
                        if outcome.received_changes > 0 {
                            let _ = replies.send(Reply {
                                request: 0,
                                body: ReplyBody::SyncArrived(outcome.received_changes),
                            });
                        }
                    }
                    Ok(DaemonRound::NotSetUp) => {
                        scheduler.not_set_up(now);
                        report(SyncHealth::NotSetUp);
                    }
                    Ok(DaemonRound::Deferred) => {
                        scheduler.deferred(now);
                        report(SyncHealth::Waiting);
                    }
                    Ok(DaemonRound::VaultDeleted) => {
                        scheduler.vault_deleted(now);
                        report(SyncHealth::VaultDeleted);
                    }
                    Err(error) => {
                        scheduler.failed(now);
                        report(SyncHealth::Failed(sync_ops::explain(
                            ErrorAction::General,
                            &error,
                            "Sync couldn't finish. Try again.",
                        )));
                    }
                }
            }
        }
    }
}

/// Opens the store on its thread, starts sync, and returns the first snapshot's
/// session. A database that does not open still gives a session, whose view
/// offers ways out, and the thread waits for one.
pub fn start(handle: tokio::runtime::Handle, launch: Launch) -> Result<(Session, Replies)> {
    prepare(handle, launch, None)?()
}

/// Starts the store while the main thread initializes the native platform.
/// The returned function waits for a fresh snapshot, never a persisted UI cache.
/// When the file at `path` last changed, if it exists.
fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
}

pub(crate) fn prepare(
    handle: tokio::runtime::Handle,
    launch: Launch,
    saved: Option<SavedView>,
) -> Result<impl FnOnce() -> Result<(Session, Replies)>> {
    let selected = saved
        .as_ref()
        .and_then(|view| view.selected.as_deref())
        .and_then(|id| id.parse().ok());
    let (requests_tx, mut requests_rx) = mpsc::unbounded_channel();
    let (replies_tx, replies_rx) = mpsc::unbounded_channel();
    let (opened_tx, opened_rx) = std::sync::mpsc::channel();
    let sync_wake = Arc::new(Notify::new());
    let runtime = handle.clone();
    let database = launch.database.clone();
    std::thread::Builder::new()
        .name("aven-store".to_string())
        .spawn(move || {
            runtime.block_on(async move {
                let mut path = launch.database.clone();
                let mut config = launch.config.clone();
                let mut opened = Some(opened_tx);
                let store = loop {
                    let view = opened.as_ref().and(saved.as_ref());
                    let error = match open_store_in_view(&path, &config, view).await {
                        Ok(store) => break store,
                        Err(error) => error,
                    };
                    let failure = DatabaseError::new(path.clone(), &error);
                    match opened.take() {
                        Some(opened) => {
                            let _ = opened.send(Err(failure));
                        }
                        None => {
                            let _ = replies_tx.send(Reply {
                                request: 0,
                                body: ReplyBody::DatabaseFailed(failure),
                            });
                        }
                    }
                    let Some(next) = recovery_target(&mut requests_rx, &launch, &replies_tx).await
                    else {
                        return;
                    };
                    config = sync_ops::config_for(&next, &launch.database, &launch.config);
                    path = next;
                };
                let welcome = welcome_due(&store.database()).await;
                match opened.take() {
                    Some(opened) => {
                        let mut first = snapshot(&store, Local::now());
                        first.welcome = welcome;
                        let _ = opened.send(Ok(first));
                    }
                    None => {
                        let _ = replies_tx.send(Reply {
                            request: 0,
                            body: ReplyBody::DatabaseOpened {
                                path: path.clone(),
                                tasks: store.tasks.len(),
                                previous: None,
                            },
                        });
                    }
                }
                let launch_config = launch.config;
                let launch_version = launch.version;
                let mut actor = Actor::new(
                    store,
                    launch.database,
                    launch_config,
                    replies_tx,
                    sync_wake,
                    launch.storage,
                );
                actor.database = path;
                actor.config = config;
                actor.config_file = launch.config_file.map(|path| {
                    let changed = modified(&path);
                    (path, changed)
                });
                actor.welcome = welcome;
                actor.version = launch_version;
                actor.agent_app = platform::agent_app();
                actor.spawn_background_sync();
                actor.reconcile_agent();
                actor.send_list().await;
                actor.run(requests_rx).await;
            });
        })?;
    Ok(
        move || match opened_rx.recv().context("the store thread stopped")? {
            Ok(first) => {
                let mut session = Session::new_with_selection(first, requests_tx, selected);
                session.database = database;
                Ok((session, replies_rx))
            }
            Err(failure) => {
                let mut session = Session::new(Snapshot::default(), requests_tx);
                session.database_failed(failure);
                Ok((session, replies_rx))
            }
        },
    )
}

/// Waits, with no database open, for the view to name one to try.
async fn recovery_target(
    requests: &mut mpsc::UnboundedReceiver<Request>,
    launch: &Launch,
    replies: &mpsc::UnboundedSender<Reply>,
) -> Option<PathBuf> {
    while let Some(request) = requests.recv().await {
        match request.command {
            Command::OpenDatabase(path) if path == launch.database => return Some(path),
            Command::OpenDatabase(path) => match sync_ops::check_database_path(&path) {
                Ok(()) => return Some(path),
                Err(error) => {
                    let _ = replies.send(Reply {
                        request: request.id,
                        body: ReplyBody::DatabaseFailed(DatabaseError::new(path, &error)),
                    });
                }
            },
            Command::Restore(archive) => {
                match sync_ops::restore_to_new(&launch.database, &launch.config, &archive).await {
                    Ok(path) => return Some(path),
                    Err(error) => {
                        let _ = replies.send(Reply {
                            request: request.id,
                            body: ReplyBody::Notice(failed("Could not restore", &error)),
                        });
                    }
                }
            }
            Command::Quit => {
                let _ = replies.send(Reply {
                    request: request.id,
                    body: ReplyBody::Stopped,
                });
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use aven_core::choices::TaskPriority;
    use aven_core::query::TaskItemHydration;
    use aven_core::recurrence::RecurrenceSeriesState;
    use chrono::NaiveDate;
    use sqlx::ConnectOptions as _;
    use sqlx::sqlite::SqliteConnectOptions;

    #[tokio::test]
    async fn a_quit_waits_for_the_running_round_and_replies_last() {
        let (_directory, mut actor, mut replies) = actor("Keep").await;
        let finished = Arc::new(AtomicBool::new(false));
        let round = finished.clone();
        actor.background_sync = Some(tokio::spawn(async move {
            sleep(Duration::from_millis(50)).await;
            round.store(true, Ordering::SeqCst);
        }));
        actor.quit().await;
        assert!(finished.load(Ordering::SeqCst));
        let reply = replies.recv().await.unwrap();
        assert!(matches!(reply.body, ReplyBody::Stopped));
    }

    #[tokio::test]
    async fn a_quit_leaves_a_round_that_outlasts_its_budget() {
        let (_directory, mut actor, mut replies) = actor("Keep").await;
        actor.background_sync = Some(tokio::spawn(sleep(Duration::from_secs(60))));
        tokio::time::timeout(QUIT_SYNC_BUDGET + Duration::from_secs(2), actor.quit())
            .await
            .expect("the quit did not wait for the round");
        let reply = replies.recv().await.unwrap();
        assert!(matches!(reply.body, ReplyBody::Stopped));
    }

    #[tokio::test]
    async fn a_quit_stops_background_sync_between_rounds() {
        let (directory, mut actor, _replies) = actor("Keep").await;
        actor.config = AppConfig::default();
        let (replies, _received) = mpsc::unbounded_channel();
        let client = run_sync(
            actor.store.database(),
            AppConfig::default(),
            Some(Arc::new(
                aven_core::sync::client::keys::FileProtectedStorage::new(
                    directory.path().join("keys"),
                ),
            )),
            Arc::new(Notify::new()),
            actor.sync_stop.clone(),
            replies,
            None,
        );
        actor.background_sync = Some(tokio::spawn(async move {
            assert_eq!(client.await, Client::Stopped);
        }));
        tokio::time::timeout(Duration::from_secs(5), actor.quit())
            .await
            .expect("sync stopped");
    }

    /// Waits for a reply `pick` accepts, skipping others.
    async fn reply_matching<T>(
        replies: &mut mpsc::UnboundedReceiver<Reply>,
        mut pick: impl FnMut(ReplyBody) -> Option<T>,
    ) -> T {
        timeout(Duration::from_secs(10), async {
            loop {
                let reply = replies.recv().await.expect("the actor replies");
                if let Some(found) = pick(reply.body) {
                    return found;
                }
            }
        })
        .await
        .expect("the expected reply arrived")
    }

    /// A notification service that records what it was asked to post.
    #[derive(Default)]
    struct Posted(std::sync::Mutex<Vec<String>>);

    impl Posted {
        fn titles(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
    }

    impl Deliver for Posted {
        fn deliver(&self, request: &notify::Request) -> Result<notify::Report> {
            let mut posted = self.0.lock().unwrap();
            posted.extend(request.posts.iter().map(|post| post.title.clone()));
            Ok(notify::Report {
                authorization: notify::Authorization::Allowed,
                errors: vec![None; request.posts.len()],
                delivered: Some(Vec::new()),
            })
        }
    }

    async fn posted_soon(posted: &Posted, title: &str) {
        timeout(Duration::from_secs(10), async {
            while !posted.titles().iter().any(|posted| posted == title) {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{title:?} was posted; got {:?}", posted.titles()));
    }

    #[tokio::test]
    async fn the_app_hosts_its_database_and_posts_reminders_itself() {
        let (_directory, mut actor, _replies) = actor("Keep").await;
        let posted = Arc::new(Posted::default());
        actor.notifications = posted.clone();
        let mut due = draft("Pay invoice");
        due.due_on = Some(Local::now().format("%Y-%m-%d").to_string());
        actor.store.create_task(due, None).await.unwrap();
        actor.config.reminders.enabled = true;
        actor.config.reminders.digest_time = "00:00".to_string();
        actor.spawn_background_sync();

        posted_soon(&posted, "1 due today").await;
        assert!(DeliveryLock::try_take(&actor.database).unwrap().is_none());
        let status = actor.store.database().host_status().await.unwrap().unwrap();
        assert_eq!(status.role, "desktop");
        assert_eq!(status.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(status.capabilities, ["sync", "reminders"]);
        assert!(host::lock_is_held(&actor.database).unwrap());

        timeout(Duration::from_secs(5), actor.quit()).await.unwrap();
        assert!(!host::lock_is_held(&actor.database).unwrap());
    }

    #[tokio::test]
    async fn the_app_posts_what_another_host_queued() {
        let (_directory, mut actor, _replies) = actor("Keep").await;
        let posted = Arc::new(Posted::default());
        actor.notifications = posted.clone();
        let Election::Won(_daemon) = host::elect(&actor.database).await.unwrap() else {
            panic!("the other host wins");
        };
        actor.spawn_background_sync();
        let event = notify::new_event();
        let queued = aven_core::notification_outbox::QueuedNotification {
            tag: notify::task_tag("default", "T", &event),
            event,
            kind: "available".into(),
            title: "Available APP-1".into(),
            body: "Pay invoice".into(),
            expires_at: notify::unix_now() + 60,
        };
        actor
            .store
            .database()
            .queue_notifications(&[], &[queued], notify::unix_now())
            .await
            .unwrap();

        posted_soon(&posted, "Available APP-1").await;
        timeout(Duration::from_secs(5), actor.quit()).await.unwrap();
    }

    #[tokio::test]
    async fn the_app_only_syncs_while_another_host_holds_the_lock() {
        let (_directory, mut actor, mut replies) = actor("Keep").await;
        let Election::Won(_daemon) = host::elect(&actor.database).await.unwrap() else {
            panic!("the other host wins");
        };
        let mut due = draft("Pay invoice");
        due.due_on = Some(Local::now().format("%Y-%m-%d").to_string());
        actor.store.create_task(due, None).await.unwrap();
        actor.config.reminders.enabled = true;
        actor.config.reminders.digest_time = "00:00".to_string();
        actor.spawn_background_sync();

        // A client round reports health, and the client queues no reminder.
        let health = reply_matching(&mut replies, |body| match body {
            ReplyBody::Sync(health) => Some(health),
            _ => None,
        })
        .await;
        assert_eq!(health, SyncHealth::NotSetUp);
        assert!(
            !actor
                .store
                .database()
                .outbox_has_work(notify::unix_now())
                .await
                .unwrap()
        );
        assert_eq!(actor.store.database().host_status().await.unwrap(), None);
        timeout(Duration::from_secs(5), actor.quit()).await.unwrap();
    }

    #[tokio::test]
    async fn the_app_hosts_on_its_own_databases_wake_socket() {
        let (_directory, mut actor, mut replies) = actor("Keep").await;
        actor.spawn_background_sync();

        reply_matching(&mut replies, |body| match body {
            ReplyBody::Sync(_) => Some(()),
            ReplyBody::Notice(toast) => panic!("unexpected notice {:?}", toast.title),
            _ => None,
        })
        .await;
        assert!(host::lock_is_held(&actor.database).unwrap());
        assert!(
            host::wake::paths(&actor.database)[0].exists(),
            "the app listens on its own database's socket"
        );
        timeout(Duration::from_secs(5), actor.quit()).await.unwrap();
    }

    #[test]
    fn a_running_agent_waits_only_for_a_host_other_than_itself_and_this_app() {
        let status = |role: &str, pid| aven_core::local_state::HostStatus {
            pid,
            role: role.to_string(),
            version: "0.1.0".to_string(),
            capabilities: vec![host::CAPABILITY_SYNC.to_string()],
            started_at: 0,
            heartbeat_at: 0,
            heartbeat_awake: None,
            round_started: 0,
            round_finished: 0,
        };
        assert_eq!(
            agent_waits_for(&HostState::Running(status("daemon", 7)), 9),
            None
        );
        assert_eq!(
            agent_waits_for(&HostState::Running(status("desktop", 9)), 9),
            None,
            "the agent stands by while this app hosts"
        );
        assert_eq!(agent_waits_for(&HostState::Starting, 9), None);
        assert_eq!(agent_waits_for(&HostState::Stopped(None), 9), None);
        let behind_mcp = agent_waits_for(&HostState::Running(status("mcp", 5)), 9).unwrap();
        assert!(
            behind_mcp.contains("aven mcp --sync (process 5)"),
            "{behind_mcp}"
        );
        assert!(behind_mcp.contains("takes over"));
        let behind_other_app =
            agent_waits_for(&HostState::Running(status("desktop", 6)), 9).unwrap();
        assert!(behind_other_app.contains("Aven Desktop (process 6)"));
        let stuck =
            agent_waits_for(&HostState::Unresponsive(Some(status("daemon", 4))), 9).unwrap();
        assert!(stuck.contains("stopped responding"), "{stuck}");
    }

    #[tokio::test]
    async fn another_database_is_never_hosted_here() {
        let (directory, mut actor, mut replies) = actor("Keep").await;
        let other = directory.path().join("other.sqlite");
        actor.switch_database(other.clone()).await.unwrap();
        reply_matching(&mut replies, |body| match body {
            ReplyBody::Sync(_) => Some(()),
            _ => None,
        })
        .await;
        assert!(!host::lock_is_held(&other).unwrap());
        timeout(Duration::from_secs(5), actor.quit()).await.unwrap();
    }

    #[tokio::test]
    async fn the_last_view_comes_back_and_what_is_gone_is_skipped() {
        let (_directory, mut actor, mut replies) = actor("Keep").await;
        let id = actor.store.tasks[0].task.id.clone();
        actor
            .reopen_view(
                Some(TaskQuery::Open),
                Some("no-such-project".to_string()),
                false,
                Some(id.clone()),
            )
            .await;
        assert_eq!(actor.store.view_state.query, TaskQuery::Open);
        assert_eq!(actor.selected, Some(id.clone()));
        let mut selected = None;
        while let Ok(reply) = replies.try_recv() {
            if let ReplyBody::Select(id) = reply.body {
                selected = Some(id);
            }
        }
        assert_eq!(selected, Some(id));
    }

    #[tokio::test]
    async fn sync_snapshots_keep_the_server_identity() {
        let (_directory, mut actor, _replies) = actor("Keep").await;
        for server in [
            Some("https://sync.aventasks.dev"),
            Some("https://sync.example.com:8443"),
            None,
        ] {
            actor.store.sync_status.server = server.map(str::to_string);
            let snapshot = arranged_snapshot(&actor.store, Local::now(), &Arrange::default());
            assert_eq!(snapshot.sync.server.as_deref(), server);
        }
    }

    #[tokio::test]
    async fn the_byline_names_an_update_only_after_creation() {
        let (_directory, actor, _replies) = actor("Keep").await;
        let mut item = actor.store.tasks[0].clone();
        item.task.created_at = "2026-10-23T10:00:00+00:00".to_string();
        item.task.updated_at = "2026-10-23T10:02:00+00:00".to_string();
        let now = parse_local_timestamp("2026-11-02T10:00:00+00:00").unwrap();
        let fresh = byline(&item, now);
        assert_eq!(fresh.created_ago, "10d ago");
        assert_eq!(fresh.source, None);
        assert_eq!(fresh.updated_ago, None);
        assert!(fresh.created_on.starts_with("Oct 23, 2026, "));

        item.task.updated_at = "2026-11-02T07:00:00+00:00".to_string();
        assert_eq!(byline(&item, now).updated_ago.as_deref(), Some("3h ago"));
    }

    #[tokio::test]
    async fn list_rows_include_creation_and_activity_before_details_load() {
        let (_directory, mut actor, _replies) = actor("Keep").await;
        let item = &mut actor.store.tasks[0];
        item.task.created_at = "2026-10-23T10:00:00+00:00".to_string();
        item.task.updated_at = "2026-11-02T07:00:00+00:00".to_string();
        item.task.source = TaskSource::Cli;
        let now = parse_local_timestamp("2026-11-02T10:00:00+00:00").unwrap();
        let expected = detail(item, now).row;
        let snapshot = arranged_snapshot(&actor.store, now, &Arrange::default());
        let row = snapshot.row(&expected.id).unwrap();
        assert_eq!(row.byline, expected.byline);
        assert_eq!(row.byline.created_ago, "10d ago");
        assert_eq!(row.byline.updated_ago.as_deref(), Some("3h ago"));
        assert_eq!(row.created.as_ref().map(|d| d.label.as_str()), Some("10d"));
        assert_eq!(row.created.as_ref().map(|d| d.fresh), Some(false));
        assert_eq!(row.updated.as_ref().map(|d| d.label.as_str()), Some("3h"));
        assert_eq!(row.updated.as_ref().map(|d| d.fresh), Some(true));
        assert_eq!(row.byline.source.as_deref(), Some("CLI"));
        assert_eq!(row.activity, expected.activity);
        assert_eq!(
            row.activity.last(),
            Some(&("Created from CLI".to_string(), "10d ago".to_string()))
        );
    }

    /// Every catalog sent until the newest read is done.
    async fn catalogs(
        actor: &Actor,
        replies: &mut mpsc::UnboundedReceiver<Reply>,
    ) -> Vec<Vec<CatalogTask>> {
        let read = &actor.catalog.as_ref().expect("a list was sent").task;
        while !read.is_finished() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        bodies(replies)
            .into_iter()
            .filter_map(|body| match body {
                ReplyBody::Catalog(catalog) => Some(catalog),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn the_catalog_is_read_again_only_for_a_commit_or_another_workspace() {
        let (_directory, mut actor, mut replies) = actor("Keep").await;
        actor.watch_outside_writes().await;
        let titles = |catalog: &Vec<CatalogTask>| -> Vec<String> {
            catalog.iter().map(|task| task.title.clone()).collect()
        };
        actor.send_list().await;
        let first = catalogs(&actor, &mut replies).await;
        assert_eq!(first.iter().map(titles).collect::<Vec<_>>(), [["Keep"]]);

        for command in [
            Command::ShowView(TaskQuery::Done),
            Command::ShowView(TaskQuery::Queue),
            Command::Refresh,
        ] {
            run(&mut actor, command).await;
            assert!(catalogs(&actor, &mut replies).await.is_empty());
        }

        let id = task_id(&actor, "Keep");
        run(&mut actor, Command::SetTitle(id, "Renamed".to_string())).await;
        let renamed = catalogs(&actor, &mut replies).await;
        assert_eq!(titles(renamed.last().unwrap()), ["Renamed"]);

        // A commit this process did not make.
        let mut outside = SqliteConnectOptions::new()
            .filename(&actor.database)
            .connect()
            .await
            .unwrap();
        sqlx::query("UPDATE tasks SET title = 'Outside'")
            .execute(&mut outside)
            .await
            .unwrap();
        run(&mut actor, Command::Refresh).await;
        let outside = catalogs(&actor, &mut replies).await;
        assert_eq!(titles(outside.last().unwrap()), ["Outside"]);

        actor
            .store
            .database()
            .create_workspace("Side")
            .await
            .unwrap();
        run(&mut actor, Command::Refresh).await;
        catalogs(&actor, &mut replies).await;
        run(&mut actor, Command::SwitchWorkspace("side".to_string())).await;
        let side = catalogs(&actor, &mut replies).await;
        assert!(side.last().unwrap().is_empty());
        run(&mut actor, Command::SwitchWorkspace("default".to_string())).await;
        let back = catalogs(&actor, &mut replies).await;
        assert_eq!(titles(back.last().unwrap()), ["Outside"]);
    }

    #[tokio::test]
    async fn a_failed_catalog_read_is_tried_again() {
        let (_directory, mut actor, mut replies) = actor("Keep").await;
        actor.watch_outside_writes().await;
        actor.send_list().await;
        catalogs(&actor, &mut replies).await;
        actor
            .catalog
            .as_ref()
            .unwrap()
            .failed
            .store(true, Ordering::SeqCst);
        actor.send_list().await;
        assert_eq!(catalogs(&actor, &mut replies).await.len(), 1);
    }

    /// The list must read as it does from a store that loads everything.
    #[tokio::test]
    async fn a_refresh_shows_the_selected_task_as_a_full_load_would() {
        let (_directory, mut actor, mut replies) = actor("Selected").await;
        actor.store.create_task(draft("Other"), None).await.unwrap();
        let id = task_id(&actor, "Selected");
        let pool = aven_core::test_support::pool(&actor.store.database());
        sqlx::query(
            "INSERT INTO conflicts(task_id, field, base_version, local_value, remote_value,
             local_change_id, remote_change_id, variant_a, variant_b, created_at, resolved)
             VALUES (?, 'title', NULL, 'a', 'b', NULL, 'remote', 'a', 'b', ?, 0)",
        )
        .bind(&id)
        .bind(aven_core::ids::now())
        .execute(&pool)
        .await
        .unwrap();
        run(&mut actor, Command::LoadDetail(id.clone())).await;
        run(&mut actor, Command::AddNote(id.clone(), "Seen".to_string())).await;
        bodies(&mut replies);

        let mut full = TuiStore::open(
            actor.store.database(),
            actor.store.active_workspace.clone(),
            actor.store.view_state.clone(),
            AppConfig::default(),
            RefreshScope::Everything,
        )
        .await
        .unwrap();
        full.refresh(Some(&id)).await.unwrap();
        let now = Local::now();
        let mut expected = arranged_snapshot(&full, now, &actor.arrange);
        let shown = arranged_snapshot(&actor.store, now, &actor.arrange);
        let row = shown.row(&id).unwrap();
        assert!(row.activity.len() > 1, "{:?}", row.activity);
        assert!(
            row.reason
                .as_ref()
                .is_some_and(|(label, _)| label.ends_with("conflict"))
        );
        expected.recent = shown.recent.clone();
        assert!(shown == expected);

        // Nothing the desktop loads itself or doesn't show was read.
        let item = actor.store.tasks.iter().find(|item| item.task.id == id);
        assert_eq!(item.unwrap().hydration, TaskItemHydration::Summary);
        assert!(actor.store.recent_actions.is_empty());
        run(&mut actor, Command::ShowView(TaskQuery::RecentActions)).await;
        full.show_view_restoring(TaskQuery::RecentActions, &SelectionRestore::Default)
            .await
            .unwrap();
        assert!(!full.recent_actions.is_empty());
        assert_eq!(actor.store.recent_actions, full.recent_actions);
    }

    #[tokio::test]
    async fn a_task_made_here_names_no_source() {
        let (_directory, actor, _replies) = actor("Keep").await;
        let item = &actor.store.tasks[0];
        let lines = activity(item, Local::now());
        assert_eq!(lines.last().unwrap().0, "Created");
    }

    #[tokio::test]
    async fn loaded_activity_names_the_creation_once() {
        let (_directory, actor, _replies) = actor("Keep").await;
        let id = actor.store.tasks[0].task.id.clone();
        let item = actor.store.load_task_item(&id).await.unwrap().unwrap();
        assert!(
            item.activity
                .iter()
                .any(|action| action.op_type == aven_core::change_log::op_type::CREATE_TASK)
        );
        let lines = activity(&item, Local::now());
        assert_eq!(lines, vec![("Created".to_string(), "just now".to_string())]);
    }

    fn draft(title: &str) -> TaskDraft {
        TaskDraft {
            metadata: Vec::new(),
            title: title.to_string(),
            description: String::new(),
            project: Some("app".to_string()),
            status: Some("todo".to_string()),
            priority: "none".to_string(),
            source: TaskSource::Unknown,
            labels: Vec::new(),
            available_at: None,
            due_on: None,
            is_epic: false,
        }
    }

    #[test]
    fn saved_views_validate_query_and_layout() {
        for (name, query, columns) in [
            ("Open", TaskQuery::Open, true),
            ("Upcoming", TaskQuery::Upcoming, false),
            ("removed-view", TaskQuery::Queue, false),
        ] {
            let state = initial_view(Some(&SavedView {
                view: name.to_string(),
                project: Some("work".to_string()),
                columns: true,
                selected: None,
            }));
            assert_eq!(state.query, query);
            assert_eq!(state.scope, TaskScope::Project("work".to_string()));
            assert_eq!(state.layout == TaskLayout::Columns, columns);
        }
    }

    #[test]
    fn startup_loads_the_saved_view_before_exposing_a_session() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("db.sqlite");
        let selected = runtime.block_on(async {
            let mut store = open_store(&path, &AppConfig::default()).await.unwrap();
            store.create_task(draft("Not in Done"), None).await.unwrap();
            let mut done = draft("Previously completed");
            done.status = Some("done".to_string());
            store.create_task(done, None).await.unwrap();
            let mut done = draft("Another completed task");
            done.status = Some("done".to_string());
            store.create_task(done, None).await.unwrap();
            store
                .show_view_restoring(TaskQuery::Done, &SelectionRestore::Default)
                .await
                .unwrap();
            store.tasks[1].task.id.clone()
        });
        let finish = prepare(
            runtime.handle().clone(),
            Launch {
                database: path,
                config: AppConfig::default(),
                config_file: None,
                storage: None,
                version: "0.0.0".to_string(),
            },
            Some(SavedView {
                view: "Done".to_string(),
                project: Some("deleted-project".to_string()),
                columns: false,
                selected: Some(selected.to_string()),
            }),
        )
        .unwrap();
        let (mut session, mut replies) = finish().unwrap();
        assert!(session.database_error.is_none());
        assert_eq!(session.snapshot.view.query, TaskQuery::Done);
        assert_eq!(session.snapshot.view.project, None);
        assert_eq!(session.snapshot.tasks.len(), 2);
        assert!(
            session
                .snapshot
                .tasks
                .iter()
                .all(|task| task.status == TaskStatus::Done)
        );
        assert_ne!(session.snapshot.tasks[0].id, selected);
        assert_eq!(session.selected, Some(selected));
        session.quit();
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let reply = replies.recv().await.expect("store replies before stopping");
                    if matches!(reply.body, ReplyBody::Stopped) {
                        break;
                    }
                    session.apply(reply);
                }
            })
            .await
            .unwrap();
        });
        assert_eq!(session.snapshot.view.query, TaskQuery::Done);
    }

    #[test]
    fn preparing_does_not_wait_for_the_database_open_lock() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("db.sqlite");
        let lock =
            std::fs::File::create(directory.path().join("db.sqlite.aven-open.lock")).unwrap();
        lock.lock().unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let handle = runtime.handle().clone();
        let (sent, received) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            assert!(
                sent.send(prepare(
                    handle,
                    Launch {
                        database: path,
                        config: AppConfig::default(),
                        config_file: None,
                        storage: None,
                        version: "0.0.0".to_string(),
                    },
                    None
                ))
                .is_ok()
            );
        });
        let prepared = received.recv_timeout(Duration::from_secs(2));
        drop(lock);
        let (mut session, mut replies) = prepared
            .expect("native initialization can proceed while SQLite is locked")
            .unwrap()()
        .unwrap();
        thread.join().unwrap();
        assert!(session.database_error.is_none());
        session.quit();
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                while !matches!(replies.recv().await.unwrap().body, ReplyBody::Stopped) {}
            })
            .await
            .unwrap();
        });
    }

    #[test]
    fn a_damaged_database_opens_the_gate_and_stays_as_it_was() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("db.sqlite");
        std::fs::write(&path, "not a database, and not empty either").unwrap();
        let before = std::fs::read(&path).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let launch = Launch {
            database: path.clone(),
            config: AppConfig::default(),
            config_file: None,
            storage: Some(Arc::new(
                aven_core::sync::client::keys::FileProtectedStorage::new(
                    directory.path().join("keys"),
                ),
            )),
            version: "0.0.0".to_string(),
        };
        let (mut session, mut replies) = start(runtime.handle().clone(), launch).unwrap();
        let error = session.database_error.as_ref().unwrap();
        assert_eq!(error.path, path);
        assert!(error.restore_helps);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        session.quit();
        let reply = runtime.block_on(replies.recv()).unwrap();
        assert!(matches!(reply.body, ReplyBody::Stopped));
    }

    #[test]
    fn a_known_open_failure_reads_plainly_and_does_not_lead_with_restore() {
        let error = anyhow::anyhow!(
            "error e2ee-installation-fenced encrypted-tail-and-replacement-unavailable"
        )
        .context("could not open the database");
        let failure = DatabaseError::new(PathBuf::from("/db.sqlite"), &error);
        assert!(!failure.restore_helps);
        assert!(
            failure.message.contains("encrypted sync"),
            "{}",
            failure.message
        );
        assert!(!failure.message.contains("e2ee-installation-fenced"));
    }

    #[tokio::test]
    async fn settings_edits_refuse_a_bad_digest_time() {
        let (_directory, mut actor, mut replies) = actor("One").await;
        let reminders = Reminders {
            digest_time: "25:00".to_string(),
            ..Reminders::default()
        };
        run(
            &mut actor,
            Command::Settings(SettingsEdit::Reminders(reminders)),
        )
        .await;
        assert!(
            bodies(&mut replies)
                .iter()
                .any(|body| matches!(body, ReplyBody::Notice(_)))
        );
        assert_ne!(actor.config.reminders.digest_time, "25:00");
    }

    #[test]
    fn the_sync_switch_follows_the_agent() {
        let status = |sync_when_quit, wanted, agent| BackgroundStatus {
            managed: true,
            sync_when_quit,
            wanted,
            agent,
            ..BackgroundStatus::default()
        };
        // An unset intent with sync enabled and no agent: nothing syncs.
        assert!(!status(true, false, AgentShown::Off).keeps_syncing());
        assert!(status(true, true, AgentShown::Running).keeps_syncing());
        assert!(status(true, true, AgentShown::NotRunning).keeps_syncing());
        assert!(status(true, false, AgentShown::Running).keeps_syncing());
        assert!(!status(true, true, AgentShown::TurnedOff).keeps_syncing());
        assert!(!status(false, true, AgentShown::Running).keeps_syncing());
        let unmanaged = BackgroundStatus {
            managed: false,
            ..status(true, false, AgentShown::Unknown)
        };
        assert!(unmanaged.keeps_syncing());
    }

    #[test]
    fn the_agent_shows_login_items_first_then_what_runs() {
        let status = |installed, running, login_item| AgentStatus {
            installed,
            program: None,
            loaded: running,
            running,
            login_item,
        };
        assert_eq!(
            agent_shown(&status(true, false, LoginItem::TurnedOff), false),
            AgentShown::TurnedOff
        );
        assert_eq!(
            agent_shown(&status(false, false, LoginItem::TurnedOff), true),
            AgentShown::TurnedOff
        );
        assert_eq!(
            agent_shown(&status(false, false, LoginItem::TurnedOff), false),
            AgentShown::Off
        );
        assert_eq!(
            agent_shown(&status(true, true, LoginItem::Allowed), false),
            AgentShown::Running
        );
        assert_eq!(
            agent_shown(&status(true, false, LoginItem::Unknown), true),
            AgentShown::NotRunning
        );
        assert_eq!(
            agent_shown(&status(false, false, LoginItem::Allowed), false),
            AgentShown::Off
        );
    }

    #[tokio::test]
    async fn a_new_project_takes_its_prefix_or_leaves_nothing() {
        let (_directory, mut actor, mut replies) = actor("One").await;
        let new = |name: &str, prefix: &str| {
            Command::Settings(SettingsEdit::NewProject {
                name: name.to_string(),
                prefix: prefix.to_string(),
            })
        };
        run(&mut actor, new("Website", "WEB")).await;
        run(&mut actor, new("Mobile", "")).await;
        let prefix_of = |actor: &Actor, name: &str| {
            let project = actor
                .store
                .projects
                .iter()
                .find(|project| project.name == name);
            project.map(|project| project.prefix.clone())
        };
        assert_eq!(prefix_of(&actor, "Website").as_deref(), Some("WEB"));
        assert!(prefix_of(&actor, "Mobile").is_some());
        bodies(&mut replies);
        run(&mut actor, new("Website", "ZZ")).await;
        run(&mut actor, new("Other", "WEB")).await;
        run(&mut actor, new("Bad", "!")).await;
        assert_eq!(prefix_of(&actor, "Website").as_deref(), Some("WEB"));
        assert_eq!(prefix_of(&actor, "Other"), None);
        assert_eq!(prefix_of(&actor, "Bad"), None);
    }

    #[tokio::test]
    async fn deleting_a_project_refreshes_the_sidebar_settings_and_scope() {
        let (_directory, mut actor, mut replies) = actor("Keep").await;
        for name in ["Website", "Empty"] {
            run(
                &mut actor,
                Command::Settings(SettingsEdit::NewProject {
                    name: name.to_string(),
                    prefix: String::new(),
                }),
            )
            .await;
        }
        let mut task = draft("Keep project history");
        task.project = Some("website".to_string());
        actor.store.create_task(task, None).await.unwrap();
        run(
            &mut actor,
            Command::ShowProject(Some("website".to_string())),
        )
        .await;
        bodies(&mut replies);

        run(
            &mut actor,
            Command::Settings(SettingsEdit::DeleteProject("website".to_string())),
        )
        .await;
        let seen = bodies(&mut replies);
        let list = lists(&seen).pop().unwrap();
        assert_eq!(list.view.project, None);
        assert!(list.tasks.iter().any(|row| row.title == "Keep"));
        let retained = list
            .tasks
            .iter()
            .find(|row| row.title == "Keep project history")
            .unwrap();
        assert_eq!(retained.project_key, "website");
        assert!(!retained.deleted);
        assert!(!list.projects.iter().any(|project| project.key == "website"));
        assert!(list.projects.iter().any(|project| project.key == "empty"));
        let settings = seen
            .iter()
            .find_map(|body| match body {
                ReplyBody::Settings(settings) => Some(settings),
                _ => None,
            })
            .unwrap();
        assert!(
            !settings
                .projects
                .iter()
                .any(|project| project.key == "website")
        );

        run(
            &mut actor,
            Command::Settings(SettingsEdit::DeleteProject("empty".to_string())),
        )
        .await;
        assert!(
            !actor
                .store
                .projects
                .iter()
                .any(|project| project.key == "empty")
        );
        assert_eq!(actor.store.view_state.scope, TaskScope::Workspace);
        assert!(
            actor
                .edit_settings(SettingsEdit::DeleteProject("missing".to_string()))
                .await
                .is_err()
        );
        assert!(
            actor
                .store
                .tasks
                .iter()
                .any(|item| item.task.title == "Keep")
        );
    }

    #[tokio::test]
    async fn a_restore_waits_for_a_running_sync_operation() {
        let (directory, mut actor, mut replies) = actor("One").await;
        actor.sync_busy.store(true, Ordering::SeqCst);
        let archive = directory.path().join("backup.sqlite");
        run(&mut actor, Command::Restore(archive)).await;
        let found = bodies(&mut replies);
        assert!(
            found
                .iter()
                .any(|body| matches!(body, ReplyBody::Notice(toast) if toast.title == SYNC_BUSY))
        );
        let names = std::fs::read_dir(directory.path()).unwrap();
        let names: Vec<_> = names.map(|entry| entry.unwrap().file_name()).collect();
        assert!(
            !names
                .iter()
                .any(|name| name.to_string_lossy().contains("restored"))
        );
    }

    #[tokio::test]
    async fn settings_edits_reach_the_store() {
        let (_directory, mut actor, mut replies) = actor("One").await;
        let edit = SettingsEdit::NewLabel("Needs Review".to_string());
        run(&mut actor, Command::Settings(edit)).await;
        bodies(&mut replies);
        let data = actor.settings_data().await.unwrap();
        assert!(
            data.labels.iter().any(|(name, _)| name == "needs-review"),
            "{:?}",
            data.labels
        );
    }

    async fn actor(title: &str) -> (tempfile::TempDir, Actor, mpsc::UnboundedReceiver<Reply>) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("db.sqlite");
        let mut store = open_store(&path, &AppConfig::default()).await.unwrap();
        store.create_task(draft(title), None).await.unwrap();
        let (replies, received) = mpsc::unbounded_channel();
        let actor = Actor::new(
            store,
            path,
            AppConfig::default(),
            replies,
            Arc::new(Notify::new()),
            Some(Arc::new(
                aven_core::sync::client::keys::FileProtectedStorage::new(
                    directory.path().join("keys"),
                ),
            )),
        );
        (directory, actor, received)
    }

    fn bodies(replies: &mut mpsc::UnboundedReceiver<Reply>) -> Vec<ReplyBody> {
        std::iter::from_fn(|| replies.try_recv().ok())
            .map(|reply| reply.body)
            .collect()
    }

    fn status_of(actor: &Actor, title: &str) -> TaskStatus {
        let item = actor
            .store
            .tasks
            .iter()
            .find(|item| item.task.title == title);
        item.expect("a task with that title").task.status
    }

    fn saved_message(bodies: &[ReplyBody]) -> Option<Toast> {
        bodies.iter().find_map(|body| match body {
            ReplyBody::Saved(toast) => Some(toast.clone()),
            _ => None,
        })
    }

    fn new_task(title: &str, schedule: &str) -> NewTask {
        NewTask {
            title: title.to_string(),
            schedule: schedule.to_string(),
            priority: "none".to_string(),
            ..NewTask::default()
        }
    }

    #[tokio::test]
    async fn a_typed_schedule_saves_the_dates_it_means() {
        let (_directory, mut actor, _replies) = actor("One").await;
        actor
            .create(&new_task("Later", "tomorrow at 9am"), false)
            .await
            .unwrap();
        actor
            .create(&new_task("Dated", "due next friday"), false)
            .await
            .unwrap();
        let id = task_id(&actor, "Dated");
        let mut tasks = actor.store.tasks.iter();
        let task = &tasks.find(|item| item.task.id == id).unwrap().task;
        let due = task.due_on.clone().unwrap();
        assert!(due.parse::<NaiveDate>().is_ok(), "{due}");
    }

    #[tokio::test]
    async fn bulk_writes_only_the_ids_it_was_given() {
        let (_directory, mut actor, mut replies) = actor("One").await;
        for title in ["Two", "Three"] {
            actor.store.create_task(draft(title), None).await.unwrap();
        }
        let ids = vec![task_id(&actor, "One"), task_id(&actor, "Three")];
        run(
            &mut actor,
            Command::Bulk(ids, Bulk::Priority(TaskPriority::High)),
        )
        .await;
        let priority = |actor: &Actor, title: &str| {
            let item = actor
                .store
                .tasks
                .iter()
                .find(|item| item.task.title == title);
            item.unwrap().task.priority
        };
        assert_eq!(priority(&actor, "One"), TaskPriority::High);
        assert_eq!(priority(&actor, "Two"), TaskPriority::None);
        assert_eq!(priority(&actor, "Three"), TaskPriority::High);
        bodies(&mut replies);
    }

    #[tokio::test]
    async fn bulk_refuses_when_a_marked_task_is_gone() {
        let (_directory, mut actor, mut replies) = actor("One").await;
        let ids = vec![task_id(&actor, "One"), TaskId::new()];
        run(
            &mut actor,
            Command::Bulk(ids, Bulk::Status(TaskStatus::Done)),
        )
        .await;
        assert_eq!(status_of(&actor, "One"), TaskStatus::Todo);
        let bodies = bodies(&mut replies);
        assert!(format!("{bodies:?}").contains("A marked task is no longer available"));
    }

    #[tokio::test]
    async fn a_template_edit_leaves_the_current_task() {
        let (_directory, mut actor, mut replies) = actor("Other").await;
        let mut task = new_task("Review", "every friday at 09:00");
        task.description = "Old".to_string();
        run(&mut actor, Command::Create(Box::new(task))).await;
        run(
            &mut actor,
            Command::ShowRecurring(RecurrenceSeriesLifecycleFilter::All),
        )
        .await;
        let series = actor.store.recurrence_series[0].series.id.clone();
        run(
            &mut actor,
            Command::SetTemplate(series.clone(), "New".to_string()),
        )
        .await;

        let detail = actor.series_detail(&series).await.unwrap();
        assert_eq!(detail.description, "New");
        let current = detail.current.expect("the first occurrence").id;
        let pool = aven_core::test_support::pool(&actor.store.database());
        let description: String = sqlx::query_scalar("SELECT description FROM tasks WHERE id = ?")
            .bind(&current)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(description, "Old");
        bodies(&mut replies);
    }

    #[tokio::test]
    async fn a_series_pauses_resumes_and_stops_with_the_current_task_kept() {
        let (_directory, mut actor, mut replies) = actor("Other").await;
        let task = new_task("Review", "every friday at 09:00");
        run(&mut actor, Command::Create(Box::new(task))).await;
        run(
            &mut actor,
            Command::ShowRecurring(RecurrenceSeriesLifecycleFilter::All),
        )
        .await;
        let series = actor.store.recurrence_series[0].series.id.clone();
        let state = |detail: SeriesDetail| detail.state;

        run(&mut actor, Command::PauseSeries(series.clone())).await;
        let paused = actor.series_detail(&series).await.unwrap();
        assert_eq!(state(paused), RecurrenceSeriesState::Paused);
        run(&mut actor, Command::ResumeSeries(series.clone())).await;
        let resumed = actor.series_detail(&series).await.unwrap();
        assert_eq!(state(resumed), RecurrenceSeriesState::Active);
        run(&mut actor, Command::StopSeries(series.clone(), false)).await;
        let stopped = actor.series_detail(&series).await.unwrap();
        assert_eq!(state(stopped), RecurrenceSeriesState::Stopped);
        bodies(&mut replies);
    }

    #[tokio::test]
    async fn a_replacement_starts_from_the_series_rule_time_and_due_policy() {
        let (_directory, mut actor, mut replies) = actor("Other").await;
        let task = new_task("Review", "every Friday at 14:30, no due");
        run(&mut actor, Command::Create(Box::new(task))).await;
        run(
            &mut actor,
            Command::ShowRecurring(RecurrenceSeriesLifecycleFilter::All),
        )
        .await;
        let series = actor.store.recurrence_series[0].series.id.clone();
        let detail = actor.series_detail(&series).await.unwrap();
        assert_eq!(detail.rule, "weekly on fri");
        assert_eq!(detail.schedule, "Every Friday at 14:30, no due");

        let mut task = new_task("Replacement", &detail.schedule);
        task.replaces = Some(series);
        run(&mut actor, Command::Create(Box::new(task))).await;
        let bodies = bodies(&mut replies);
        assert!(!format!("{bodies:?}").contains("A replacement needs a repeating schedule"));
        let replacement = actor
            .store
            .recurrence_series
            .iter()
            .find(|row| row.series.title == "Replacement")
            .expect("the replacement series exists");
        assert_eq!(
            replacement.series.available_local_time,
            chrono::NaiveTime::from_hms_opt(14, 30, 0)
        );
        assert_eq!(replacement.series.due_policy, RecurrenceDuePolicy::None);
    }

    #[tokio::test]
    async fn a_replacement_without_a_repeating_schedule_is_refused() {
        let (_directory, mut actor, mut replies) = actor("Other").await;
        let task = new_task("Review", "every friday at 09:00");
        run(&mut actor, Command::Create(Box::new(task))).await;
        run(
            &mut actor,
            Command::ShowRecurring(RecurrenceSeriesLifecycleFilter::All),
        )
        .await;
        let series = actor.store.recurrence_series[0].series.id.clone();
        let mut task = new_task("Replacement", "tomorrow");
        task.replaces = Some(series.clone());
        run(&mut actor, Command::Create(Box::new(task))).await;
        let bodies = bodies(&mut replies);
        assert!(format!("{bodies:?}").contains("A replacement needs a repeating schedule"));
    }

    #[tokio::test]
    async fn an_epic_gains_and_loses_children_and_says_what_stays_open() {
        let (_directory, mut actor, mut replies) = actor("Loose").await;
        let epic = TaskDraft {
            is_epic: true,
            ..draft("Launch")
        };
        actor.store.create_task(epic, None).await.unwrap();
        actor.store.create_task(draft("Other"), None).await.unwrap();
        let (epic, loose) = (task_id(&actor, "Launch"), task_id(&actor, "Loose"));
        let other = task_id(&actor, "Other");
        run(&mut actor, Command::AddChild(epic.clone(), loose.clone())).await;
        run(&mut actor, Command::AddChild(epic.clone(), other.clone())).await;
        run(&mut actor, Command::RemoveChild(other)).await;
        run(
            &mut actor,
            Command::CreateChild(epic.clone(), "Fresh".to_string()),
        )
        .await;
        bodies(&mut replies);

        run(&mut actor, Command::SetStatus(epic, TaskStatus::Done)).await;
        let toast = saved_message(&bodies(&mut replies)).unwrap();
        assert_eq!(toast.title, "Marked done");
        assert_eq!(
            toast.detail.as_deref(),
            Some("Launch still has 2 open tasks")
        );
    }

    #[tokio::test]
    async fn an_epic_lists_its_children_in_order_without_one_that_cannot_be_read() {
        let (_directory, mut actor, mut replies) = actor("Loose").await;
        let epic = TaskDraft {
            is_epic: true,
            ..draft("Launch")
        };
        actor.store.create_task(epic, None).await.unwrap();
        let epic = task_id(&actor, "Launch");
        for title in ["First", "Second", "Third", "Fourth"] {
            let child = Command::CreateChild(epic.clone(), title.to_string());
            run(&mut actor, child).await;
        }
        let (first, second) = (task_id(&actor, "First"), task_id(&actor, "Second"));
        run(&mut actor, Command::AddBlocker(second.clone(), first)).await;
        bodies(&mut replies);
        let item = actor.store.load_task_item(&epic).await.unwrap().unwrap();
        let linked: Vec<TaskId> = (item.epic_children.iter())
            .map(|link| link.task_id.clone())
            .collect();
        assert_eq!(linked.len(), 4);

        let loaded = aven_core::refs::display_ref_loads();
        run(&mut actor, Command::Peek(epic.clone())).await;
        assert_eq!(aven_core::refs::display_ref_loads() - loaded, 1);
        let children = detail_in(bodies(&mut replies)).children;
        let shown: Vec<TaskId> = (children.iter())
            .map(|child| child.link.id.clone())
            .collect();
        assert_eq!(shown, linked);
        let waiting = children.iter().find(|child| child.link.id == second);
        assert!(waiting.unwrap().note.starts_with("Waits on "));

        // Text that is not UTF-8 fails every read that includes this task.
        let bad = task_id(&actor, "Third");
        let mut connection = SqliteConnectOptions::new()
            .filename(&actor.database)
            .connect()
            .await
            .unwrap();
        sqlx::query("UPDATE tasks SET description = CAST(x'ff' AS TEXT) WHERE id = ?")
            .bind(bad.as_str())
            .execute(&mut connection)
            .await
            .unwrap();
        assert!(actor.store.load_task_item(&bad).await.is_err());

        run(&mut actor, Command::Peek(epic)).await;
        let children = detail_in(bodies(&mut replies)).children;
        let shown: Vec<TaskId> = (children.iter())
            .map(|child| child.link.id.clone())
            .collect();
        let readable: Vec<TaskId> = linked.into_iter().filter(|id| *id != bad).collect();
        assert_eq!(shown, readable);
    }

    #[tokio::test]
    async fn an_epic_lists_every_finished_occurrence_of_a_recurring_child() {
        let (_directory, mut actor, mut replies) = actor("Loose").await;
        let epic = TaskDraft {
            is_epic: true,
            ..draft("Garden")
        };
        actor.store.create_task(epic, None).await.unwrap();
        let epic = task_id(&actor, "Garden");
        let task = new_task("Water plants", "every day");
        run(&mut actor, Command::Create(Box::new(task))).await;
        let pool = aven_core::test_support::pool(&actor.store.database());
        for _ in 0..3 {
            let open: String = sqlx::query_scalar(
                "SELECT id FROM tasks WHERE title = 'Water plants' AND status != 'done'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            let open: TaskId = open.parse().unwrap();
            run(&mut actor, Command::AddChild(epic.clone(), open.clone())).await;
            run(&mut actor, Command::SetStatus(open, TaskStatus::Done)).await;
        }
        bodies(&mut replies);
        let item = actor.store.load_task_item(&epic).await.unwrap().unwrap();
        let linked: Vec<TaskId> = (item.epic_children.iter())
            .map(|link| link.task_id.clone())
            .collect();
        assert_eq!(linked.len(), 3);

        run(&mut actor, Command::Peek(epic)).await;
        let children = detail_in(bodies(&mut replies)).children;
        let shown: Vec<TaskId> = (children.iter())
            .map(|child| child.link.id.clone())
            .collect();
        assert_eq!(shown, linked);
    }

    #[tokio::test]
    async fn resolving_a_conflict_writes_one_field_with_the_chosen_value() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        let id = task_id(&actor, "Stored");
        let pool = aven_core::test_support::pool(&actor.store.database());
        for (field, local, remote) in [
            ("title", "Local title", "Remote title"),
            ("description", "Local body", "Remote body"),
        ] {
            sqlx::query(
                "INSERT INTO conflicts(task_id, field, base_version, local_value, remote_value,
                 local_change_id, remote_change_id, variant_a, variant_b, created_at, resolved)
                 VALUES (?, ?, NULL, ?, ?, NULL, ?, 'a', 'b', ?, 0)",
            )
            .bind(&id)
            .bind(field)
            .bind(local)
            .bind(remote)
            .bind(aven_core::ids::new_id())
            .bind(aven_core::ids::now())
            .execute(&pool)
            .await
            .unwrap();
        }
        actor.store.refresh(None).await.unwrap();
        let item = actor.store.tasks[0].clone();
        let targets = actor.store.conflict_targets_for(&item).await.unwrap();
        assert_eq!(targets.len(), 2);
        let title = targets
            .iter()
            .find(|target| target.field == "title")
            .unwrap();
        let command = Command::ResolveConflict(Box::new(title.clone()), "Remote title".to_string());
        run(&mut actor, command).await;

        let item = actor.store.tasks[0].clone();
        assert_eq!(item.task.title, "Remote title");
        let left = actor.store.conflict_targets_for(&item).await.unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].field, "description");
        bodies(&mut replies);
    }

    #[test]
    fn a_gist_goes_to_the_program_as_a_secret_and_reports_its_failure() {
        let directory = tempfile::tempdir().unwrap();
        let script = directory.path().join("gh");
        let log = directory.path().join("args");
        let body = format!(
            "#!/bin/sh\necho \"$@\" > {}\ncat >> {}\necho https://gist.example/1\n",
            log.display(),
            log.display()
        );
        std::fs::write(&script, body).unwrap();
        let mut permissions = std::fs::metadata(&script).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
        std::fs::set_permissions(&script, permissions).unwrap();

        let url = create_secret_gist(script.as_os_str(), "# Report", "a.md", "Desc").unwrap();
        assert_eq!(url, "https://gist.example/1");
        let seen = std::fs::read_to_string(&log).unwrap();
        assert!(seen.starts_with("gist create --filename a.md --desc Desc -"));
        assert!(!seen.contains("--public"));
        assert!(seen.contains("# Report"));

        std::fs::write(
            &script,
            "#!/bin/sh\ncat > /dev/null\necho denied >&2\nexit 1\n",
        )
        .unwrap();
        let error = create_secret_gist(script.as_os_str(), "x", "a.md", "Desc").unwrap_err();
        assert_eq!(error.to_string(), "denied");
    }

    #[tokio::test]
    async fn a_refresh_failure_after_a_save_reports_saved() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        let id = actor.store.tasks[0].task.id.clone();
        actor.store.fail_next_refresh();
        let command = Command::SetTitle(id, "Renamed".to_string());
        actor.handle(Request { id: 1, command }).await;

        let bodies = bodies(&mut replies);
        assert!(
            matches!(bodies[..], [ReplyBody::SavedRefreshFailed(_)]),
            "{bodies:?}"
        );
        actor.store.refresh(None).await.unwrap();
        assert_eq!(actor.store.tasks[0].task.title, "Renamed");
    }

    #[tokio::test]
    async fn a_finished_task_stays_until_selection_moves_on() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        actor.store.create_task(draft("Next"), None).await.unwrap();
        let id = |store: &TuiStore, title: &str| {
            let item = store.tasks.iter().find(|item| item.task.title == title);
            item.expect("a task with that title").task.id.clone()
        };
        let (stored, next) = (id(&actor.store, "Stored"), id(&actor.store, "Next"));
        actor.selected = Some(stored.clone());
        let command = Command::SetStatus(stored.clone(), TaskStatus::Done);
        actor.handle(Request { id: 1, command }).await;
        actor.outside_change().await;
        assert!(actor.store.tasks.iter().any(|item| item.task.id == stored));

        actor.selected = Some(next);
        actor.outside_change().await;
        assert!(actor.store.tasks.iter().all(|item| item.task.id != stored));
        bodies(&mut replies);
    }

    #[tokio::test]
    async fn waiting_detail_loads_give_way_to_the_newest_and_nothing_else_does() {
        let (directory, mut actor, mut replies) = actor("First").await;
        for title in ["Second", "Third"] {
            actor.store.create_task(draft(title), None).await.unwrap();
        }
        let [first, second, third] =
            ["First", "Second", "Third"].map(|title| task_id(&actor, title));
        let (requests, received) = mpsc::unbounded_channel();
        let commands = [
            Command::LoadDetail(first.clone()),
            Command::SetStatus(first.clone(), TaskStatus::Done),
            Command::Peek(second.clone()),
            Command::SetTitle(second.clone(), "Renamed".to_string()),
            Command::LoadDetail(second),
            Command::LoadDetail(third.clone()),
            Command::CopyReport(third.clone()),
            Command::Quit,
        ];
        for (at, command) in commands.into_iter().enumerate() {
            let id = at as u64 + 1;
            requests.send(Request { id, command }).unwrap();
        }
        drop(requests);

        actor.run(received).await;

        let replies: Vec<Reply> = std::iter::from_fn(|| replies.try_recv().ok()).collect();
        let answered = |wanted: fn(&ReplyBody) -> bool| -> Vec<u64> {
            let matching = replies.iter().filter(|reply| wanted(&reply.body));
            matching.map(|reply| reply.request).collect()
        };
        assert_eq!(answered(|body| matches!(body, ReplyBody::Detail(_))), [6]);
        // A clock or outside-write refresh may add lists of its own.
        let mut lists = answered(|body| matches!(body, ReplyBody::List(_)));
        lists.dedup();
        assert!(lists.is_sorted() && lists.contains(&2) && lists.contains(&4));
        assert_eq!(answered(|body| matches!(body, ReplyBody::Copied(_))), [7]);
        assert_eq!(answered(|body| matches!(body, ReplyBody::Stopped)), [8]);
        assert!(replies.iter().any(|reply| matches!(
            &reply.body,
            ReplyBody::Detail(detail) if detail.task_id == third
        )));
        // The skipped load still selected the task, which keeps its finished row.
        let kept = replies.iter().find_map(|reply| match &reply.body {
            ReplyBody::List(list) if reply.request == 2 => Some(list.row(&first).is_some()),
            _ => None,
        });
        assert_eq!(kept, Some(true));
        let path = directory.path().join("db.sqlite");
        let store = open_store(&path, &AppConfig::default()).await.unwrap();
        assert!(store.tasks.iter().any(|item| item.task.title == "Renamed"));
    }

    #[tokio::test]
    async fn a_new_task_ignores_the_selected_tasks_project() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        let elsewhere = TaskDraft {
            project: Some("other".to_string()),
            ..draft("Elsewhere")
        };
        actor.store.create_task(elsewhere, None).await.unwrap();
        let find = |store: &TuiStore, title: &str| {
            let item = store.tasks.iter().find(|item| item.task.title == title);
            item.expect("a task with that title").task.clone()
        };
        actor.selected = Some(find(&actor.store, "Elsewhere").id);
        let command = Command::Create(Box::new(NewTask::titled("Second")));
        actor.handle(Request { id: 1, command }).await;

        assert!(
            bodies(&mut replies)
                .iter()
                .any(|body| matches!(body, ReplyBody::Created(_)))
        );
        let first = actor.store.projects[0].key.clone();
        assert_ne!(first, "other");
        assert_eq!(find(&actor.store, "Second").project_key, first);
    }

    #[tokio::test]
    async fn a_refresh_failure_after_a_create_reports_saved_once() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        actor.store.fail_next_refresh();
        let command = Command::Create(Box::new(NewTask::titled("Second")));
        actor.handle(Request { id: 1, command }).await;

        let bodies = bodies(&mut replies);
        let saved = bodies
            .iter()
            .filter(|body| matches!(body, ReplyBody::SavedRefreshFailed(_)));
        assert_eq!(saved.count(), 1, "{bodies:?}");
        assert!(
            !bodies
                .iter()
                .any(|body| matches!(body, ReplyBody::SaveFailed(..)))
        );
        actor.store.refresh(None).await.unwrap();
        assert_eq!(actor.store.tasks.len(), 2);
    }

    #[tokio::test]
    async fn a_write_that_cannot_run_reports_failure_and_can_be_retried() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        let command = Command::SetTitle(TaskId::new(), "Nowhere".to_string());
        actor
            .handle(Request {
                id: 1,
                command: command.clone(),
            })
            .await;

        let bodies = bodies(&mut replies);
        assert!(
            matches!(&bodies[0], ReplyBody::SaveFailed(failed, _) if *failed == command),
            "{bodies:?}"
        );
        assert!(matches!(bodies[1], ReplyBody::List(_)), "{bodies:?}");
    }

    /// The app's session on this actor's replies, as the window drives it.
    struct Screen {
        session: Session,
        requests: mpsc::UnboundedReceiver<Request>,
        replies: mpsc::UnboundedReceiver<Reply>,
    }

    impl Screen {
        async fn new(actor: &mut Actor, replies: mpsc::UnboundedReceiver<Reply>) -> Self {
            let (sent, requests) = mpsc::unbounded_channel();
            let session = Session::new(snapshot(&actor.store, Local::now()), sent);
            let mut screen = Self {
                session,
                requests,
                replies,
            };
            screen.settle(actor).await;
            screen
        }

        /// Answers what the session asks for until it asks for nothing.
        async fn settle(&mut self, actor: &mut Actor) {
            loop {
                while let Ok(reply) = self.replies.try_recv() {
                    self.session.apply(reply);
                }
                let Ok(request) = self.requests.try_recv() else {
                    break;
                };
                Box::pin(actor.handle(request)).await;
            }
        }

        fn shows(&self) -> (Snapshot, Option<Detail>, Option<TaskId>) {
            let session = &self.session;
            let mut list = session.snapshot.clone();
            // The rows are in arbitrary order; the groups say what shows where.
            let order: Vec<Vec<TaskId>> = (list.groups.iter())
                .map(|group| {
                    let ids = group.rows.iter().map(|row| list.tasks[*row].id.clone());
                    ids.collect()
                })
                .collect();
            list.tasks.sort_by(|a, b| a.id.cmp(&b.id));
            // This only stands in until the details load, which every list
            // asks for.
            for row in &mut list.tasks {
                row.activity.clear();
            }
            for (group, ids) in list.groups.iter_mut().zip(order) {
                group.rows = (ids.iter())
                    .map(|id| list.tasks.iter().position(|row| row.id == *id).unwrap())
                    .collect();
            }
            (list, session.detail.clone(), session.selected.clone())
        }
    }

    /// Each command loads the projection once, and what it leaves on screen is
    /// what a refresh after it would show.
    async fn commands_load_once_and_leave_nothing_to_refresh(query: TaskQuery) {
        let day = |days: chrono::Days| Some(Some((Local::now().date_naive() + days).to_string()));
        let at = move |days| Some(Some(format!("{}T00:00:00Z", day(days).flatten().unwrap())));
        let (soon, later) = (chrono::Days::new(3), chrono::Days::new(9));
        type Make = Box<dyn Fn(&dyn Fn(&str) -> TaskId) -> Command>;
        let status = |title: &'static str, status| -> Make {
            Box::new(move |id| Command::SetStatus(id(title), status))
        };
        let bulk = |bulk: Bulk| -> Make {
            Box::new(move |id| Command::Bulk(vec![id("One"), id("Two")], bulk.clone()))
        };
        let commands: Vec<(&str, Make)> = vec![
            ("done", status("One", TaskStatus::Done)),
            ("done elsewhere", status("Two", TaskStatus::Done)),
            ("active", status("One", TaskStatus::Active)),
            ("active elsewhere", status("Two", TaskStatus::Active)),
            ("epic done", status("Epic", TaskStatus::Done)),
            ("bulk done", bulk(Bulk::Status(TaskStatus::Done))),
            ("bulk active", bulk(Bulk::Status(TaskStatus::Active))),
            ("bulk priority", bulk(Bulk::Priority(TaskPriority::High))),
            (
                "bulk dates",
                bulk(Bulk::Schedule {
                    available_at: at(soon),
                    due_on: day(later),
                }),
            ),
            ("bulk delete", bulk(Bulk::Deleted(true))),
            (
                "bulk delete one",
                Box::new(|id| Command::Bulk(vec![id("One")], Bulk::Deleted(true))),
            ),
            (
                "bulk epic",
                Box::new(|id| Command::Bulk(vec![id("One"), id("Two")], Bulk::Epic(id("Epic")))),
            ),
            (
                "bulk labels",
                bulk(Bulk::Labels {
                    selected: vec!["bug".to_string()],
                    partial: Vec::new(),
                }),
            ),
            (
                "delete",
                Box::new(|id| Command::SetDeleted(id("One"), true)),
            ),
            (
                "delete elsewhere",
                Box::new(|id| Command::SetDeleted(id("Two"), true)),
            ),
            (
                "dates",
                Box::new(move |id| Command::SetSchedule {
                    id: id("One"),
                    available_at: at(soon),
                    due_on: day(later),
                }),
            ),
            (
                "dates elsewhere",
                Box::new(move |id| Command::SetSchedule {
                    id: id("Two"),
                    available_at: at(soon),
                    due_on: day(later),
                }),
            ),
            (
                "title",
                Box::new(|id| Command::SetTitle(id("One"), "Renamed".to_string())),
            ),
            (
                "priority",
                Box::new(|id| Command::SetPriority(id("One"), TaskPriority::High)),
            ),
            (
                "labels",
                Box::new(|id| Command::SetLabels(id("One"), vec!["bug".to_string()])),
            ),
            (
                "note",
                Box::new(|id| Command::AddNote(id("One"), "Noted".to_string())),
            ),
            (
                "child",
                Box::new(|id| Command::AddChild(id("Epic"), id("One"))),
            ),
            (
                "new child",
                Box::new(|id| Command::CreateChild(id("Epic"), "Child".to_string())),
            ),
            (
                "blocker",
                Box::new(|id| Command::AddBlocker(id("One"), id("Two"))),
            ),
            ("keep", Box::new(|id| Command::Keep(id("One")))),
            (
                "create",
                Box::new(|_| Command::Create(Box::new(new_task("New", "")))),
            ),
            (
                "create repeating",
                Box::new(|_| Command::Create(Box::new(new_task("Daily", "every day")))),
            ),
            ("undo", Box::new(|_| Command::Undo)),
            ("due", Box::new(|_| Command::ShowDue)),
            (
                "columns",
                Box::new(|_| Command::ShowView(TaskQuery::Active)),
            ),
            ("order", Box::new(|_| Command::SetOrder(ViewOrder::Title))),
            ("reverse", Box::new(|_| Command::ReverseOrder)),
            (
                "recurring",
                Box::new(|_| Command::ShowRecurring(RecurrenceSeriesLifecycleFilter::All)),
            ),
        ];
        for (name, command) in &commands {
            let name = format!("{name} in {query:?}");
            let (_directory, mut actor, replies) = actor("One").await;
            for title in ["Two", "Three"] {
                actor.store.create_task(draft(title), None).await.unwrap();
            }
            let epic = TaskDraft {
                is_epic: true,
                ..draft("Epic")
            };
            actor.store.create_task(epic, None).await.unwrap();
            let ids: HashMap<String, TaskId> = (actor.store.tasks.iter())
                .map(|item| (item.task.title.clone(), item.task.id.clone()))
                .collect();
            actor.column_views = vec![TaskQuery::Active, TaskQuery::Open];
            actor.watch_outside_writes().await;
            let mut screen = Screen::new(&mut actor, replies).await;
            screen.session.switch_view(Command::ShowView(query));
            screen.settle(&mut actor).await;
            if screen.session.snapshot.row(&ids["One"]).is_some() {
                screen.session.select(ids["One"].clone());
            }
            screen.settle(&mut actor).await;

            let before = actor.store.loads;
            match command(&|title| ids[title].clone()) {
                Command::SetStatus(id, status) => screen.session.set_status(&id, status),
                command if command.is_navigation() => screen.session.switch_view(command),
                command => screen.session.write(command),
            }
            screen.settle(&mut actor).await;
            assert_eq!(actor.store.loads - before, 1, "{name}");
            assert!(!actor.store.outside_writes().await.unwrap(), "{name}");

            // A card dropped on Done shows there until the next poll, and so
            // does a finished task the view doesn't list.
            let leaves = [
                "done elsewhere in Open",
                "epic done in Open",
                "done in Epics",
                "done elsewhere in Epics",
            ];
            assert_eq!(actor.left_a_row(), leaves.contains(&&*name), "{name}");
            if actor.left_a_row() {
                actor.outside_change().await;
                screen.settle(&mut actor).await;
                assert!(!actor.left_a_row(), "{name}");
            }

            let shown = screen.shows();
            actor.outside_change().await;
            screen.settle(&mut actor).await;
            let refreshed = screen.shows();
            assert_eq!(shown.0, refreshed.0, "{name}: list");
            assert_eq!(shown.1, refreshed.1, "{name}: detail");
            assert_eq!(shown.2, refreshed.2, "{name}: selection");
        }
    }

    #[tokio::test]
    async fn commands_in_the_queue_need_one_load() {
        commands_load_once_and_leave_nothing_to_refresh(TaskQuery::Queue).await;
    }

    #[tokio::test]
    async fn commands_in_columns_need_one_load() {
        commands_load_once_and_leave_nothing_to_refresh(TaskQuery::Open).await;
    }

    #[tokio::test]
    async fn commands_in_a_status_view_need_one_load() {
        commands_load_once_and_leave_nothing_to_refresh(TaskQuery::Todo).await;
    }

    #[tokio::test]
    async fn commands_in_epics_need_one_load() {
        commands_load_once_and_leave_nothing_to_refresh(TaskQuery::Epics).await;
    }

    /// Adding several tasks loads once and still leaves one undo for each.
    #[tokio::test]
    async fn a_bulk_add_to_an_epic_undoes_one_task_at_a_time() {
        let (_directory, mut actor, mut replies) = actor("One").await;
        for title in ["Two", "Three"] {
            actor.store.create_task(draft(title), None).await.unwrap();
        }
        actor.store.create_task(draft("Plain"), None).await.unwrap();
        let ids = ["One", "Two", "Three"].map(|title| task_id(&actor, title));
        let epic = task_id(&actor, "Plain");
        let children = async |actor: &Actor| {
            let item = actor.store.load_task_item(&epic).await.unwrap().unwrap();
            (item.epic_children.len(), item.task.is_epic)
        };

        let before = actor.store.loads;
        let add = Command::Bulk(ids.to_vec(), Bulk::Epic(epic.clone()));
        run(&mut actor, add).await;
        assert_eq!(actor.store.loads - before, 1);
        assert_eq!(children(&actor).await, (3, true));
        for left in [(2, true), (1, true), (0, false)] {
            run(&mut actor, Command::Undo).await;
            assert_eq!(children(&actor).await, left);
        }
        bodies(&mut replies);
    }

    /// A row the view lost stays while it is selected, then goes.
    #[tokio::test]
    async fn an_open_row_that_left_the_view_goes_once_selection_moves_on() {
        let (_directory, mut actor, _replies) = actor("One").await;
        actor.store.create_task(draft("Two"), None).await.unwrap();
        let (one, two) = (task_id(&actor, "One"), task_id(&actor, "Two"));
        run(&mut actor, Command::ShowView(TaskQuery::Todo)).await;
        run(&mut actor, Command::LoadDetail(one.clone())).await;
        run(&mut actor, Command::SetStatus(one, TaskStatus::Active)).await;
        assert!(lists_title(&actor, "One"));
        assert!(!actor.left_a_row());

        run(&mut actor, Command::LoadDetail(two)).await;
        assert!(actor.left_a_row());
        actor.outside_change().await;
        assert!(!lists_title(&actor, "One"));
        assert!(!actor.left_a_row());
    }

    #[tokio::test]
    async fn a_task_that_leaves_the_view_is_still_named() {
        let (_directory, mut actor, mut replies) = actor("One").await;
        actor.store.create_task(draft("Two"), None).await.unwrap();
        actor.store.create_task(draft("Three"), None).await.unwrap();
        let [one, two, three] = ["One", "Two", "Three"].map(|title| task_id(&actor, title));
        run(&mut actor, Command::ShowView(TaskQuery::Todo)).await;
        run(&mut actor, Command::LoadDetail(one)).await;
        let schedule = Command::SetSchedule {
            id: two,
            available_at: Some(Some("2031-04-01T00:00:00Z".to_string())),
            due_on: None,
        };
        for command in [schedule, Command::SetStatus(three, TaskStatus::Active)] {
            bodies(&mut replies);
            run(&mut actor, command).await;
            let (toast, _) = last_toast(&bodies(&mut replies)).unwrap();
            assert!(toast.subject.is_some(), "{toast:?}");
        }
    }

    /// One failed refresh reports once, not at every poll.
    #[tokio::test]
    async fn a_failed_refresh_does_not_repeat_for_a_leftover_row() {
        let (_directory, mut actor, _replies) = actor("One").await;
        actor.store.create_task(draft("Two"), None).await.unwrap();
        let (one, two) = (task_id(&actor, "One"), task_id(&actor, "Two"));
        run(&mut actor, Command::ShowView(TaskQuery::Todo)).await;
        run(&mut actor, Command::LoadDetail(one.clone())).await;
        run(&mut actor, Command::SetStatus(one, TaskStatus::Active)).await;
        run(&mut actor, Command::LoadDetail(two)).await;
        assert!(actor.left_a_row());
        actor.store.fail_next_refresh();
        actor.outside_change().await;
        assert!(!actor.left_a_row());
    }

    /// Grouping rearranges the loaded rows, so a leftover one is still there.
    #[tokio::test]
    async fn regrouping_does_not_forget_a_leftover_row() {
        let (_directory, mut actor, _replies) = actor("One").await;
        actor.store.create_task(draft("Two"), None).await.unwrap();
        let (one, two) = (task_id(&actor, "One"), task_id(&actor, "Two"));
        run(&mut actor, Command::ShowView(TaskQuery::Todo)).await;
        run(&mut actor, Command::LoadDetail(one.clone())).await;
        run(&mut actor, Command::SetStatus(one, TaskStatus::Active)).await;
        let group = actor.arrange.group;
        run(&mut actor, Command::SetGroup(group)).await;
        run(&mut actor, Command::LoadDetail(two)).await;
        assert!(lists_title(&actor, "One") && actor.left_a_row());
    }

    /// A failed load after several writes says they stand, then tries again.
    #[tokio::test]
    async fn writes_stand_when_their_one_load_fails() {
        let (_directory, mut actor, mut replies) = actor("One").await;
        actor.watch_outside_writes().await;
        let id = task_id(&actor, "One");
        bodies(&mut replies);
        actor.store.fail_next_refresh();
        let command = Command::SetSchedule {
            id: id.clone(),
            available_at: Some(Some("2031-04-01T00:00:00Z".to_string())),
            due_on: Some(Some("2031-05-01".to_string())),
        };
        run(&mut actor, command).await;
        let seen = bodies(&mut replies);
        assert!(
            matches!(seen[..], [ReplyBody::SavedRefreshFailed(_)]),
            "{seen:?}"
        );
        assert!(actor.store.outside_writes().await.unwrap());
        let item = actor.store.load_task_item(&id).await.unwrap().unwrap();
        assert_eq!(item.task.due_on.as_deref(), Some("2031-05-01"));
        assert!(item.task.available_at.is_some());
    }

    /// A view whose load fails leaves the one before it.
    #[tokio::test]
    async fn a_view_that_does_not_load_changes_nothing() {
        let (_directory, mut actor, _replies) = actor("One").await;
        run(&mut actor, Command::ShowView(TaskQuery::Open)).await;
        run(&mut actor, Command::SetColumns(true)).await;
        let before = actor.store.view_state.clone();
        actor.store.fail_next_refresh();
        run(&mut actor, Command::ShowDue).await;
        assert_eq!(actor.store.view_state, before);
        actor.outside_change().await;
        assert!(lists_title(&actor, "One"));
    }

    /// A second connection to the actor's database, as another process has.
    async fn elsewhere(actor: &Actor) -> TuiStore {
        open_store(&actor.database, &AppConfig::default())
            .await
            .unwrap()
    }

    fn lists_title(actor: &Actor, title: &str) -> bool {
        let mut tasks = actor.store.tasks.iter();
        tasks.any(|item| item.task.title == title)
    }

    #[tokio::test]
    async fn only_writes_the_list_lacks_ask_for_a_refresh() {
        let (_directory, mut actor, _replies) = actor("Stored").await;
        let mut other = elsewhere(&actor).await;
        actor.watch_outside_writes().await;
        assert!(!actor.store.outside_writes().await.unwrap());

        let id = task_id(&actor, "Stored");
        run(&mut actor, Command::SetTitle(id.clone(), "Own".to_string())).await;
        assert!(!actor.store.outside_writes().await.unwrap());

        other.create_task(draft("Second"), None).await.unwrap();
        assert!(actor.store.outside_writes().await.unwrap());
        assert!(!actor.store.outside_writes().await.unwrap());

        // One landing before this app's own write is part of its refresh.
        other.create_task(draft("Third"), None).await.unwrap();
        run(&mut actor, Command::SetTitle(id, "Again".to_string())).await;
        assert!(lists_title(&actor, "Third"));
        assert!(!actor.store.outside_writes().await.unwrap());
    }

    /// A host in another process writes about itself all the time. Only what
    /// it writes that shows is worth a load.
    #[tokio::test]
    async fn another_hosts_bookkeeping_does_not_load_the_list() {
        let (_directory, mut actor, _replies) = actor("Stored").await;
        let mut other = elsewhere(&actor).await;
        let host = other.database();
        host.record_host_start(7, "daemon", "0.1.0", &["sync"], 1, None)
            .await
            .unwrap();
        host.record_daemon_sync_round(1, None).await.unwrap();
        host.record_background_sync(1).await.unwrap();
        actor.watch_outside_writes().await;
        actor.outside_change().await;

        let before = actor.store.loads;
        for at in 2..20 {
            host.record_host_heartbeat(7, at, None).await.unwrap();
            assert!(!actor.store.outside_writes().await.unwrap(), "{at}");
            host.record_daemon_sync_round(at, None).await.unwrap();
            host.record_background_sync(at).await.unwrap();
            assert!(!actor.store.outside_writes().await.unwrap(), "{at}");
        }
        assert_eq!(actor.store.loads, before);

        // This app's own write leaves the next heartbeat quiet too.
        let id = task_id(&actor, "Stored");
        run(&mut actor, Command::SetTitle(id, "Own".to_string())).await;
        host.record_host_heartbeat(7, 30, None).await.unwrap();
        assert!(!actor.store.outside_writes().await.unwrap());

        let error = Some(("network", "retry", 100));
        host.record_daemon_sync_round(31, error).await.unwrap();
        assert!(actor.store.outside_writes().await.unwrap());
        actor.outside_change().await;
        assert!(actor.store.sync_status.daemon_sync.error.is_some());
        host.record_daemon_sync_round(32, None).await.unwrap();
        assert!(actor.store.outside_writes().await.unwrap());
        actor.outside_change().await;
        assert_eq!(actor.store.sync_status.daemon_sync.error, None);

        let host = host.clone();
        host.record_host_heartbeat(7, 33, None).await.unwrap();
        other.create_task(draft("Second"), None).await.unwrap();
        host.record_host_heartbeat(7, 34, None).await.unwrap();
        assert!(actor.store.outside_writes().await.unwrap());
        actor.outside_change().await;
        assert!(lists_title(&actor, "Second"));
    }

    /// Every commit from another process ends up in the list, wherever it
    /// lands around this app's own writes and refreshes.
    #[tokio::test(flavor = "multi_thread")]
    async fn writes_landing_during_refreshes_are_not_missed() {
        const WRITES: usize = 40;
        let (_directory, mut actor, _replies) = actor("Stored").await;
        let mut other = elsewhere(&actor).await;
        let host = other.database();
        host.record_host_start(7, "daemon", "0.1.0", &[], 1, None)
            .await
            .unwrap();
        actor.watch_outside_writes().await;
        let id = task_id(&actor, "Stored");
        let runtime = tokio::runtime::Handle::current();
        let writer = std::thread::spawn(move || {
            runtime.block_on(async {
                for at in 0..WRITES {
                    let title = format!("Outside {at}");
                    let host = other.database().clone();
                    host.record_host_heartbeat(7, 2, None).await.unwrap();
                    other.create_task(draft(&title), None).await.unwrap();
                    host.record_host_heartbeat(7, 3, None).await.unwrap();
                }
            });
        });
        for at in 0.. {
            let done = writer.is_finished();
            if at % 3 == 0 {
                let command = Command::SetTitle(id.clone(), format!("Own {at}"));
                run(&mut actor, command).await;
            }
            if actor.store.outside_writes().await.unwrap() {
                actor.outside_change().await;
            } else if done {
                break;
            }
        }
        writer.join().unwrap();
        for at in 0..WRITES {
            assert!(lists_title(&actor, &format!("Outside {at}")), "{at}");
        }
    }

    #[tokio::test]
    async fn a_write_whose_refresh_failed_is_picked_up_again() {
        let (_directory, mut actor, _replies) = actor("Stored").await;
        actor.watch_outside_writes().await;
        let id = task_id(&actor, "Stored");
        actor.store.fail_next_refresh();
        run(&mut actor, Command::SetTitle(id, "Renamed".to_string())).await;
        assert!(!lists_title(&actor, "Renamed"));
        assert!(actor.store.outside_writes().await.unwrap());
    }

    async fn run(actor: &mut Actor, command: Command) {
        let id = actor.handled + 1;
        actor.handle(Request { id, command }).await;
    }

    #[tokio::test]
    async fn edits_to_the_config_file_apply_without_a_restart() {
        let (dir, mut actor, mut replies) = actor("Existing").await;
        let path = dir.path().join("config.yaml");
        actor.config_file = Some((path.clone(), modified(&path)));
        async fn has_agent(
            actor: &mut Actor,
            replies: &mut mpsc::UnboundedReceiver<Reply>,
        ) -> bool {
            run(actor, Command::LoadLauncher).await;
            bodies(replies)
                .into_iter()
                .find_map(|body| match body {
                    ReplyBody::Launcher(catalog) => Some(catalog.agent),
                    _ => None,
                })
                .expect("the launcher's catalog")
        }
        let write = |text: &str, at: u64| {
            std::fs::write(&path, text).unwrap();
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(at))
                .unwrap();
        };

        assert!(!has_agent(&mut actor, &mut replies).await);
        write("agent:\n  task_intake:\n    command: my-agent\n", 1_000);
        assert!(has_agent(&mut actor, &mut replies).await);
        write("agent: [", 2_000);
        assert!(
            has_agent(&mut actor, &mut replies).await,
            "a file that no longer reads keeps the config"
        );
        write("{}\n", 3_000);
        assert!(!has_agent(&mut actor, &mut replies).await);
    }

    #[tokio::test]
    async fn launcher_jobs_start_apart_from_the_store() {
        let (_dir, mut actor, mut replies) = actor("Existing").await;
        run(&mut actor, Command::LoadLauncher).await;
        let catalog = bodies(&mut replies)
            .into_iter()
            .find_map(|body| match body {
                ReplyBody::Launcher(catalog) => Some(catalog),
                _ => None,
            });
        let catalog = catalog.expect("the launcher's catalog");
        let place = catalog
            .place(&catalog.active)
            .expect("the active workspace");
        assert!(!place.projects.is_empty());

        let job = |id, mode| LaunchJob {
            id,
            mode,
            workspace: catalog.active.clone(),
            project: None,
            labels: Vec::new(),
            text: "Buy milk".to_string(),
            images: Vec::new(),
        };
        run(
            &mut actor,
            Command::Launch(Box::new(job(1, LaunchMode::Create))),
        )
        .await;
        assert!(matches!(
            bodies(&mut replies)[..],
            [ReplyBody::Launch(LaunchEvent::Refused(1, _))]
        ));

        let plain = LaunchMode::Plain(launch::PlainTask {
            title: "Buy milk".to_string(),
            description: String::new(),
            priority: TaskPriority::None,
        });
        run(&mut actor, Command::Launch(Box::new(job(2, plain)))).await;
        let mut events = Vec::new();
        while events.len() < 2 {
            let reply = tokio::time::timeout(Duration::from_secs(5), replies.recv())
                .await
                .expect("the job should finish")
                .unwrap();
            if let ReplyBody::Launch(event) = reply.body {
                events.push(event);
            }
        }
        assert_eq!(events[0], LaunchEvent::Accepted(2));
        let LaunchEvent::Created(created) = &events[1] else {
            panic!("expected a created task, got {:?}", events[1]);
        };
        assert!(created.plain);
        assert_eq!(created.title, "Buy milk");
        assert!(actor.undoable.is_empty(), "launcher tasks stay out of undo");
    }

    #[tokio::test]
    async fn cancelling_one_read_leaves_the_others_running() {
        use std::os::unix::fs::PermissionsExt as _;

        let (dir, mut actor, mut replies) = actor("Existing").await;
        let agent = dir.path().join("agent.sh");
        std::fs::write(
            &agent,
            "#!/bin/sh\ncat > /dev/null\nsleep 0.3\nprintf '{\"title\":\"Read\"}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
        actor.config.agent.task_intake.command = Some(agent.display().to_string());
        let workspace = actor.store.active_workspace.key.clone();
        let job = |id| LaunchJob {
            id,
            mode: LaunchMode::Fill,
            workspace: workspace.clone(),
            project: None,
            labels: Vec::new(),
            text: "read me".to_string(),
            images: Vec::new(),
        };
        run(&mut actor, Command::Launch(Box::new(job(1)))).await;
        run(&mut actor, Command::Launch(Box::new(job(2)))).await;
        run(&mut actor, Command::CancelLaunch(1)).await;
        let reply = tokio::time::timeout(Duration::from_secs(5), replies.recv())
            .await
            .expect("the read should finish")
            .unwrap();
        assert!(
            matches!(&reply.body, ReplyBody::Launch(LaunchEvent::Draft(2, _, task)) if task.title == "Read"),
            "{:?}",
            reply.body
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(
            bodies(&mut replies).is_empty(),
            "a cancelled read never replies"
        );
        assert!(!actor.fills.contains_key(&1));
    }

    #[tokio::test]
    async fn unreviewed_tasks_say_which_task_they_made_and_leave_the_selection() {
        let (_dir, mut actor, mut replies) = actor("Existing").await;
        let workspace = actor.store.active_workspace.key.clone();
        let create = |job, workspace: &str, title: &str| Command::CreateUnreviewed {
            kept: Box::new(crate::draft::Kept {
                job,
                workspace: workspace.to_string(),
                draft: crate::draft::Draft::default(),
                fallback: None,
            }),
            task: Box::new(NewTask {
                labels: vec!["bug".to_string()],
                ..NewTask::titled(title)
            }),
        };
        actor.fills.insert(7, workspace.clone());
        run(&mut actor, create(7, &workspace, "Background")).await;
        let bodies_seen = bodies(&mut replies);
        assert!(
            !bodies_seen
                .iter()
                .any(|body| matches!(body, ReplyBody::Created(_))),
            "{bodies_seen:?}"
        );
        let toast = saved_message(&bodies_seen).expect("a saved toast");
        let id = task_id(&actor, "Background");
        let reference = actor
            .store
            .tasks
            .iter()
            .find(|item| item.task.id == id)
            .unwrap()
            .display_ref
            .clone();
        assert_eq!(toast.title, "Task created");
        assert!(
            !toast.undo,
            "a task the agent made later is not the user's to undo"
        );
        assert!(actor.undoable.is_empty());
        assert_eq!(
            toast.detail.as_deref(),
            Some(format!("{reference} \u{b7} Background").as_str())
        );
        assert!(
            matches!(&toast.action, Some(ToastAction::Go(go)) if go.label == "View task" && go.command == Command::Goto(id.clone())),
            "{toast:?}"
        );

        // A job this database never started, or one read for another
        // workspace than the one it would save to, saves nothing.
        actor.fills.insert(9, "elsewhere".to_string());
        actor.fills.insert(10, workspace.clone());
        actor.fills.insert(11, "elsewhere".to_string());
        for command in [
            create(8, &workspace, "Unknown job"),
            create(9, "elsewhere", "Moved"),
            create(10, "elsewhere", "Moved"),
            create(11, &workspace, "Moved"),
        ] {
            run(&mut actor, command.clone()).await;
            let seen = bodies(&mut replies);
            assert!(
                seen.iter().any(
                    |body| matches!(body, ReplyBody::SaveFailed(failed, _) if *failed == command)
                ),
                "{seen:?}"
            );
        }
        actor.store.refresh(None).await.unwrap();
        assert!(
            actor
                .store
                .tasks
                .iter()
                .all(|item| !matches!(item.task.title.as_str(), "Unknown job" | "Moved"))
        );
    }

    #[tokio::test]
    async fn a_saved_config_edit_reaches_settings() {
        let (dir, mut actor, mut replies) = actor("Existing").await;
        let path = dir.path().join("config.yaml");
        std::fs::write(&path, "agent:\n  task_intake:\n    command: first\n").unwrap();
        actor.config_file = Some((path.clone(), None));
        actor.watch_config().await;
        let seen = bodies(&mut replies);
        assert!(
            matches!(&seen[..], [ReplyBody::Settings(data), ReplyBody::Launcher(catalog)]
                if data.agent.as_ref().is_some_and(|agent| agent.command == "first")
                    && catalog.agent),
            "{seen:?}"
        );

        actor.watch_config().await;
        assert!(
            bodies(&mut replies).is_empty(),
            "an unchanged file sends nothing"
        );
    }

    #[tokio::test]
    async fn edited_keys_reach_the_window_from_a_watch_or_a_request() {
        let (dir, mut actor, mut replies) = actor("Existing").await;
        let path = dir.path().join("config.yaml");
        // A path that was never read counts as changed.
        async fn keys(
            actor: &mut Actor,
            replies: &mut mpsc::UnboundedReceiver<Reply>,
        ) -> Vec<usize> {
            let bodies = bodies(replies).into_iter();
            let sent = bodies.filter_map(|body| match body {
                ReplyBody::Keys(keys) => Some(keys.entries.len() + keys.problems.len()),
                _ => None,
            });
            actor.config_file.as_mut().unwrap().1 = None;
            sent.collect()
        }
        actor.config_file = Some((path.clone(), None));
        std::fs::write(&path, "desktop:\n  keys:\n    g p: none\n    g j:\n").unwrap();
        actor.watch_config().await;
        assert_eq!(keys(&mut actor, &mut replies).await, [2]);

        std::fs::write(
            &path,
            "sync:\n  enabled: false\ndesktop:\n  keys:\n    g p: none\n    g j:\n",
        )
        .unwrap();
        actor.watch_config().await;
        assert!(
            keys(&mut actor, &mut replies).await.is_empty(),
            "an edit elsewhere says nothing about keys"
        );

        std::fs::write(&path, "{}\n").unwrap();
        run(&mut actor, Command::LoadLauncher).await;
        assert_eq!(keys(&mut actor, &mut replies).await, [0]);
    }

    #[tokio::test]
    async fn the_agent_test_saves_nothing() {
        use std::os::unix::fs::PermissionsExt as _;

        let (dir, mut actor, mut replies) = actor("Existing").await;
        run(&mut actor, Command::TestAgent).await;
        let seen = bodies(&mut replies);
        assert!(
            matches!(&seen[..], [ReplyBody::Settings(data), ReplyBody::AgentTest(Err(message))]
                if data.agent.is_none() && message == "No agent is set up."),
            "{seen:?}"
        );

        actor.config.agent.task_intake.command = Some("aven-no-such-agent".to_string());
        run(&mut actor, Command::TestAgent).await;
        let seen = bodies(&mut replies);
        assert!(
            matches!(&seen[..], [ReplyBody::Settings(_), ReplyBody::AgentTest(Err(message))]
                if message.contains("`aven-no-such-agent`: it isn\u{2019}t on PATH")),
            "{seen:?}"
        );

        let agent = dir.path().join("agent.sh");
        std::fs::write(
            &agent,
            "#!/bin/sh\ncat > /dev/null\nprintf '%s' '{\"title\":\"Pay rent\",\"priority\":\"high\"}'\n",
        )
        .unwrap();
        let mut permissions = std::fs::metadata(&agent).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&agent, permissions).unwrap();
        actor.config.agent.task_intake.command = Some(agent.display().to_string());
        actor.config.agent.task_intake.args = Vec::new();
        let tasks = actor.store.tasks.len();
        run(&mut actor, Command::TestAgent).await;
        let test = loop {
            let reply = tokio::time::timeout(Duration::from_secs(5), replies.recv())
                .await
                .expect("the test should finish")
                .unwrap();
            match reply.body {
                ReplyBody::Settings(_) => {}
                ReplyBody::AgentTest(Ok(test)) => break test,
                body => panic!("expected the agent's task, got {body:?}"),
            }
        };
        assert_eq!(test.task.title, "Pay rent");
        assert_eq!(test.task.priority, "high");
        actor.refresh().await.unwrap();
        assert_eq!(actor.store.tasks.len(), tasks);
    }

    fn task_id(actor: &Actor, title: &str) -> TaskId {
        let item = actor
            .store
            .tasks
            .iter()
            .find(|item| item.task.title == title);
        item.expect("a task with that title").task.id.clone()
    }

    fn lists(bodies: &[ReplyBody]) -> Vec<&Snapshot> {
        bodies
            .iter()
            .filter_map(|body| match body {
                ReplyBody::List(list) => Some(&**list),
                _ => None,
            })
            .collect()
    }

    fn detail_in(bodies: Vec<ReplyBody>) -> Box<Detail> {
        let details = bodies.into_iter().filter_map(|body| match body {
            ReplyBody::Detail(detail) => Some(detail),
            _ => None,
        });
        details.into_iter().next().expect("no detail")
    }

    fn last_toast(bodies: &[ReplyBody]) -> Option<(Toast, bool)> {
        bodies.iter().rev().find_map(|body| match body {
            ReplyBody::Saved(toast) => Some((toast.clone(), toast.undo)),
            _ => None,
        })
    }

    #[tokio::test]
    async fn views_filters_order_and_grouping_reach_the_list() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        actor
            .store
            .create_task(
                TaskDraft {
                    labels: vec!["bug".to_string()],
                    priority: "high".to_string(),
                    ..draft("Labelled")
                },
                None,
            )
            .await
            .unwrap();
        run(&mut actor, Command::ShowView(TaskQuery::Open)).await;
        let bodies_seen = bodies(&mut replies);
        let list = lists(&bodies_seen)[0];
        assert_eq!(list.view.query, TaskQuery::Open);
        assert_eq!(list.view.group, GroupBy::None);
        assert_eq!(list.view.order, ViewOrder::Created);
        assert!(list.view.descending);
        assert_eq!(list.ordered().count(), 2);
        assert_eq!(list.groups.len(), 1);
        assert_eq!(list.groups[0].name, "");

        run(&mut actor, Command::SetGroup(GroupBy::Status)).await;
        let bodies_seen = bodies(&mut replies);
        let list = lists(&bodies_seen).pop().unwrap();
        assert_eq!(list.view.group, GroupBy::Status);
        assert_eq!(list.view.order, ViewOrder::Created);
        assert!(list.view.descending);
        assert_eq!(list.groups[0].name, "Todo");

        run(&mut actor, Command::FilterLabel(Some("bug".to_string()))).await;
        let bodies_seen = bodies(&mut replies);
        let list = lists(&bodies_seen)[0];
        assert_eq!(list.view.label.as_deref(), Some("bug"));
        assert_eq!(list.ordered().count(), 1);

        run(&mut actor, Command::ClearFilters).await;
        run(&mut actor, Command::SetGroup(GroupBy::Priority)).await;
        let bodies_seen = bodies(&mut replies);
        let list = lists(&bodies_seen).pop().unwrap();
        let names: Vec<_> = list
            .groups
            .iter()
            .map(|group| group.name.as_str())
            .collect();
        assert_eq!(names, ["High", "None"]);

        run(&mut actor, Command::SetOrder(ViewOrder::Title)).await;
        let bodies_seen = bodies(&mut replies);
        let list = lists(&bodies_seen).pop().unwrap();
        assert_eq!(list.view.order, ViewOrder::Title);
        assert_eq!(list.view.group, GroupBy::Priority);

        run(&mut actor, Command::SetGroup(GroupBy::None)).await;
        let bodies_seen = bodies(&mut replies);
        let list = lists(&bodies_seen).pop().unwrap();
        assert_eq!(list.view.order, ViewOrder::Title);
        let titles: Vec<_> = list
            .ordered()
            .map(|row| list.tasks[row].title.as_str())
            .collect();
        assert_eq!(titles, ["Labelled", "Stored"]);
    }

    #[tokio::test]
    async fn open_starts_flat_and_newest_first_across_statuses() {
        let (_directory, mut actor, mut replies) = actor("Older active").await;
        let older_id = task_id(&actor, "Older active");
        let older_index = actor
            .store
            .tasks
            .iter()
            .position(|item| item.task.id == older_id);
        actor
            .store
            .update_status(older_index, "active")
            .await
            .unwrap();
        let (_, selected) = actor
            .store
            .create_task(
                TaskDraft {
                    status: Some("inbox".to_string()),
                    ..draft("Newer inbox")
                },
                None,
            )
            .await
            .unwrap();
        let newer_id = actor.store.tasks[selected.unwrap()].task.id.clone();
        let mut conn = aven_core::test_support::acquire(&actor.store.database())
            .await
            .unwrap();
        sqlx::query("UPDATE tasks SET created_at = '2026-12-01T09:00:00Z' WHERE id = ?")
            .bind(&older_id)
            .execute(&mut *conn)
            .await
            .unwrap();
        sqlx::query("UPDATE tasks SET created_at = '2026-12-02T09:00:00Z' WHERE id = ?")
            .bind(&newer_id)
            .execute(&mut *conn)
            .await
            .unwrap();
        drop(conn);

        run(&mut actor, Command::ShowView(TaskQuery::Open)).await;
        let seen = bodies(&mut replies);
        let list = lists(&seen).pop().unwrap();
        assert_eq!(list.view.group, GroupBy::None);
        assert_eq!(list.view.order, ViewOrder::Created);
        assert!(list.view.descending);
        assert_eq!(list.groups.len(), 1);
        assert_eq!(list.groups[0].name, "");
        let titles: Vec<_> = list
            .ordered()
            .map(|row| list.tasks[row].title.as_str())
            .collect();
        assert_eq!(titles, ["Newer inbox", "Older active"]);
    }

    #[tokio::test]
    async fn the_due_view_lists_tasks_due_today_with_overdue_ones() {
        let (_directory, mut actor, mut replies) = actor("Not due").await;
        let today = chrono::Local::now().date_naive();
        for (title, due_on) in [("Due today", today), ("Overdue", today.pred_opt().unwrap())] {
            actor
                .store
                .create_task(
                    TaskDraft {
                        due_on: Some(due_on.to_string()),
                        ..draft(title)
                    },
                    None,
                )
                .await
                .unwrap();
        }
        let titles = |list: &Snapshot| {
            let mut titles: Vec<_> = list
                .ordered()
                .map(|row| list.tasks[row].title.clone())
                .collect();
            titles.sort_unstable();
            titles
        };

        run(&mut actor, Command::ShowDue).await;
        let bodies_seen = bodies(&mut replies);
        let list = lists(&bodies_seen).pop().unwrap();
        assert_eq!(list.view.query, TaskQuery::Overdue);
        assert!(list.view.due_today);
        assert_eq!(titles(list), ["Due today", "Overdue"]);

        run(&mut actor, Command::ShowView(TaskQuery::Overdue)).await;
        let bodies_seen = bodies(&mut replies);
        let list = lists(&bodies_seen).pop().unwrap();
        assert!(!list.view.due_today);
        assert_eq!(titles(list), ["Overdue"]);
    }

    #[tokio::test]
    async fn columns_stay_with_their_view_and_list_every_lane() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        run(&mut actor, Command::ShowView(TaskQuery::Open)).await;
        run(&mut actor, Command::SetColumns(true)).await;
        let bodies_seen = bodies(&mut replies);
        let list = lists(&bodies_seen).pop().unwrap();
        assert!(list.view.columns);
        let lanes: Vec<_> = list
            .groups
            .iter()
            .map(|group| group.name.as_str())
            .collect();
        assert_eq!(lanes, ["Inbox", "Backlog", "Todo", "Active", "Done"]);

        run(&mut actor, Command::ShowView(TaskQuery::Queue)).await;
        assert_eq!(actor.store.view_state.layout, TaskLayout::List);
        run(&mut actor, Command::ShowView(TaskQuery::Open)).await;
        assert_eq!(actor.store.view_state.layout, TaskLayout::Columns);
        bodies(&mut replies);
    }

    #[tokio::test]
    async fn ordering_the_queue_moves_to_open() {
        let (_directory, mut actor, _replies) = actor("Stored").await;
        run(&mut actor, Command::ShowView(TaskQuery::Queue)).await;

        run(&mut actor, Command::SetOrder(ViewOrder::Title)).await;

        assert_eq!(actor.store.view_state.query, TaskQuery::Open);
        assert_eq!(actor.store.view_state.order, TaskOrder::Title);
    }

    #[tokio::test]
    async fn a_new_order_starts_from_its_own_direction() {
        let (_directory, mut actor, _replies) = actor("Stored").await;
        run(&mut actor, Command::ShowView(TaskQuery::Open)).await;

        run(&mut actor, Command::SetOrder(ViewOrder::Updated)).await;
        run(&mut actor, Command::SetOrder(ViewOrder::Title)).await;
        assert_eq!(actor.store.sort_direction_label(), "asc");

        run(&mut actor, Command::ReverseOrder).await;
        let view = view_info(&actor.store, &actor.arrange);
        assert_eq!(view.order, ViewOrder::Title);
        assert!(view.descending);
    }

    #[tokio::test]
    async fn the_metadata_filter_keeps_rows_with_or_without_the_field() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        let tagged = TaskDraft {
            metadata: metadata_inputs(&[("owner".to_string(), "Ada".to_string())]),
            ..draft("Tagged")
        };
        actor.store.create_task(tagged, None).await.unwrap();
        let id = task_id(&actor, "Tagged");
        let stored = task_id(&actor, "Stored");
        let command = Command::SetMetadata(stored, "owner".to_string(), Some("Bo".to_string()));
        run(&mut actor, command).await;
        let command = Command::SetMetadata(id.clone(), "owner".to_string(), None);
        run(&mut actor, command).await;
        let filter = MetaFilter {
            key: "owner".to_string(),
            present: true,
        };
        run(&mut actor, Command::FilterMetadata(Some(filter))).await;
        let bodies_seen = bodies(&mut replies);
        let list = lists(&bodies_seen).pop().unwrap();
        let rows: Vec<_> = list
            .ordered()
            .map(|row| list.tasks[row].id.clone())
            .collect();
        assert_eq!(rows, [task_id(&actor, "Stored")]);
        assert!(!rows.contains(&id));
        assert_eq!(list.fields, ["owner"]);
    }

    #[tokio::test]
    async fn switching_workspace_shows_its_tasks_and_drops_the_filters() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        actor
            .store
            .create_workspace("Other".to_string())
            .await
            .unwrap();
        let other = actor
            .store
            .workspaces
            .iter()
            .find(|space| space.name == "Other");
        let key = other.unwrap().key.clone();
        let filter = Command::FilterPriority(Some(TaskPriority::High));
        run(&mut actor, filter).await;
        run(&mut actor, Command::SetGroup(GroupBy::Status)).await;
        run(&mut actor, Command::SwitchWorkspace(key)).await;
        let seen = bodies(&mut replies);
        let list = lists(&seen).pop().unwrap();
        assert_eq!(list.workspace, "Other");
        assert!(list.tasks.is_empty());
        assert_eq!(list.view.priority, None);
        assert_eq!(list.view.group, GroupBy::None);
        assert!(list.view.descending);
    }

    #[tokio::test]
    async fn delete_shows_a_toast_undo_brings_it_back_and_a_filter_finds_it() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        let id = task_id(&actor, "Stored");
        run(&mut actor, Command::SetDeleted(id.clone(), true)).await;
        let seen = bodies(&mut replies);
        let (toast, undo) = last_toast(&seen).unwrap();
        assert_eq!(toast.title, "Deleted");
        assert!(toast.subject.is_some());
        assert!(undo);
        assert!(actor.store.tasks.is_empty());

        run(&mut actor, Command::FilterDeleted(DeletedFilter::Show)).await;
        let seen = bodies(&mut replies);
        let list = lists(&seen).pop().unwrap();
        assert!(list.tasks[0].deleted);

        run(&mut actor, Command::Undo).await;
        let seen = bodies(&mut replies);
        let (toast, undo) = last_toast(&seen).unwrap();
        assert_eq!(toast.title, "Undone");
        assert_eq!(toast.detail.as_deref(), Some("Deleted"));
        assert!(toast.subject.is_some());
        assert!(!undo);
        let list = lists(&seen).pop().unwrap();
        assert!(!list.tasks[0].deleted);
    }

    #[tokio::test]
    async fn an_empty_undo_history_says_so() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        run(&mut actor, Command::Undo).await;
        run(&mut actor, Command::Undo).await;
        let seen = bodies(&mut replies);
        let (toast, undo) = last_toast(&seen).unwrap();
        assert_eq!(toast.title, "Nothing to undo");
        assert!(!undo);
    }

    #[tokio::test]
    async fn search_finds_and_a_second_query_can_include_deleted_rows() {
        let (_directory, mut actor, mut replies) = actor("Needle one").await;
        actor.store.create_task(draft("Other"), None).await.unwrap();
        let needle = task_id(&actor, "Needle one");
        let input = SearchInput {
            text: "needle".to_string(),
            project: None,
            deleted: false,
        };
        run(&mut actor, Command::Search(input.clone())).await;
        let seen = bodies(&mut replies);
        let list = lists(&seen).pop().unwrap();
        assert_eq!(list.view.search.as_deref(), Some("needle"));
        assert_eq!(list.tasks.len(), 1);

        run(&mut actor, Command::SetDeleted(needle, true)).await;
        run(&mut actor, Command::Search(input.clone())).await;
        let seen = bodies(&mut replies);
        assert!(lists(&seen).pop().unwrap().tasks.is_empty());

        let deleted = SearchInput {
            deleted: true,
            ..input
        };
        run(&mut actor, Command::Search(deleted)).await;
        let seen = bodies(&mut replies);
        assert_eq!(lists(&seen).pop().unwrap().tasks.len(), 1);
    }

    #[tokio::test]
    async fn goto_widens_the_view_until_the_task_shows() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        let id = task_id(&actor, "Stored");
        run(&mut actor, Command::SetStatus(id.clone(), TaskStatus::Done)).await;
        run(&mut actor, Command::ShowView(TaskQuery::Inbox)).await;
        assert!(actor.store.tasks.is_empty());
        bodies(&mut replies);

        run(&mut actor, Command::Goto(id.clone())).await;
        assert!(actor.listed(&id));
        assert_eq!(actor.store.view_state.query, TaskQuery::Done);
        let seen = bodies(&mut replies);
        assert!(seen.iter().any(|body| matches!(body, ReplyBody::Select(_))));
    }

    #[tokio::test]
    async fn goto_from_recent_actions_leaves_for_a_task_view() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        let id = task_id(&actor, "Stored");
        run(&mut actor, Command::ShowView(TaskQuery::RecentActions)).await;
        bodies(&mut replies);

        run(&mut actor, Command::Goto(id.clone())).await;
        assert_ne!(actor.store.view_state.query, TaskQuery::RecentActions);
        assert!(actor.listed(&id));
    }

    #[tokio::test]
    async fn schedule_project_labels_links_and_notes_write_through_core() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        actor
            .store
            .create_task(draft("Blocker"), None)
            .await
            .unwrap();
        let id = task_id(&actor, "Stored");
        let blocker = task_id(&actor, "Blocker");
        run(
            &mut actor,
            Command::SetSchedule {
                id: id.clone(),
                available_at: None,
                due_on: Some(Some("2031-05-01".to_string())),
            },
        )
        .await;
        run(
            &mut actor,
            Command::SetLabels(id.clone(), vec!["bug".to_string()]),
        )
        .await;
        run(&mut actor, Command::AddBlocker(id.clone(), blocker.clone())).await;
        run(&mut actor, Command::AddRelated(id.clone(), blocker.clone())).await;
        run(
            &mut actor,
            Command::AddNote(id.clone(), "Noted".to_string()),
        )
        .await;
        run(
            &mut actor,
            Command::SetDescription(id.clone(), "Body".to_string()),
        )
        .await;
        bodies(&mut replies);

        run(&mut actor, Command::LoadDetail(id.clone())).await;
        let seen = bodies(&mut replies);
        let detail = detail_in(seen);
        assert_eq!(detail.due_on.as_deref(), Some("2031-05-01"));
        assert_eq!(detail.row.labels, ["bug"]);
        assert_eq!(detail.blocked_by[0].id, blocker);
        assert_eq!(detail.related[0].id, blocker);
        assert_eq!(detail.description, "Body");
        let note = detail.notes[0].id.clone();

        run(
            &mut actor,
            Command::RemoveBlocker(id.clone(), blocker.clone()),
        )
        .await;
        run(
            &mut actor,
            Command::RemoveRelated(id.clone(), blocker.clone()),
        )
        .await;
        run(&mut actor, Command::DeleteNote(id.clone(), note)).await;
        bodies(&mut replies);
        run(&mut actor, Command::LoadDetail(id)).await;
        let seen = bodies(&mut replies);
        let detail = detail_in(seen);
        assert!(detail.blocked_by.is_empty() && detail.related.is_empty());
        assert!(detail.notes.is_empty());
    }

    fn png() -> Vec<u8> {
        let mut bytes = Vec::new();
        let picture = image::RgbImage::new(4, 4);
        picture
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }

    #[tokio::test]
    async fn an_image_lands_with_a_preview_and_changing_its_alt_keeps_the_picture() {
        let (_directory, mut actor, mut replies) = actor("Stored").await;
        let id = task_id(&actor, "Stored");
        let pending = PendingImage {
            name: "chart.png".to_string(),
            bytes: Arc::new(png()),
            pasted: false,
        };
        run(&mut actor, Command::AddImage(id.clone(), pending)).await;
        bodies(&mut replies);
        run(&mut actor, Command::LoadDetail(id.clone())).await;
        let seen = bodies(&mut replies);
        let detail = detail_in(seen);
        assert_eq!(detail.images[0].name, "chart.png");
        assert!(detail.images[0].preview.as_ref().unwrap().exists());
        let image = detail.images[0].id.clone();

        let command = Command::SetImageAlt(id.clone(), image, "A chart".to_string());
        run(&mut actor, command).await;
        bodies(&mut replies);
        run(&mut actor, Command::LoadDetail(id)).await;
        let seen = bodies(&mut replies);
        let detail = detail_in(seen);
        assert_eq!(detail.images.len(), 1);
        assert_eq!(detail.images[0].alt, "A chart");
    }

    /// A PNG the optimizer makes smaller.
    fn wasteful_png() -> Arc<Vec<u8>> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(64, 64, image::Rgba([255; 4]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        Arc::new(bytes.into_inner())
    }

    async fn only_attachment(actor: &Actor, id: &TaskId) -> aven_core::query::AttachmentMetadata {
        let item = actor.store.load_task_item(id).await.unwrap().unwrap();
        assert_eq!(item.attachments.len(), 1);
        item.attachments[0].clone()
    }

    /// Whether an attached, a composed and a launched image are each stored
    /// smaller than they came.
    async fn optimizes(
        actor: &mut Actor,
        replies: &mut mpsc::UnboundedReceiver<Reply>,
        pasted: bool,
    ) -> [bool; 3] {
        let bytes = wasteful_png();
        let image = PendingImage {
            name: "shot.png".to_string(),
            bytes: bytes.clone(),
            pasted,
        };
        let mut tasks = Vec::new();
        for images in [Vec::new(), vec![image.clone()]] {
            let task = NewTask {
                images,
                ..NewTask::titled("Pictured")
            };
            run(actor, Command::Create(Box::new(task))).await;
            let created = bodies(replies).into_iter().find_map(|body| match body {
                ReplyBody::Created(id) => Some(id),
                _ => None,
            });
            tasks.push(created.expect("a created task"));
        }
        run(actor, Command::AddImage(tasks[0].clone(), image.clone())).await;

        let job = LaunchJob {
            id: 1,
            mode: LaunchMode::Plain(launch::PlainTask {
                title: "Launched".to_string(),
                description: String::new(),
                priority: TaskPriority::None,
            }),
            workspace: actor.store.active_workspace.key.clone(),
            project: None,
            labels: Vec::new(),
            text: "Launched".to_string(),
            images: vec![image],
        };
        run(actor, Command::Launch(Box::new(job))).await;
        tasks.push(
            reply_matching(replies, |body| match body {
                ReplyBody::Launch(LaunchEvent::Created(created)) => Some(created.task),
                _ => None,
            })
            .await,
        );

        let mut smaller = [false; 3];
        for (smaller, id) in smaller.iter_mut().zip(&tasks) {
            let stored = only_attachment(actor, id).await.byte_size;
            *smaller = stored < bytes.len() as i64;
        }
        smaller
    }

    #[tokio::test]
    async fn every_image_path_follows_the_optimization_setting_as_it_changes() {
        let (dir, mut actor, mut replies) = actor("Existing").await;
        assert_eq!(
            optimizes(&mut actor, &mut replies, true).await,
            [false; 3],
            "images are stored as they come by default"
        );

        let path = dir.path().join("config.yaml");
        actor.config_file = Some((path.clone(), None));
        for (at, setting, pasted, file) in [
            (1_000, "paste", true, false),
            (2_000, "on", true, true),
            (3_000, "off", false, false),
        ] {
            std::fs::write(&path, format!("local:\n  image_optimization: {setting}\n")).unwrap();
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(at))
                .unwrap();
            for (from_paste, expected) in [(true, pasted), (false, file)] {
                assert_eq!(
                    optimizes(&mut actor, &mut replies, from_paste).await,
                    [expected; 3],
                    "{setting}, pasted: {from_paste}"
                );
            }
        }
    }

    #[tokio::test]
    async fn changing_alt_text_keeps_the_stored_bytes() {
        use aven_host::config::ImageOptimizationConfig;

        let (_directory, mut actor, _replies) = actor("Stored").await;
        let id = task_id(&actor, "Stored");
        let image = PendingImage {
            name: "shot.png".to_string(),
            bytes: wasteful_png(),
            pasted: true,
        };
        run(&mut actor, Command::AddImage(id.clone(), image)).await;
        let before = only_attachment(&actor, &id).await;

        actor.config.local.image_optimization = ImageOptimizationConfig::On;
        let command =
            Command::SetImageAlt(id.clone(), before.attachment_id, "A window".to_string());
        run(&mut actor, command).await;
        let after = only_attachment(&actor, &id).await;
        assert_eq!(after.alt_text.as_deref(), Some("A window"));
        assert_eq!(after.sha256, before.sha256);
    }

    #[tokio::test]
    async fn an_attached_image_and_its_edited_alt_text_reach_another_device() {
        use aven_core::test_support::encrypted_sync::EncryptedSyncServer;
        let (directory, mut actor, mut replies) = actor("Stored").await;
        let id = task_id(&actor, "Stored");
        let database = actor.store.database();
        let blob_dir = actor.blob_dir().unwrap();
        let server = EncryptedSyncServer::new().await;
        let pending = PendingImage {
            name: "chart.png".to_string(),
            bytes: Arc::new(png()),
            pasted: false,
        };
        run(&mut actor, Command::AddImage(id.clone(), pending)).await;
        server.sync_images(&database, &blob_dir).await.unwrap();

        bodies(&mut replies);
        run(&mut actor, Command::LoadDetail(id.clone())).await;
        let image = detail_in(bodies(&mut replies)).images[0].id.clone();
        let command = Command::SetImageAlt(id.clone(), image, "A chart".to_string());
        run(&mut actor, command).await;
        server.sync_images(&database, &blob_dir).await.unwrap();

        let other = aven_core::db::Database::open(&directory.path().join("other.sqlite"))
            .await
            .unwrap();
        server.sync(&other).await.unwrap();
        let workspace = other.list_workspaces().await.unwrap().remove(0);
        let images = other
            .attachment_read_items_by_task(directory.path(), &workspace.id, &id, false)
            .await
            .unwrap();
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].attachment.alt_text.as_deref(), Some("A chart"));
    }

    #[tokio::test]
    async fn a_created_task_keeps_its_pasted_images() {
        let (_directory, mut actor, mut replies) = actor("Other").await;
        let mut task = NewTask::titled("Broken layout");
        task.images = vec![PendingImage {
            name: "pasted.png".to_string(),
            bytes: Arc::new(png()),
            pasted: true,
        }];
        run(&mut actor, Command::Create(Box::new(task))).await;
        bodies(&mut replies);
        let id = task_id(&actor, "Broken layout");
        run(&mut actor, Command::LoadDetail(id)).await;
        let detail = detail_in(bodies(&mut replies));
        assert_eq!(detail.images.len(), 1);
        assert_eq!(detail.images[0].name, "pasted.png");
        assert!(detail.images[0].preview.as_ref().unwrap().exists());
    }
}
