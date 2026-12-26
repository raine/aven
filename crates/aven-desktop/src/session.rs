//! The app's state above the store: selection, drafts, request identity, messages
//! and motion bookkeeping. It has no GPUI types, so behaviour tests need no window.
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use aven_core::choices::{TaskPriority, TaskStatus};
use aven_core::ids::TaskId;
use aven_core::recurrence::RecurrenceSeriesId;
use aven_core::sync::client::engine::Stage;
use aven_host::config::KeysConfig;
use aven_host::store::TaskQuery;
use chrono::Local;
use tokio::sync::mpsc::UnboundedSender;

use crate::actions::VIEWS;
use crate::adapter::{
    AgentTest, Bulk, CatalogTask, Command, DatabaseError, Detail, Group, KnownDatabase, LedgerLine,
    LedgerRun, NewTask, Reply, ReplyBody, Request, ReviewCard, SavedView, SearchInput,
    SearchResults, SeriesDetail, SettingsData, Snapshot, SyncHealth, SyncPhase, TaskRow,
    capitalised, done_group, failed, first_project_name,
};
use crate::draft::Kept;
use crate::launch::{Catalog, LaunchEvent, LaunchJob};
use crate::sync_ops::{
    DeviceList, Finished, Secret, SetupFacts, SyncEvent, SyncKind, SyncOp, SyncRequest,
};
use crate::toast::{Pause, Subject, Toasts};
pub use crate::toast::{Toast, ToastAction, Tone};

pub const POP_DURATION: Duration = Duration::from_millis(320);
pub const SETTLE_DURATION: Duration = Duration::from_millis(620);
pub const PRIORITY_DURATION: Duration = Duration::from_millis(200);
pub const RING_DURATION: Duration = Duration::from_millis(700);
pub const ALL_CLEAR_DURATION: Duration = Duration::from_millis(1000);
pub const PULSE_DURATION: Duration = Duration::from_millis(1100);
const REVIEW_REPEAT_WINDOW: Duration = Duration::from_millis(500);

/// Motions keyed on wall time. Each expires on its own, so a row scrolled back
/// into view does not replay it, and a refresh never starts one.
#[derive(Debug, Default)]
pub struct Motion {
    reduced: bool,
    runs: usize,
    completed: HashMap<TaskId, (TaskStatus, usize, Instant)>,
    repriced: HashMap<TaskId, (TaskPriority, usize, Instant)>,
    /// Epics whose ring sweeps on from an earlier count.
    rings: HashMap<TaskId, (usize, usize, Instant)>,
    all_clear: Option<(usize, Instant)>,
    /// Changes a background round brought in.
    pulse: Option<(usize, usize, Instant)>,
}

impl Motion {
    pub fn set_reduced(&mut self, reduced: bool) {
        self.reduced = reduced;
    }

    pub fn reduced(&self) -> bool {
        self.reduced
    }

    /// Numbers an animation, so each one starts over.
    pub fn next_run(&mut self) -> usize {
        self.runs += 1;
        self.runs
    }

    fn status_changed(&mut self, id: &TaskId, previous: TaskStatus, status: TaskStatus) {
        self.completed
            .retain(|_, (_, _, at)| at.elapsed() < SETTLE_DURATION);
        if status == TaskStatus::Done && previous != TaskStatus::Done && !self.reduced {
            let run = self.next_run();
            self.completed
                .insert(id.clone(), (previous, run, Instant::now()));
        } else {
            self.completed.remove(id);
        }
    }

    fn priority_changed(&mut self, id: &TaskId, previous: TaskPriority, priority: TaskPriority) {
        self.repriced
            .retain(|_, (_, _, at)| at.elapsed() < PRIORITY_DURATION);
        if previous != priority && !self.reduced {
            let run = self.next_run();
            self.repriced
                .insert(id.clone(), (previous, run, Instant::now()));
        }
    }

    fn ring_changed(&mut self, id: &TaskId, from: usize) {
        if !self.reduced {
            let run = self.next_run();
            self.rings.insert(id.clone(), (from, run, Instant::now()));
        }
    }

    /// Whether a ring or All clear needs frames until it ends.
    pub fn ringing(&self) -> bool {
        self.all_clear().is_some()
            || (self.rings.values()).any(|(_, _, at)| at.elapsed() < RING_DURATION)
    }

    /// The count a live ring started from, and its animation.
    pub fn ring(&self, id: &TaskId) -> Option<(usize, usize)> {
        let (from, run, at) = self.rings.get(id)?;
        (at.elapsed() < RING_DURATION).then_some((*from, *run))
    }

    fn cleared(&mut self) {
        if !self.reduced {
            self.all_clear = Some((self.next_run(), Instant::now()));
        }
    }

    pub fn all_clear(&self) -> Option<usize> {
        let (run, at) = self.all_clear?;
        (at.elapsed() < ALL_CLEAR_DURATION).then_some(run)
    }

    pub fn arrived(&mut self, changes: usize) {
        if !self.reduced {
            self.pulse = Some((changes, self.next_run(), Instant::now()));
        }
    }

    /// The changes a live Sync pulse announces, and its animation.
    pub fn pulse(&self) -> Option<(usize, usize)> {
        let (changes, run, at) = self.pulse?;
        (at.elapsed() < PULSE_DURATION).then_some((changes, run))
    }

    /// What a just-completed task was, and its run.
    pub fn completion(&self, id: &TaskId) -> Option<(TaskStatus, usize)> {
        let (previous, run, at) = self.completed.get(id)?;
        (at.elapsed() < SETTLE_DURATION).then_some((*previous, *run))
    }

    pub fn priority_change(&self, id: &TaskId) -> Option<(TaskPriority, usize)> {
        let (previous, run, at) = self.repriced.get(id)?;
        (at.elapsed() < PRIORITY_DURATION).then_some((*previous, *run))
    }
}

/// What the store's undo would put back, if the last write was this one.
#[derive(Debug, Clone)]
enum LocalChange {
    Status(TaskId, TaskStatus),
    Priority(TaskId, TaskPriority),
}

/// What a reply changed, for the view.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Applied {
    pub list: bool,
    pub selection: bool,
    /// A failed note went back into the selected task's draft.
    pub draft: bool,
    /// A task that could not be created.
    pub composer_draft: Option<Box<NewTask>>,
    /// An unreviewed task that could not be created: its job, workspace key,
    /// task and why.
    pub unreviewed_failed: Option<(Box<Kept>, String)>,
    /// What the launcher offers, freshly read.
    pub launcher: Option<Box<Catalog>>,
    /// News of a launcher or Add Task agent job.
    pub launch: Option<LaunchEvent>,
    /// Text for the clipboard, with what to call it.
    pub copy: Option<String>,
    /// The task whose local write produced this list, so the list may animate.
    pub moved: Option<TaskId>,
    /// A series whose replacement exists, to ask about stopping.
    pub stop: Option<RecurrenceSeriesId>,
    /// Rows a local write took off the list.
    pub left: Vec<TaskRow>,
    /// A database opened, with the one left behind.
    pub opened: Option<(KnownDatabase, Option<KnownDatabase>)>,
    /// The config's keys, which changed.
    pub keys: Option<KeysConfig>,
    /// The store has finished what a quit waits for.
    pub stopped: bool,
}

/// A change a review made, with the card it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReviewChange {
    Store(usize),
    Keep(usize),
}

/// A walk through tasks that need a decision, one card at a time.
#[derive(Debug)]
pub struct Review {
    pub cards: Vec<ReviewCard>,
    /// The card on screen. Past the last one, the review shows its summary.
    pub at: usize,
    /// How many tasks wait beyond this page.
    pub more: usize,
    pub decided: BTreeSet<TaskId>,
    /// Tasks every page so far showed, which the next page leaves out.
    seen: Vec<TaskId>,
    changes: Vec<ReviewChange>,
    last_key: Option<(char, Instant)>,
    /// Marks to hand back, since a review only writes to its card.
    marks: BTreeSet<TaskId>,
    /// The cards passed and decided across the review.
    total_decided: usize,
}

impl Review {
    pub fn card(&self) -> Option<&ReviewCard> {
        self.cards.get(self.at)
    }

    /// A key held down repeats faster than anyone reads the next card.
    fn repeated(&mut self, key: char) -> bool {
        let now = Instant::now();
        let repeat = self
            .last_key
            .is_some_and(|(last, at)| last == key && now - at < REVIEW_REPEAT_WINDOW);
        self.last_key = Some((key, now));
        repeat
    }

    /// Moves on to the next undecided card, or to the summary.
    fn advance(&mut self) {
        let next =
            (self.at + 1..self.cards.len()).find(|at| !self.decided.contains(&self.cards[*at].id));
        self.at = next.unwrap_or(self.cards.len());
    }
}

fn join_drafts(first: &str, second: &str) -> String {
    match (first.is_empty(), second.is_empty()) {
        (_, true) => first.to_string(),
        (true, _) => second.to_string(),
        _ => format!("{first}\n\n{second}"),
    }
}

pub struct Session {
    pub snapshot: Snapshot,
    pub selected: Option<TaskId>,
    /// A task opened from another one, with the tasks it was reached through.
    pub peek: Option<TaskId>,
    pub trail: Vec<Trail>,
    /// The target fills the window.
    pub expanded: bool,
    pub detail: Option<Detail>,
    pub catalog: Vec<CatalogTask>,
    catalog_request: u64,
    undoable: Vec<LocalChange>,
    pub search: SearchResults,
    pub search_recent: Vec<String>,
    pub note_drafts: HashMap<TaskId, String>,
    pub toasts: Toasts,
    pub sync: Option<SyncHealth>,
    /// When this app last finished a round. Desktop-local, never the daemon's.
    pub synced_at: Option<i64>,
    pub sync_run: Option<SyncRun>,
    pub sync_page: SyncPage,
    /// The Sync dialog is on screen, so a result lands there, not in a toast.
    pub sync_open: bool,
    pub devices: Option<Result<DeviceList, String>>,
    pub invitation: Option<OpenInvitation>,
    pub settings: Option<SettingsTab>,
    pub settings_data: SettingsData,
    /// Whether macOS lets Aven show notifications, as last read.
    pub notifications: crate::notifications::Permission,
    /// The settings' agent test, from when it starts.
    pub agent_test: Option<AgentTestState>,
    /// The open database's path.
    pub database: PathBuf,
    pub database_error: Option<DatabaseError>,
    pub motion: Motion,
    /// Tasks every write goes to, instead of the selected one.
    pub marks: BTreeSet<TaskId>,
    /// The series selected in the Recurring view.
    pub series: Option<RecurrenceSeriesId>,
    /// The ledger row selected in Recent actions, by its newest change.
    pub log: Option<String>,
    pub series_detail: Option<SeriesDetail>,
    pub review: Option<Review>,
    /// A child picked in the epic's section, which writes go to.
    pub child: Option<TaskId>,
    /// An epic's finished children are listed.
    pub show_finished: bool,
    /// A gist on its way, with the task it reports on.
    publishing: Option<Option<Subject>>,
    /// Tasks closed during this visit to the view, oldest first. They stay in
    /// the Done group until the user refreshes the view.
    done: Vec<TaskId>,
    /// The newest status or priority write whose list has not arrived.
    moving: Option<(u64, TaskId)>,
    requests: UnboundedSender<Request>,
    next_request: u64,
    last_mutation: u64,
    /// The newest request that changes stored data.
    last_write: u64,
    last_detail: u64,
    /// The selection when the newest create was sent.
    create_from: Option<TaskId>,
    last_search: u64,
    /// The name given to the project the first task creates.
    first_project: Option<String>,
}

/// Where the settings' agent test stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentTestState {
    Running,
    Done(AgentTest),
    Failed(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    General,
    QuickCapture,
    Sync,
    Reminders,
    Workspaces,
    Projects,
    Labels,
    Fields,
    Commands,
    Data,
}

/// What the Sync dialog shows. Pages live here so replies can move them on
/// while the dialog is closed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SyncPage {
    #[default]
    Home,
    Invitation {
        kind: SyncKind,
        new_database: bool,
    },
    Confirm {
        kind: SyncKind,
        invitation: Secret,
        new_database: bool,
        facts: Option<SetupFacts>,
    },
    /// This database has tasks, so joining needs a new one.
    NonEmpty(i64),
    Running,
    Done {
        kind: SyncKind,
        note: String,
    },
    Failed(String),
    AddDevice,
}

/// User-started sync work on its way, as the dialog and sidebar show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncRun {
    pub op: SyncOp,
    pub stage: Option<Stage>,
    pub amount: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncTone {
    Plain,
    Good,
    Busy,
    Warn,
    Bad,
}

/// An open invitation. The text stays in memory, for Add device alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenInvitation {
    pub text: Secret,
    pub expires_at: u64,
}

/// Age of a Unix timestamp for sync status, in elapsed whole minutes, hours or days.
/// Sync freshness includes minutes; task and activity text uses the coarser,
/// rounded `crate::adapter::relative_time` instead.
pub fn ago(at: i64, now: i64) -> String {
    match (now - at).max(0) {
        0..60 => "just now".to_string(),
        seconds @ 60..3600 => format!("{}m ago", seconds / 60),
        seconds @ 3600..86400 => format!("{}h ago", seconds / 3600),
        seconds => format!("{}d ago", seconds / 86400),
    }
}

pub(crate) fn count_text(count: usize, one: &str) -> String {
    format!("{count} {one}{}", if count == 1 { "" } else { "s" })
}

/// A step back from a task opened from another one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trail {
    pub peek: Option<TaskId>,
    pub label: String,
}

impl Session {
    pub fn new(snapshot: Snapshot, requests: UnboundedSender<Request>) -> Self {
        Self::new_with_selection(snapshot, requests, None)
    }

    pub(crate) fn new_with_selection(
        snapshot: Snapshot,
        requests: UnboundedSender<Request>,
        selected: Option<TaskId>,
    ) -> Self {
        let selected = selected
            .filter(|id| snapshot.row(id).is_some())
            .or_else(|| first_row(&snapshot));
        let mut this = Self {
            snapshot,
            selected: None,
            peek: None,
            trail: Vec::new(),
            expanded: false,
            detail: None,
            catalog: Vec::new(),
            catalog_request: 0,
            undoable: Vec::new(),
            search: SearchResults::default(),
            search_recent: Vec::new(),
            note_drafts: HashMap::new(),
            toasts: Toasts::default(),
            sync: None,
            synced_at: None,
            sync_run: None,
            sync_page: SyncPage::Home,
            sync_open: false,
            devices: None,
            invitation: None,
            settings: None,
            settings_data: SettingsData::default(),
            notifications: Default::default(),
            agent_test: None,
            database: PathBuf::new(),
            database_error: None,
            motion: Motion::default(),
            marks: BTreeSet::new(),
            series: None,
            log: None,
            series_detail: None,
            review: None,
            child: None,
            show_finished: false,
            publishing: None,
            done: Vec::new(),
            moving: None,
            requests,
            next_request: 0,
            last_mutation: 0,
            last_write: 0,
            last_detail: 0,
            create_from: None,
            last_search: 0,
            first_project: None,
        };
        if let Some(id) = selected {
            this.select(id);
        }
        this
    }

    fn send(&mut self, command: Command) -> u64 {
        self.next_request += 1;
        let id = self.next_request;
        if command.is_write() {
            self.last_write = id;
            self.toasts.drop_undo(Instant::now());
        }
        if command.is_mutation() {
            self.last_mutation = id;
            if !matches!(
                command,
                Command::SetStatus(..) | Command::SetPriority(..) | Command::Undo
            ) {
                self.undoable.clear();
            }
        }
        let _ = self.requests.send(Request { id, command });
        id
    }

    fn load_detail(&mut self, id: TaskId) {
        self.last_detail = self.send(Command::LoadDetail(id));
    }

    pub fn select(&mut self, id: TaskId) {
        if self.selected.as_ref() == Some(&id) && self.peek.is_none() {
            return;
        }
        self.leave_peek();
        self.selected = Some(id.clone());
        self.detail = None;
        self.load_detail(id);
    }

    fn leave_peek(&mut self) {
        self.peek = None;
        self.trail.clear();
    }

    /// The task details and task actions apply to.
    pub fn target(&self) -> Option<&TaskId> {
        self.peek.as_ref().or(self.selected.as_ref())
    }

    /// The target's row, which a peeked task only has through its details.
    pub fn target_row(&self) -> Option<&TaskRow> {
        let id = self.target()?;
        let row = self.snapshot.row(id);
        row.or(self.detail.as_ref().map(|detail| &detail.row))
            .filter(|row| row.id == *id)
    }

    fn any_row(&self, id: &TaskId) -> bool {
        self.snapshot.row(id).is_some()
    }

    /// Opens a linked task, in place if the list shows it.
    pub fn follow(&mut self, id: TaskId) {
        let label = self.target_row().map(|row| row.title.clone());
        self.trail.push(Trail {
            peek: self.peek.clone(),
            label: label.unwrap_or_default(),
        });
        self.peek = Some(id.clone());
        self.detail = None;
        self.last_detail = self.send(Command::Peek(id));
    }

    pub fn trail_back(&mut self) {
        let Some(step) = self.trail.pop() else {
            return;
        };
        self.peek = step.peek;
        self.detail = None;
        if let Some(id) = self.target().cloned() {
            self.last_detail = self.send(Command::Peek(id));
        }
    }

    /// Selects a task the list shows, or follows it there from here.
    pub fn open(&mut self, id: TaskId) {
        if self.any_row(&id) {
            self.select(id);
        } else {
            self.follow(id);
        }
    }

    /// Moves the view to a task and selects it.
    pub fn goto(&mut self, id: TaskId) {
        let logged = self.snapshot.view.query == TaskQuery::RecentActions;
        if !logged && self.any_row(&id) {
            self.select(id);
        } else {
            self.switch_view(Command::Goto(id));
        }
    }

    /// Changes what the list shows, which counts as refreshing the view.
    pub fn switch_view(&mut self, command: Command) {
        self.leave_done();
        self.leave_peek();
        self.expanded = false;
        if !matches!(command, Command::Goto(_)) {
            self.selected = None;
            self.detail = None;
        }
        self.send(command);
    }

    pub fn search_preview(&mut self, input: SearchInput) {
        self.last_search = self.send(Command::Preview(input));
    }

    /// Remembers a search, newest first.
    pub fn search_accepted(&mut self, text: &str) {
        self.search_recent.retain(|recent| recent != text);
        self.search_recent.insert(0, text.to_string());
        self.search_recent.truncate(5);
    }

    /// Tasks a write goes to instead of the selection, in display order. A task
    /// opened on its own takes writes for itself.
    pub fn bulk_targets(&self) -> Option<Vec<TaskId>> {
        let tasks = &self.snapshot.tasks;
        let rows = self.bulk_rows()?;
        Some(rows.into_iter().map(|ix| tasks[ix].id.clone()).collect())
    }

    /// Where the tasks of [`Self::bulk_targets`] are in the snapshot.
    pub fn bulk_rows(&self) -> Option<Vec<usize>> {
        if self.marks.is_empty()
            || self.peek.is_some()
            || self.expanded
            || self.child.is_some()
            || self.review.is_some()
        {
            return None;
        }
        Some(
            self.snapshot
                .ordered()
                .filter(|ix| self.marks.contains(&self.snapshot.tasks[*ix].id))
                .collect(),
        )
    }

    /// Whether the details panel speaks for the marks.
    pub fn bulk_panel(&self) -> bool {
        self.bulk_rows().is_some_and(|rows| {
            let first = rows.first().map(|ix| &self.snapshot.tasks[*ix].id);
            rows.len() > 1 || first != self.selected.as_ref()
        })
    }

    /// Writes to the marked tasks, naming them so that a list that changed on
    /// the way cannot redirect the write.
    pub fn bulk(&mut self, bulk: Bulk) -> bool {
        let Some(ids) = self.bulk_targets() else {
            return false;
        };
        let first = ids[0].clone();
        let request = self.send(Command::Bulk(ids, bulk));
        self.moving = Some((request, first));
        true
    }

    pub fn toggle_mark(&mut self, id: TaskId) {
        if !self.marks.remove(&id) {
            self.marks.insert(id);
        }
    }

    /// Marks the selection, which has to be a row. `open` is the key that opens
    /// one, if any does.
    pub fn toggle_selected_mark(&mut self, open: Option<&str>) {
        if self.snapshot.view.query == TaskQuery::Recurring {
            let hint = match open {
                Some(key) => format!("Press {key} to open an occurrence"),
                None => "Open an occurrence instead".to_string(),
            };
            self.show_toast(Toast::info("Recurring rows cannot be marked").detail(hint));
            return;
        }
        match self.selected.clone() {
            Some(id) => self.toggle_mark(id),
            None => self.show_toast(Toast::info("No selected task to mark")),
        }
    }

    /// Marks the rows from the selection to `id`, ends included.
    pub fn mark_range(&mut self, id: &TaskId) {
        let order = order(&self.snapshot);
        let at = |task: Option<&TaskId>| order.iter().position(|row| Some(row) == task);
        let (Some(from), Some(to)) = (at(self.selected.as_ref()), at(Some(id))) else {
            return;
        };
        let span = from.min(to)..=from.max(to);
        self.marks.extend(order[span].iter().cloned());
    }

    /// Marks every row, or clears them when all are marked.
    pub fn mark_visible(&mut self) {
        let order = order(&self.snapshot);
        if order.is_empty() {
            self.show_toast(Toast::info("No visible tasks to mark"));
        } else if order.iter().all(|id| self.marks.contains(id)) {
            self.marks.clear();
        } else {
            self.marks = order.into_iter().collect();
        }
    }

    pub fn clear_marks(&mut self) {
        self.marks.clear();
    }

    /// A row's context menu acts on the marks only from a marked row.
    pub fn open_row_menu(&mut self, id: &TaskId) {
        if !self.marks.contains(id) {
            self.marks.clear();
        }
    }

    pub fn select_series(&mut self, id: RecurrenceSeriesId) {
        if self.series.as_ref() != Some(&id) {
            self.series_detail = None;
        }
        self.series = Some(id.clone());
        self.send(Command::LoadSeries(id));
    }

    /// The first series in the Recurring view.
    pub fn first_series(&self) -> Option<RecurrenceSeriesId> {
        self.snapshot.series.first().map(|row| row.id.clone())
    }

    /// The series `delta` rows from the selected one.
    pub fn neighbour_series(&self, delta: isize) -> Option<RecurrenceSeriesId> {
        let rows = &self.snapshot.series;
        let last = rows.len().checked_sub(1)? as isize;
        let at = self
            .series
            .as_ref()
            .and_then(|id| rows.iter().position(|row| row.id == *id));
        let next = at.map_or(0, |at| (at as isize + delta).clamp(0, last));
        Some(rows[next as usize].id.clone())
    }

    pub fn start_review(&mut self) {
        self.send(Command::StartReview(Vec::new()));
    }

    pub fn next_review_page(&mut self) {
        if let Some(seen) = self.review.as_ref().map(|review| review.seen.clone()) {
            self.send(Command::StartReview(seen));
        }
    }

    fn take_review_page(&mut self, cards: Vec<ReviewCard>, more: usize) {
        if cards.is_empty() {
            let title = match (&self.review, &self.snapshot.view.project) {
                (Some(_), _) => "Nothing else to triage".to_string(),
                (None, Some(key)) => format!("Nothing to triage in {key}"),
                (None, None) => "Nothing to triage".to_string(),
            };
            self.show_toast(Toast::info(title));
            return;
        }
        let seen = cards.iter().map(|card| card.id.clone());
        match &mut self.review {
            Some(review) => {
                review.seen.extend(seen);
                review.total_decided += review.decided.len();
                review.decided.clear();
                review.changes.clear();
                review.cards = cards;
                review.at = 0;
                review.more = more;
            }
            None => {
                self.review = Some(Review {
                    seen: seen.collect(),
                    cards,
                    at: 0,
                    more,
                    decided: BTreeSet::new(),
                    changes: Vec::new(),
                    last_key: None,
                    marks: std::mem::take(&mut self.marks),
                    total_decided: 0,
                });
                self.expanded = false;
            }
        }
        self.keep_card_open();
    }

    /// Shows the review's card through the details, so every task command
    /// reaches it. Between cards the details rest on the selected row.
    fn keep_card_open(&mut self) {
        let Some(review) = &self.review else {
            return;
        };
        let card = review.card().map(|card| card.id.clone());
        if card == self.peek {
            return;
        }
        self.detail = None;
        self.peek.clone_from(&card);
        self.trail.clear();
        if let Some(id) = card.or_else(|| self.selected.clone()) {
            self.last_detail = self.send(Command::Peek(id));
        }
    }

    fn review_decided(&mut self, change: ReviewChange) {
        if let Some(review) = &mut self.review {
            if let Some(card) = review.card() {
                review.decided.insert(card.id.clone());
            }
            review.changes.push(change);
            review.advance();
        }
        self.keep_card_open();
    }

    fn review_repeated(&mut self, key: char) -> bool {
        self.review
            .as_mut()
            .is_none_or(|review| review.repeated(key))
    }

    /// A status key decides the card. Its own status keeps a stale task and
    /// leaves an inbox task where it is, which needs a real destination.
    pub fn review_status(&mut self, key: char, status: TaskStatus) {
        if self.review_repeated(key) {
            return;
        }
        let Some(card) = self.review.as_ref().and_then(Review::card).cloned() else {
            return;
        };
        let Some(row) = self.target_row().cloned() else {
            return;
        };
        if row.status != status {
            let at = self.review.as_ref().map_or(0, |review| review.at);
            self.set_status(&card.id, status);
            self.review_decided(ReviewChange::Store(at));
        } else {
            self.review_keep_card();
        }
    }

    pub fn review_keep(&mut self) {
        if !self.review_repeated('k') {
            self.review_keep_card();
        }
    }

    fn review_keep_card(&mut self) {
        let Some(card) = self.review.as_ref().and_then(Review::card).cloned() else {
            return;
        };
        if !card.stale {
            self.show_toast(Toast::info("Choose a destination for inbox tasks"));
            return;
        }
        let at = self.review.as_ref().map_or(0, |review| review.at);
        self.send(Command::Keep(card.id));
        self.review_decided(ReviewChange::Keep(at));
    }

    /// A change that refines the card and leaves it on screen.
    pub fn review_refined(&mut self) {
        if let Some(review) = &mut self.review {
            review.changes.push(ReviewChange::Store(review.at));
        }
    }

    /// Deferring takes a task out of the review's hands.
    pub fn review_deferred(&mut self) {
        let at = self.review.as_ref().map(|review| review.at);
        if let Some(at) = at {
            self.review_decided(ReviewChange::Store(at));
        }
    }

    pub fn review_skip(&mut self) {
        if !self.review_repeated(' ')
            && let Some(review) = &mut self.review
        {
            review.advance();
            self.keep_card_open();
        }
    }

    pub fn review_back(&mut self) {
        if let Some(review) = &mut self.review {
            review.at = review.at.saturating_sub(1);
            self.keep_card_open();
        }
    }

    /// Takes back the newest change and returns to its card.
    pub fn review_undo(&mut self) {
        let Some(review) = &mut self.review else {
            return;
        };
        let Some(change) = review.changes.pop() else {
            self.undo();
            return;
        };
        let (ReviewChange::Store(at) | ReviewChange::Keep(at)) = change;
        review.at = at;
        let id = review.cards[at].id.clone();
        review.decided.remove(&id);
        match change {
            ReviewChange::Store(_) => {
                // A view that does not list the open task would keep its Done
                // copy, which outranks the details the card reads.
                self.done.retain(|done| *done != id);
                self.undo();
            }
            ReviewChange::Keep(_) => {
                self.send(Command::Unkeep(id));
            }
        }
        self.keep_card_open();
        if let Some(id) = self.peek.clone() {
            self.last_detail = self.send(Command::Peek(id));
        }
    }

    /// A decision that failed to save goes back on the table.
    fn review_save_failed(&mut self, command: &Command) {
        let (Command::SetStatus(id, _) | Command::Keep(id)) = command else {
            return;
        };
        let Some(review) = &mut self.review else {
            return;
        };
        if let Some(at) = review.cards.iter().position(|card| card.id == *id) {
            review.at = at;
            review.decided.remove(id);
            review.changes.pop();
        }
        self.keep_card_open();
    }

    pub fn exit_review(&mut self) {
        let Some(review) = self.review.take() else {
            return;
        };
        let decided = review.total_decided + review.decided.len();
        let undecided = review.seen.len() - decided;
        self.marks = review.marks;
        self.leave_peek();
        self.detail = None;
        if let Some(id) = self.selected.clone() {
            self.load_detail(id);
        }
        self.prune_marks();
        self.show_toast(
            Toast::done("Left triage").detail(format!("{decided} decided, {undecided} undecided")),
        );
    }

    fn prune_marks(&mut self) {
        if !self.marks.is_empty() {
            let shown: BTreeSet<TaskId> = order(&self.snapshot).into_iter().collect();
            self.marks.retain(|id| shown.contains(id));
        }
    }

    /// Publishes a report once at a time, as the TUI does.
    pub fn publish_gist(&mut self, id: TaskId) {
        if self.publishing.is_some() {
            self.show_toast(Toast::info("Already publishing a gist"));
            return;
        }
        let subject = self.subject(&id);
        self.publishing = Some(subject.clone());
        self.show_toast(Toast::progress("Publishing secret gist").subject(subject));
        self.send(Command::PublishGist(id));
    }

    /// Deletes a task, letting the list animate its row away.
    pub fn delete(&mut self, id: &TaskId) {
        let request = self.send(Command::SetDeleted(id.clone(), true));
        self.moving = Some((request, id.clone()));
    }

    /// Runs a write with no optimistic change.
    pub fn write(&mut self, command: Command) {
        self.send(command);
    }

    /// Takes back the last write. A status or priority shows at once, without
    /// the motion of a change, and the list that follows has the final say.
    pub fn undo(&mut self) {
        let change = self.undoable.pop();
        self.send(Command::Undo);
        match change {
            Some(LocalChange::Status(id, status)) => {
                if let Some(row) = self.snapshot.tasks.iter_mut().find(|row| row.id == id) {
                    row.status = status;
                    self.motion.status_changed(&id, status, status);
                }
            }
            Some(LocalChange::Priority(id, priority)) => {
                if let Some(row) = self.snapshot.tasks.iter_mut().find(|row| row.id == id) {
                    row.priority = priority;
                }
            }
            None => {}
        }
    }

    /// The first task in display order.
    pub fn first_task(&self) -> Option<TaskId> {
        first_row(&self.snapshot)
    }

    /// The task `delta` rows from the selection in display order.
    pub fn neighbour(&self, delta: isize) -> Option<TaskId> {
        let order = order(&self.snapshot);
        let last = order.len().checked_sub(1)? as isize;
        let at = self
            .selected
            .as_ref()
            .and_then(|id| order.iter().position(|task| task == id));
        let next = at.map_or(0, |at| (at as isize + delta).clamp(0, last));
        Some(order[next as usize].clone())
    }

    pub fn set_status(&mut self, id: &TaskId, status: TaskStatus) {
        let Some(row) = self.snapshot.tasks.iter_mut().find(|row| &row.id == id) else {
            self.send(Command::SetStatus(id.clone(), status));
            self.undoable.clear();
            return;
        };
        if row.status == status {
            return;
        }
        let previous = std::mem::replace(&mut row.status, status);
        self.motion.status_changed(id, previous, status);
        self.undoable
            .push(LocalChange::Status(id.clone(), previous));
        let request = self.send(Command::SetStatus(id.clone(), status));
        self.moving = Some((request, id.clone()));
    }

    pub fn toggle_status(&mut self, id: &TaskId, status: TaskStatus) {
        let row = self.snapshot.row(id).or(self.target_row());
        let Some(row) = row.filter(|row| row.id == *id) else {
            return;
        };
        let next = if row.status == status {
            TaskStatus::Todo
        } else {
            status
        };
        self.set_status(id, next);
    }

    pub fn set_priority(&mut self, id: &TaskId, priority: TaskPriority) {
        let Some(row) = self.snapshot.tasks.iter_mut().find(|row| &row.id == id) else {
            self.send(Command::SetPriority(id.clone(), priority));
            self.undoable.clear();
            return;
        };
        if row.priority == priority {
            return;
        }
        let previous = std::mem::replace(&mut row.priority, priority);
        self.motion.priority_changed(id, previous, priority);
        self.undoable
            .push(LocalChange::Priority(id.clone(), previous));
        let request = self.send(Command::SetPriority(id.clone(), priority));
        self.moving = Some((request, id.clone()));
    }

    pub fn set_title(&mut self, id: &TaskId, title: String) {
        let Some(row) = self.snapshot.tasks.iter_mut().find(|row| &row.id == id) else {
            self.send(Command::SetTitle(id.clone(), title));
            return;
        };
        if row.title == title {
            return;
        }
        row.title = title.clone();
        self.send(Command::SetTitle(id.clone(), title));
    }

    pub fn add_note(&mut self, id: &TaskId, body: String) {
        self.note_drafts.remove(id);
        self.send(Command::AddNote(id.clone(), body));
    }

    pub fn create(&mut self, mut task: NewTask) {
        self.name_its_first_project(&mut task);
        self.create_from = self.selected.clone();
        self.send(Command::Create(Box::new(task)));
    }

    /// The project a new task joins when none is chosen, with why: the project
    /// in scope, or else the first project.
    pub fn new_task_project(&self) -> Option<(&str, &'static str)> {
        if let Some(scope) = &self.snapshot.view.project {
            return Some((scope, "Inferred from this view"));
        }
        let first = self.snapshot.projects.first()?;
        Some((&first.key, "The first project"))
    }

    /// What the project a task creates in a workspace with none is called.
    pub fn first_project_name(&self) -> String {
        self.first_project
            .clone()
            .unwrap_or_else(|| first_project_name(&self.snapshot.workspace))
    }

    /// Names the project a task without one creates in a workspace with none.
    fn name_its_first_project(&self, task: &mut NewTask) {
        if task.project.is_none() && self.snapshot.projects.is_empty() {
            task.first_project = Some(self.first_project_name());
        }
    }

    pub fn name_first_project(&mut self, name: String) {
        self.first_project = Some(name);
    }

    /// Adds the first task from the welcome, which then gives way to the Queue.
    pub fn create_first_task(&mut self, task: NewTask) {
        self.snapshot.welcome = false;
        if self.snapshot.view.query != TaskQuery::Queue {
            self.leave_done();
            self.send(Command::ShowView(TaskQuery::Queue));
        }
        self.create(task);
    }

    /// Leaves the welcome for an empty Queue, for good.
    pub fn skip_welcome(&mut self) {
        self.snapshot.welcome = false;
        self.send(Command::FinishWelcome);
    }

    /// The key of the workspace the window shows.
    pub fn active_workspace_key(&self) -> Option<&str> {
        self.snapshot
            .workspaces
            .iter()
            .find(|workspace| workspace.name == self.snapshot.workspace)
            .map(|workspace| workspace.key.as_str())
    }

    /// Creates a task Add Task's agent job `job` read, without review.
    pub fn create_unreviewed(&mut self, kept: Box<Kept>, mut task: Box<NewTask>) {
        self.name_its_first_project(&mut task);
        self.send(Command::CreateUnreviewed { kept, task });
    }

    /// Syncs while Aven is quit, through the background agent, or not.
    pub fn set_sync_when_quit(&mut self, on: bool) {
        let background = &mut self.settings_data.background;
        background.sync_when_quit = on;
        // Turning it on asks for the agent, which the next status confirms.
        background.wanted |= on && background.managed;
        self.write(Command::Settings(
            crate::adapter::SettingsEdit::SyncWhenQuit(on),
        ));
    }

    /// Reads the settings rows again, picking up config edits.
    pub fn reload_settings(&mut self) {
        self.send(Command::LoadSettings);
    }

    /// Has the agent write a task for the test note, saving nothing.
    pub fn test_agent(&mut self) {
        if matches!(self.agent_test, Some(AgentTestState::Running)) {
            return;
        }
        self.agent_test = Some(AgentTestState::Running);
        self.send(Command::TestAgent);
    }

    pub fn load_launcher(&mut self) {
        self.send(Command::LoadLauncher);
    }

    /// Starts Add Task's agent job. A job without a project reads with the
    /// view's in mind.
    pub fn read(&mut self, mut job: LaunchJob) {
        job.project = job.project.or_else(|| self.snapshot.view.project.clone());
        self.launch(job);
    }

    pub fn launch(&mut self, job: LaunchJob) {
        self.send(Command::Launch(Box::new(job)));
    }

    pub fn cancel_launch(&mut self, id: u64) {
        self.send(Command::CancelLaunch(id));
    }

    /// A refresh the user asked for: the Done group empties.
    pub fn refresh_view(&mut self) {
        self.leave_done();
        self.send(Command::RefreshView);
    }

    fn leave_done(&mut self) {
        self.done.clear();
        self.moving = None;
    }

    /// The toast on screen.
    pub fn toast(&self) -> Option<&Toast> {
        self.toasts.current()
    }

    /// Runs the toast's action, other than Undo, and ends the toast. Returns
    /// an action only the window can carry out.
    pub fn run_toast_action(&mut self) -> Option<ToastAction> {
        let action = self.toast()?.action.clone()?;
        self.dismiss_toast();
        match action {
            ToastAction::Retry(command) => {
                self.send(command);
            }
            ToastAction::Refresh => {
                self.send(Command::Refresh);
                if let Some(id) = self.selected.clone() {
                    self.load_detail(id);
                }
            }
            ToastAction::Go(go) => match go.command {
                Command::Goto(id) => self.goto(id),
                command => self.switch_view(command),
            },
            action @ (ToastAction::RestoreDraft
            | ToastAction::OpenDraft(_)
            | ToastAction::Open(_)
            | ToastAction::WhatsNew { .. }) => return Some(action),
        }
        None
    }

    /// Undo from the toast: the store's undo, which this toast's change is the
    /// newest entry of, since any later write drops the toast.
    pub fn run_toast_undo(&mut self) {
        self.undo();
    }

    pub fn dismiss_toast(&mut self) {
        self.toasts.dismiss(Instant::now());
    }

    /// Ends the toast whose time is up. Returns whether one ended.
    pub fn expire_toast(&mut self) -> bool {
        self.toasts.expire(Instant::now())
    }

    pub fn pause_toast(&mut self, pause: Pause, on: bool) {
        self.toasts.set_paused(pause, on, Instant::now());
    }

    pub fn database_failed(&mut self, error: DatabaseError) {
        self.database_error = Some(error);
    }

    /// Task scope strips belong below the list header, not Settings or expanded detail.
    pub fn show_task_strips(&self) -> bool {
        self.settings.is_none() && !self.expanded
    }

    pub fn open_settings(&mut self, tab: SettingsTab) {
        let entering_settings = self.settings.is_none();
        self.settings = Some(tab);
        self.send(Command::LoadSettings);
        if entering_settings || tab == SettingsTab::Sync {
            self.load_devices();
        }
    }

    pub fn close_settings(&mut self) {
        self.settings = None;
    }

    pub fn load_devices(&mut self) {
        if self.snapshot.sync.phase == SyncPhase::SetUp {
            self.send(Command::Sync(SyncRequest::LoadDevices));
        }
    }

    /// Where the Sync dialog opens: on the work under way, if any.
    pub fn open_sync(&mut self) {
        self.sync_open = true;
        self.sync_page = if self
            .sync_run
            .as_ref()
            .is_some_and(|run| run.op.kind().is_some())
        {
            SyncPage::Running
        } else {
            SyncPage::Home
        };
        self.load_devices();
    }

    /// Runs a round now. A database that has no sync yet returns false, and
    /// the view opens the Sync dialog.
    pub fn sync_now(&mut self) -> bool {
        if self.snapshot.sync.phase != SyncPhase::SetUp {
            return false;
        }
        if self.sync_run.is_none() {
            self.run_sync(SyncOp::Now);
        }
        true
    }

    /// Forgets a page that holds an invitation once it leaves the screen.
    pub fn sync_closed(&mut self) {
        self.sync_open = false;
        if matches!(self.sync_page, SyncPage::Confirm { .. }) {
            self.sync_page = SyncPage::Home;
        }
    }

    pub fn run_sync(&mut self, op: SyncOp) {
        self.send(Command::Sync(SyncRequest::Run(op)));
    }

    pub fn quit(&mut self) {
        self.send(Command::Quit);
    }

    /// Goes back to what `view` describes, once at launch.
    pub fn reopen_view(&mut self, view: &SavedView) {
        self.send(Command::ReopenView {
            query: VIEWS
                .iter()
                .find(|known| known.1 == view.view)
                .map(|known| known.0),
            project: view.project.clone(),
            columns: view.columns,
            selected: view.selected.as_deref().and_then(|id| id.parse().ok()),
        });
    }

    /// What the window shows now, for the next launch.
    pub fn saved_view(&self) -> SavedView {
        let view = &self.snapshot.view;
        SavedView {
            view: crate::commands::view_name(view.query).to_string(),
            project: view.project.clone(),
            columns: view.columns,
            selected: self.selected.as_ref().map(ToString::to_string),
        }
    }

    pub fn request_sync(&mut self, request: SyncRequest) {
        self.send(Command::Sync(request));
    }

    pub fn add_device(&mut self) {
        self.sync_page = SyncPage::AddDevice;
        if self.invitation.is_none() {
            self.request_sync(SyncRequest::Invite);
        }
    }

    /// The sidebar's status: how it reads and what tone it takes.
    pub fn sync_line(&self) -> (SyncTone, String) {
        let view = &self.snapshot.sync;
        if let Some(run) = &self.sync_run {
            let text = match run.op.kind() {
                Some(SyncKind::Setup) => "Setting up sync…",
                Some(SyncKind::Join) => "Joining sync…",
                None => "Syncing…",
            };
            return (SyncTone::Busy, text.to_string());
        }
        let failed = matches!(
            self.sync,
            Some(SyncHealth::Failed(_) | SyncHealth::VaultDeleted)
        );
        match view.phase {
            SyncPhase::SetupIncomplete => (SyncTone::Warn, "Finish setting up sync".to_string()),
            SyncPhase::JoinIncomplete => (SyncTone::Warn, "Finish joining sync".to_string()),
            SyncPhase::Local => (SyncTone::Plain, "Local only".to_string()),
            SyncPhase::SetUp if failed || view.access_refused || view.vault_deleted => {
                (SyncTone::Bad, "Sync needs attention".to_string())
            }
            SyncPhase::SetUp if view.pending > 0 => (
                SyncTone::Warn,
                format!("{} waiting", count_text(view.pending, "change")),
            ),
            SyncPhase::SetUp if self.sync == Some(SyncHealth::Waiting) => {
                (SyncTone::Plain, "Sync waiting".to_string())
            }
            SyncPhase::SetUp => (
                SyncTone::Good,
                match self.last_synced() {
                    Some(at) => format!("Synced {}", ago(at, Local::now().timestamp())),
                    None => "Synced".to_string(),
                },
            ),
        }
    }

    /// The newest finished round, this app's or the daemon's.
    fn last_synced(&self) -> Option<i64> {
        self.synced_at.max(self.snapshot.sync.daemon_synced_at)
    }

    /// The Sync dialog's headline and the line beneath it.
    pub fn sync_hero(&self) -> (String, String) {
        let view = &self.snapshot.sync;
        if view.vault_deleted || self.sync == Some(SyncHealth::VaultDeleted) {
            return (
                "Sync stopped".to_string(),
                "This sync's vault was deleted on the server, so automatic sync stopped. Local \
                 tasks and unsynced changes stay here."
                    .to_string(),
            );
        }
        if view.access_refused {
            return (
                "Sync stopped".to_string(),
                "The server refused this device. It may have been removed from sync; check \
                 from another device. Local tasks and images stay here."
                    .to_string(),
            );
        }
        if let Some(SyncHealth::Failed(message)) = &self.sync {
            return ("Sync stopped".to_string(), message.clone());
        }
        let head = if view.pending > 0 {
            format!("{} waiting", count_text(view.pending, "change"))
        } else if view.conflicts > 0 {
            format!(
                "Synced, {} to review",
                count_text(view.conflicts, "conflict")
            )
        } else {
            "Everything is synced".to_string()
        };
        let sub = match self.last_synced() {
            Some(at) => format!(
                "Last synced {}. End-to-end encrypted.",
                ago(at, Local::now().timestamp())
            ),
            None => "End-to-end encrypted.".to_string(),
        };
        (head, sub)
    }

    fn sync_event(&mut self, event: SyncEvent) {
        match event {
            SyncEvent::Started(op) => {
                if op.kind().is_some() {
                    self.sync_page = SyncPage::Running;
                }
                self.sync_run = Some(SyncRun {
                    op,
                    stage: None,
                    amount: None,
                });
            }
            SyncEvent::Progress { stage, amount } => {
                if let Some(run) = &mut self.sync_run {
                    run.stage = Some(stage);
                    run.amount = amount;
                }
            }
            SyncEvent::Finished(finished) => self.sync_finished(*finished),
            SyncEvent::Preview(Ok(facts)) => {
                if let SyncPage::Confirm { facts: shown, .. } = &mut self.sync_page {
                    *shown = Some(facts);
                }
            }
            SyncEvent::Preview(Err(message)) => self.sync_page = SyncPage::Failed(message),
            SyncEvent::JoinCheck(Ok(None)) => {
                self.sync_page = SyncPage::Invitation {
                    kind: SyncKind::Join,
                    new_database: false,
                };
            }
            SyncEvent::JoinCheck(Ok(Some(tasks))) => self.sync_page = SyncPage::NonEmpty(tasks),
            SyncEvent::JoinCheck(Err(message)) => self.sync_page = SyncPage::Failed(message),
            SyncEvent::Devices(devices) => self.devices = Some(devices),
            SyncEvent::Invitation { text, expires_at } => {
                self.invitation = Some(OpenInvitation { text, expires_at });
            }
            SyncEvent::InvitationEnded(message) => {
                self.invitation = None;
                if self.sync_page == SyncPage::AddDevice {
                    self.sync_page = SyncPage::Home;
                }
                self.show_toast(message);
                self.load_devices();
                self.send(Command::Refresh);
            }
            SyncEvent::InvitationKept(message) => self.show_toast(message),
            SyncEvent::InvitationFailed(message) => {
                self.sync_page = SyncPage::Failed(message);
            }
        }
    }

    fn sync_finished(&mut self, finished: Finished) {
        let Finished {
            op,
            result,
            open,
            needs_invitation,
        } = finished;
        self.sync_run = None;
        if let Some(path) = open {
            self.send(Command::OpenDatabase(path));
        } else {
            self.send(Command::Refresh);
        }
        self.load_devices();
        if needs_invitation {
            self.sync_page = SyncPage::Invitation {
                kind: SyncKind::Setup,
                new_database: false,
            };
            return;
        }
        if op == SyncOp::Now {
            match &result {
                Ok(_) => {
                    self.sync = Some(SyncHealth::Synced);
                    self.synced_at = Some(Local::now().timestamp());
                }
                Err(message) => self.sync = Some(SyncHealth::Failed(message.clone())),
            }
        }
        if result.is_ok() && op.kind().is_some() {
            // Setup and join offer this on, on the screen that follows.
            self.set_sync_when_quit(true);
        }
        let watching = self.sync_open;
        match (result, op.kind()) {
            (Ok(note), Some(kind)) if watching => {
                self.sync_page = SyncPage::Done { kind, note };
            }
            (Err(message), Some(_)) if watching => self.sync_page = SyncPage::Failed(message),
            (result, _) => {
                self.show_toast(match result {
                    Ok(message) => Toast::done(message),
                    Err(message) => Toast::error(failure_title(&op)).detail(message),
                });
                if op.kind().is_some() {
                    self.sync_page = SyncPage::Home;
                }
            }
        }
    }

    fn database_opened(
        &mut self,
        path: PathBuf,
        tasks: usize,
        previous: Option<(PathBuf, usize)>,
        applied: &mut Applied,
    ) {
        self.database_error = None;
        self.database = path.clone();
        self.settings = self
            .settings
            .or(previous.is_none().then_some(SettingsTab::Data));
        self.selected = None;
        self.peek = None;
        self.detail = None;
        self.marks.clear();
        self.done.clear();
        self.sync = None;
        self.synced_at = None;
        self.devices = None;
        self.invitation = None;
        let name = path.file_name().unwrap_or(path.as_os_str());
        self.show_toast(
            Toast::done(format!("Opened {}", name.to_string_lossy()))
                .detail(path.display().to_string()),
        );
        applied.opened = Some((
            KnownDatabase { path, tasks },
            previous.map(|(path, tasks)| KnownDatabase { path, tasks }),
        ));
    }

    pub fn show_toast(&mut self, toast: Toast) {
        let run = self.motion.next_run();
        self.toasts.show(Toast { run, ..toast }, Instant::now());
    }

    /// Resolves the toast for work under way, in place if it still shows.
    fn settle_toast(&mut self, toast: Toast) {
        let run = self.motion.next_run();
        self.toasts.settle(Toast { run, ..toast }, Instant::now());
    }

    pub fn copied_toast(&mut self, what: &str) {
        self.show_toast(Toast::done(format!("Copied {what}")));
    }

    /// The task a toast about `id` names, if the list shows it.
    pub fn subject(&self, id: &TaskId) -> Option<Subject> {
        let row = self.snapshot.row(id)?;
        Some(Subject {
            reference: row.reference.clone(),
            project_key: row.project_key.clone(),
        })
    }

    /// Puts text typed while a failed note was on its way after the note.
    pub fn merge_note_draft(&mut self, id: &TaskId, typed: &str) {
        let draft = self.note_drafts.entry(id.clone()).or_default();
        *draft = join_drafts(draft, typed);
    }

    /// Takes one reply. Lists or details that a newer request has overtaken
    /// change nothing.
    pub fn apply(&mut self, reply: Reply) -> Applied {
        let mut applied = Applied::default();
        match reply.body {
            ReplyBody::List(list) => {
                // A list that predates a write would undo its optimistic change.
                if reply.request >= self.last_mutation {
                    applied.moved = self
                        .moving
                        .take_if(|(request, _)| *request <= reply.request)
                        .map(|(_, id)| id);
                    self.take_list(*list, &mut applied);
                }
            }
            ReplyBody::Detail(detail) => {
                let current =
                    reply.request == self.last_detail && self.target() == Some(&detail.task_id);
                if current && self.detail.as_ref() != Some(&detail) {
                    self.detail = Some(*detail);
                }
            }
            ReplyBody::Series(detail) => {
                if self.series.as_ref() == Some(&detail.id) {
                    self.series_detail = Some(*detail);
                }
            }
            ReplyBody::SelectSeries(id) => {
                self.select_series(id);
            }
            ReplyBody::Review(cards, more) => self.take_review_page(cards, more),
            ReplyBody::AskStop(id) => applied.stop = Some(id),
            ReplyBody::Gist(result) => {
                let subject = self.publishing.take().flatten();
                self.settle_toast(match result {
                    Ok(url) => {
                        applied.copy = Some(url.clone());
                        Toast::done("Gist link copied")
                            .subject(subject)
                            .action(Some(ToastAction::Open(url)))
                    }
                    Err(message) => failed("Could not publish the gist", &message).subject(subject),
                });
            }
            // Catalogs are read off the actor, so they can arrive out of order.
            ReplyBody::Catalog(catalog) => {
                if reply.request >= self.catalog_request {
                    self.catalog_request = reply.request;
                    self.catalog = catalog;
                }
            }
            ReplyBody::Search(results) => {
                if reply.request == self.last_search {
                    self.search = results;
                }
            }
            ReplyBody::Copied(text) => {
                self.copied_toast("task as Markdown");
                applied.copy = Some(text);
            }
            ReplyBody::Launcher(catalog) => applied.launcher = Some(catalog),
            ReplyBody::Launch(event) => applied.launch = Some(event),
            ReplyBody::AgentTest(result) => {
                self.agent_test = Some(match result {
                    Ok(test) => AgentTestState::Done(test),
                    Err(message) => AgentTestState::Failed(message),
                });
            }
            ReplyBody::Created(id) => {
                // Moving on while the write ran keeps the newer selection.
                if self.selected == self.create_from {
                    self.select(id);
                    applied.selection = true;
                }
            }
            ReplyBody::Select(id) => {
                self.leave_peek();
                self.selected = None;
                self.select(id);
                applied.selection = true;
            }
            ReplyBody::Saved(toast) => {
                // A write sent since would be what undo takes back.
                let undo = toast.undo && reply.request >= self.last_write;
                self.show_toast(toast.undo(undo));
                // Details of a peeked task are not refreshed by its list.
                if let Some(id) = self.peek.clone() {
                    self.last_detail = self.send(Command::Peek(id));
                }
            }
            ReplyBody::Notice(toast) => self.show_toast(toast),
            ReplyBody::Stopped => applied.stopped = true,
            ReplyBody::SaveFailed(Command::AddNote(id, body), message) => {
                applied.draft = self.selected.as_ref() == Some(&id);
                let draft = self.note_drafts.entry(id).or_default();
                *draft = join_drafts(&body, draft);
                self.show_toast(failed("Could not save the note", &message));
            }
            ReplyBody::SaveFailed(Command::Create(task), message) => {
                applied.composer_draft = Some(task);
                self.show_toast(
                    failed("Could not create the task", &message)
                        .detail(format!("It is back in New task. {}", capitalised(&message))),
                );
            }
            ReplyBody::SaveFailed(Command::CreateUnreviewed { kept, .. }, message) => {
                applied.unreviewed_failed = Some((kept, capitalised(&message)));
            }
            ReplyBody::SaveFailed(command, message) => {
                self.undoable.clear();
                self.review_save_failed(&command);
                self.show_toast(
                    failed("Could not save", &message).action(Some(ToastAction::Retry(command))),
                );
            }
            ReplyBody::SavedRefreshFailed(message) => {
                self.show_toast(
                    failed("Saved, but the list did not refresh", &message)
                        .action(Some(ToastAction::Refresh)),
                );
            }
            ReplyBody::RefreshFailed(message) => {
                self.show_toast(
                    failed("Could not refresh", &message).action(Some(ToastAction::Refresh)),
                );
            }
            ReplyBody::Sync(health) => {
                if health == SyncHealth::Synced {
                    self.synced_at = Some(Local::now().timestamp());
                }
                self.sync = Some(health);
            }
            ReplyBody::SyncArrived(changes) => self.motion.arrived(changes),
            ReplyBody::SyncEvent(event) => self.sync_event(event),
            ReplyBody::Keys(keys) => applied.keys = Some(keys),
            ReplyBody::Settings(data) => {
                // The agent's state comes only from Background replies.
                let agent = self.settings_data.background.agent;
                self.settings_data = *data;
                self.settings_data.background.agent = agent;
            }
            ReplyBody::Background(background) => self.settings_data.background = background,
            ReplyBody::DatabaseOpened {
                path,
                tasks,
                previous,
            } => {
                self.first_project = None;
                self.database_opened(path, tasks, previous, &mut applied);
            }
            ReplyBody::DatabaseFailed(error) => {
                if self.database_error.is_some() {
                    self.database_failed(error);
                } else {
                    let name = error.path.file_name().unwrap_or(error.path.as_os_str());
                    self.show_toast(failed(
                        &format!("Could not open {}", name.to_string_lossy()),
                        &error.message,
                    ));
                }
            }
        }
        self.keep_card_open();
        applied
    }

    /// Moves closed rows to one last group. A row the store no longer lists keeps
    /// the fields it had, and a row reopened anywhere rejoins its own group.
    fn gather_done(&mut self, list: &mut Snapshot) {
        if list.view.lists_closed() {
            self.done.clear();
            return;
        }
        self.done
            .retain(|id| list.row(id).is_none_or(|row| row.status.is_terminal()));
        for group in &mut list.groups {
            group.rows.retain(|task| {
                let row = &list.tasks[*task];
                if !row.status.is_terminal() {
                    return true;
                }
                if !self.done.contains(&row.id) {
                    self.done.push(row.id.clone());
                }
                false
            });
        }
        list.groups.retain(|group| !group.rows.is_empty());
        // A closed row still in its old place splits its group around it.
        let mut groups: Vec<Group> = Vec::with_capacity(list.groups.len());
        for group in list.groups.drain(..) {
            match groups.last_mut() {
                Some(last) if last.name == group.name && last.lane == group.lane => {
                    last.rows.extend(group.rows);
                }
                _ => groups.push(group),
            }
        }
        list.groups = groups;
        for id in &self.done {
            if list.row(id).is_none()
                && let Some(row) = self.snapshot.row(id)
            {
                list.tasks.push(row.clone());
            }
        }
        let rows: Vec<usize> = self
            .done
            .iter()
            .filter_map(|id| list.tasks.iter().position(|row| row.id == *id))
            .collect();
        if !rows.is_empty() {
            list.groups.push(done_group(rows));
        }
    }

    /// Whether a list with nothing open is what a local write left behind.
    pub fn all_clear(&self) -> bool {
        let groups = &self.snapshot.groups;
        groups.len() == 1
            && groups[0]
                .rows
                .iter()
                .all(|row| self.snapshot.tasks[*row].status.is_terminal())
            && !self.done.is_empty()
    }

    /// Starts what a local write's list earns: rings for epics whose children
    /// moved, and All clear for the row that was the last.
    fn start_list_motion(&mut self, before: &Snapshot) {
        let epics: HashMap<&TaskId, _> = before
            .tasks
            .iter()
            .filter_map(|row| Some((&row.id, row.epic.as_ref()?)))
            .collect();
        for row in &self.snapshot.tasks {
            if let (Some(now), Some(was)) = (&row.epic, epics.get(&row.id))
                && now.total() - now.open != was.total() - was.open
            {
                self.motion.ring_changed(&row.id, was.total() - was.open);
            }
        }
        let open = before.ordered().any(|ix| {
            !before.tasks[ix].status.is_terminal() || !self.done.contains(&before.tasks[ix].id)
        });
        if open && self.all_clear() {
            self.motion.cleared();
        }
    }

    /// Keeps the ledger row selected while Recent actions still lists it.
    fn keep_log(&mut self) {
        let listed = |key: &String| self.log_runs().any(|run| run.key == *key);
        if self.snapshot.view.query != TaskQuery::RecentActions
            || !self.log.as_ref().is_some_and(listed)
        {
            self.log = None;
        }
    }

    pub fn log_runs(&self) -> impl Iterator<Item = &LedgerRun> {
        self.snapshot
            .recent
            .lines
            .iter()
            .filter_map(|line| match line {
                LedgerLine::Run(run) => Some(run),
                _ => None,
            })
    }

    /// The first ledger run in Recent actions.
    pub fn first_log(&self) -> Option<String> {
        self.log_runs().next().map(|run| run.key.clone())
    }

    /// The ledger row `delta` rows from the selected one, or the first or last
    /// when none is selected.
    pub fn neighbour_log(&self, delta: isize) -> Option<String> {
        let runs: Vec<&LedgerRun> = self.log_runs().collect();
        let last = runs.len().checked_sub(1)? as isize;
        let at = self
            .log
            .as_ref()
            .and_then(|key| runs.iter().position(|run| run.key == *key));
        let next = match at {
            Some(at) => (at as isize + delta).clamp(0, last),
            None if delta > 0 => 0,
            None => last,
        };
        Some(runs[next as usize].key.clone())
    }

    pub fn selected_log(&self) -> Option<&LedgerRun> {
        let key = self.log.as_ref()?;
        self.log_runs().find(|run| run.key == *key)
    }

    /// Keeps a series selected while the Recurring view lists any, reloading it
    /// since the write that produced this list may have changed it.
    fn keep_series(&mut self) {
        if self.snapshot.view.query != TaskQuery::Recurring {
            self.series = None;
            self.series_detail = None;
            return;
        }
        let kept = self
            .series
            .clone()
            .filter(|id| self.snapshot.series.iter().any(|row| row.id == *id));
        let next = kept.or_else(|| self.snapshot.series.first().map(|row| row.id.clone()));
        match next {
            Some(id) => self.select_series(id),
            None => {
                self.series = None;
                self.series_detail = None;
            }
        }
    }

    /// The row in a locally completed selection's place, staying on open rows.
    fn after_completion(&self, id: &TaskId, was: &[TaskId]) -> Option<TaskId> {
        let at = was.iter().position(|task| task == id)?;
        let open = |task: &&TaskId| !self.done.contains(task);
        let next = was[at + 1..].iter().find(open);
        next.or_else(|| was[..at].iter().rfind(open)).cloned()
    }

    fn take_list(&mut self, mut list: Snapshot, applied: &mut Applied) {
        let already_done = (self.selected.as_ref()).is_some_and(|id| self.done.contains(id));
        self.gather_done(&mut list);
        applied.list = list != self.snapshot;
        let completed = applied.moved.clone().filter(|id| {
            !already_done && self.selected.as_ref() == Some(id) && self.done.contains(id)
        });
        let replaced = std::mem::replace(&mut self.snapshot, list);
        if applied.moved.is_some() {
            self.start_list_motion(&replaced);
            let kept: HashSet<&TaskId> = self.snapshot.tasks.iter().map(|row| &row.id).collect();
            let gone = replaced.tasks.iter().filter(|row| !kept.contains(&row.id));
            applied.left = gone.cloned().collect();
        }
        self.prune_marks();
        self.keep_series();
        self.keep_log();
        if let Some(next) = completed.and_then(|id| self.after_completion(&id, &order(&replaced))) {
            self.select(next);
            applied.selection = true;
            return;
        }
        let kept = self
            .selected
            .clone()
            .filter(|id| self.snapshot.row(id).is_some());
        match (kept, self.selected.clone()) {
            (Some(id), _) if self.peek.is_none() => self.load_detail(id),
            (Some(_), _) => {}
            // A selected task that left moves to the row that took its place.
            (None, Some(gone)) => {
                let at = order(&replaced).iter().position(|id| *id == gone);
                let order = order(&self.snapshot);
                let next = order.get(at.unwrap_or(0).min(order.len().saturating_sub(1)));
                self.selected = None;
                self.detail = None;
                if let Some(next) = next {
                    self.select(next.clone());
                }
                applied.selection = true;
            }
            (None, None) => {
                if let Some(id) = first_row(&self.snapshot) {
                    self.select(id);
                    applied.selection = true;
                }
            }
        }
    }
}

fn order(snapshot: &Snapshot) -> Vec<TaskId> {
    snapshot
        .ordered()
        .map(|ix| snapshot.tasks[ix].id.clone())
        .collect()
}

fn first_row(snapshot: &Snapshot) -> Option<TaskId> {
    let first = snapshot.ordered().next()?;
    Some(snapshot.tasks[first].id.clone())
}

/// What failed, for a toast about user-started sync work.
fn failure_title(op: &SyncOp) -> &'static str {
    match op {
        SyncOp::Now => "Could not sync",
        SyncOp::Setup(_) | SyncOp::ResumeSetup => "Could not set up sync",
        SyncOp::Join { .. } => "Could not join sync",
        SyncOp::RemoveDevice { .. } | SyncOp::FinishRemoval => "Could not remove the device",
        SyncOp::Reset { .. } => "Could not reset sync",
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;

    use super::*;
    use crate::sync_ops::Secret;

    #[test]
    fn settings_prefetches_devices_and_keeps_them_while_refreshing() {
        let (requests, mut received) = mpsc::unbounded_channel();
        let mut session = Session::new(Snapshot::default(), requests);
        session.open_settings(SettingsTab::General);
        assert!(matches!(
            received.try_recv().unwrap().command,
            Command::LoadSettings
        ));
        assert!(
            received.try_recv().is_err(),
            "local-only settings must not fetch devices"
        );
        session.close_settings();
        session.snapshot.sync.phase = SyncPhase::SetUp;
        session.open_settings(SettingsTab::General);
        assert!(matches!(
            received.try_recv().unwrap().command,
            Command::LoadSettings
        ));
        assert!(matches!(
            received.try_recv().unwrap().command,
            Command::Sync(SyncRequest::LoadDevices)
        ));
        let list = DeviceList {
            devices: vec![crate::sync_ops::DeviceRow {
                id: Default::default(),
                label: "Laptop".to_string(),
                current: true,
            }],
            removal_unfinished: false,
        };
        session.sync_event(SyncEvent::Devices(Ok(list.clone())));
        session.open_settings(SettingsTab::Sync);
        assert_eq!(session.devices, Some(Ok(list.clone())));
        assert!(matches!(
            received.try_recv().unwrap().command,
            Command::LoadSettings
        ));
        assert!(matches!(
            received.try_recv().unwrap().command,
            Command::Sync(SyncRequest::LoadDevices)
        ));
        session.open_settings(SettingsTab::General);
        assert!(matches!(
            received.try_recv().unwrap().command,
            Command::LoadSettings
        ));
        assert!(
            received.try_recv().is_err(),
            "other tabs must not repeatedly fetch devices"
        );
        session.close_settings();
        session.open_sync();
        assert_eq!(session.devices, Some(Ok(list)));
        assert!(matches!(
            received.try_recv().unwrap().command,
            Command::Sync(SyncRequest::LoadDevices)
        ));
    }

    #[test]
    fn sync_ages_include_minutes_and_count_only_elapsed_whole_units() {
        let now = 200_000;
        for (seconds, expected) in [
            (-1, "just now"),
            (0, "just now"),
            (59, "just now"),
            (60, "1m ago"),
            (3599, "59m ago"),
            (3600, "1h ago"),
            (5400, "1h ago"),
            (86399, "23h ago"),
            (86400, "1d ago"),
            (129600, "1d ago"),
            (172800, "2d ago"),
        ] {
            assert_eq!(ago(now - seconds, now), expected, "{seconds}");
        }
    }

    fn session() -> Session {
        let (requests, received) = mpsc::unbounded_channel();
        std::mem::forget(received);
        Session::new(Snapshot::default(), requests)
    }

    #[test]
    fn gist_publication_reports_progress_copies_the_url_and_allows_retry() {
        let (requests, mut received) = mpsc::unbounded_channel();
        let mut session = Session::new(Snapshot::default(), requests);
        let task = TaskId::new();
        session.publish_gist(task.clone());
        assert_eq!(session.toast().unwrap().title, "Publishing secret gist");
        let request = received.try_recv().unwrap();
        assert!(matches!(request.command, Command::PublishGist(ref id) if id == &task));
        session.publish_gist(task.clone());
        assert!(received.try_recv().is_err());

        let url = "https://gist.example/secret".to_string();
        let applied = session.apply(Reply {
            request: request.id,
            body: ReplyBody::Gist(Ok(url.clone())),
        });
        assert_eq!(applied.copy, Some(url.clone()));
        assert_eq!(session.toast().unwrap().title, "Gist link copied");
        assert!(
            matches!(session.toast().unwrap().action.as_ref(), Some(ToastAction::Open(link)) if link == &url)
        );
        assert!(session.publishing.is_none());

        session.publish_gist(task.clone());
        let request = received.try_recv().unwrap();
        let applied = session.apply(Reply {
            request: request.id,
            body: ReplyBody::Gist(Err("GitHub is unavailable".to_string())),
        });
        assert!(applied.copy.is_none());
        assert_eq!(session.toast().unwrap().title, "Could not publish the gist");
        assert_eq!(
            session.toast().unwrap().detail.as_deref(),
            Some("GitHub is unavailable")
        );
        assert!(session.publishing.is_none());
        session.publish_gist(task);
        assert!(received.try_recv().is_ok());
    }

    #[test]
    fn task_strips_stay_hidden_in_settings_and_return_to_the_previous_view() {
        let mut session = session();
        for project in [None, Some("aven".to_string())] {
            session.snapshot.view.project = project.clone();
            for expanded in [false, true] {
                session.expanded = expanded;
                assert_eq!(session.show_task_strips(), !expanded);

                session.open_settings(SettingsTab::General);
                assert!(!session.show_task_strips());
                assert_eq!(session.snapshot.view.project, project);

                session.close_settings();
                assert_eq!(session.show_task_strips(), !expanded);
            }
        }
    }

    #[test]
    fn sync_line_reports_the_worst_state_first() {
        let mut session = session();
        assert_eq!(session.sync_line().1, "Local only");
        session.snapshot.sync.phase = SyncPhase::SetupIncomplete;
        assert_eq!(session.sync_line().0, SyncTone::Warn);
        session.snapshot.sync.phase = SyncPhase::SetUp;
        session.snapshot.sync.pending = 1;
        assert_eq!(session.sync_line().1, "1 change waiting");
        session.snapshot.sync.access_refused = true;
        assert_eq!(session.sync_line().0, SyncTone::Bad);
    }

    #[test]
    fn closing_the_dialog_forgets_a_typed_invitation() {
        let mut session = session();
        session.sync_open = true;
        session.sync_page = SyncPage::Confirm {
            kind: SyncKind::Join,
            invitation: Secret::new("AVEN:secret"),
            new_database: false,
            facts: None,
        };
        session.sync_closed();
        assert!(!session.sync_open);
        assert_eq!(session.sync_page, SyncPage::Home);
    }

    #[test]
    fn a_new_task_without_a_project_joins_the_scope_or_the_first_project() {
        let mut session = session();
        assert_eq!(session.new_task_project(), None);
        session.snapshot.projects = ["aven", "docs"]
            .map(|key| crate::adapter::NavEntry {
                name: key.to_string(),
                key: key.to_string(),
                prefix: key.to_uppercase(),
                count: 0,
            })
            .to_vec();
        assert_eq!(session.new_task_project().map(|(key, _)| key), Some("aven"));
        session.snapshot.view.project = Some("docs".to_string());
        assert_eq!(
            session.new_task_project(),
            Some(("docs", "Inferred from this view"))
        );
    }

    #[test]
    fn a_task_closed_in_place_leaves_its_group_whole() {
        let row = |title: &str, status: TaskStatus| TaskRow {
            id: TaskId::new(),
            reference: String::new(),
            project: String::new(),
            project_key: String::new(),
            title: title.to_string(),
            status,
            priority: TaskPriority::None,
            reason: None,
            blocked: false,
            recurring: false,
            series: None,
            progress: None,
            labels: Vec::new(),
            due: String::new(),
            available: String::new(),
            date_tone: crate::adapter::DateTone::Plain,
            deleted: false,
            is_epic: false,
            epic: None,
            created: None,
            updated: None,
            byline: crate::adapter::Byline {
                created_ago: String::new(),
                created_on: String::new(),
                source: None,
                updated_ago: None,
            },
            activity: Vec::new(),
        };
        let group = |name: &str, rows: Vec<usize>| Group {
            name: name.to_string(),
            hint: String::new(),
            rows,
            lane: None,
        };
        let mut list = Snapshot {
            tasks: vec![
                row("One", TaskStatus::Active),
                row("Two", TaskStatus::Done),
                row("Three", TaskStatus::Active),
                row("Four", TaskStatus::Inbox),
            ],
            groups: vec![
                group("Focus", vec![0]),
                group("Done", vec![1]),
                group("Focus", vec![2]),
                group("Triage", vec![3]),
            ],
            ..Default::default()
        };
        session().gather_done(&mut list);
        let groups: Vec<_> = (list.groups.iter())
            .map(|group| (group.name.as_str(), group.rows.clone()))
            .collect();
        assert_eq!(
            groups,
            [
                ("Focus", vec![0, 2]),
                ("Triage", vec![3]),
                ("Done", vec![1])
            ]
        );
    }

    #[test]
    fn first_task_returns_the_top_row_in_display_order() {
        let (requests, _received) = mpsc::unbounded_channel();
        let mut session = Session::new(Snapshot::default(), requests);
        assert_eq!(session.first_task(), None);

        let row = |title: &str| TaskRow {
            id: TaskId::new(),
            reference: title.to_string(),
            project: String::new(),
            project_key: "AVN".to_string(),
            title: title.to_string(),
            status: TaskStatus::Todo,
            priority: TaskPriority::None,
            reason: None,
            blocked: false,
            recurring: false,
            series: None,
            progress: None,
            labels: Vec::new(),
            due: String::new(),
            available: String::new(),
            date_tone: crate::adapter::DateTone::Plain,
            deleted: false,
            is_epic: false,
            epic: None,
            created: None,
            updated: None,
            byline: crate::adapter::Byline {
                created_ago: String::new(),
                created_on: String::new(),
                source: None,
                updated_ago: None,
            },
            activity: Vec::new(),
        };
        let first_stored = row("Stored first");
        let top_displayed = row("Displayed first");
        let expected = top_displayed.id.clone();
        session.snapshot.tasks = vec![first_stored, top_displayed];
        session.snapshot.groups = vec![
            Group {
                name: "Focus".to_string(),
                hint: String::new(),
                rows: vec![1],
                lane: None,
            },
            Group {
                name: "Todo".to_string(),
                hint: String::new(),
                rows: vec![0],
                lane: None,
            },
        ];
        assert_eq!(session.first_task(), Some(expected));
    }

    #[test]
    fn the_pulse_honours_reduced_motion() {
        let mut motion = Motion::default();
        motion.arrived(2);
        assert_eq!(motion.pulse().map(|(changes, _)| changes), Some(2));
        let mut still = Motion {
            reduced: true,
            ..Default::default()
        };
        still.arrived(2);
        assert_eq!(still.pulse(), None);
    }
}
