//! Every command the app exposes. Keys, menus and the palette all dispatch these
//! actions, so a command behaves the same however it is reached.
use aven_core::choices::TaskStatus;
use aven_host::store::TaskQuery;
use gpui::{Action, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, actions};

use crate::input;

actions!(
    aven,
    [
        Quit,
        Hide,
        HideOthers,
        ShowAll,
        CloseWindow,
        ShowWindow,
        Minimize,
        Zoom,
        ToggleFullScreen,
        OpenAbout,
        NewTask,
        ToggleSidebar,
        ToggleDetails,
        ToggleTheme,
        OpenSettings,
        CloseSettings,
        OpenSync,
        SyncNow,
        MoveDown,
        HelpPageDown,
        HelpPageUp,
        MoveUp,
        JumpToTop,
        Expand,
        Back,
        MarkDone,
        CancelTask,
        ChangeStatus,
        ChangePriority,
        EditTitle,
        RenameTask,
        EditDescription,
        EditAvailability,
        EditDue,
        ChangeProject,
        EditLabels,
        EditMetadata,
        FocusNote,
        DeleteTask,
        RestoreTask,
        AddBlocker,
        RemoveBlocker,
        AddRelated,
        JumpToBlocker,
        LaneBack,
        LaneOn,
        AllProjects,
        PickProject,
        PickWorkspace,
        ToggleLayout,
        OpenSearch,
        OpenPalette,
        OpenHelp,
        PickFilter,
        PickPriorityFilter,
        PickLabelFilter,
        PickMetadataFilter,
        CycleDeleted,
        ClearFilters,
        PickOrder,
        PickGroup,
        CopyRef,
        CopyId,
        CopyTitle,
        CopyDescription,
        CopyTitleAndDescription,
        CopyNotes,
        CopyReport,
        PasteImage,
        Dismiss,
        CreateTask,
        CreateAnother,
        ReadNotes,
        DiscardDraft,
        SuggestNext,
        SuggestPrevious,
        AcceptSuggestion,
        CloseSuggestions,
        LaunchReview,
        LaunchOther,
        NextWorkspace,
        PreviousWorkspace,
        NextField,
        PreviousField,
        ToggleSearchScope,
        FullResults,
        SaveDescription,
        Accept,
        ToggleMark,
        ExtendMarksDown,
        ExtendMarksUp,
        MarkVisible,
        ClearMarks,
        FocusChild,
        JumpToEpic,
        AddToEpic,
        NewEpic,
        CycleLifecycle,
        PublishGist,
        ReviewTasks,
        ReviewPriority,
        ReviewDefer,
        ReviewKeep,
        ReviewSkip,
        ReviewBack,
        ReviewUndo,
        ReviewExit,
        ReviewNext,
        RunToastAction,
        FocusWelcome,
        WelcomeDetails,
    ]
);

/// Shows a view of the task list.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = aven, no_json)]
pub struct ShowView(pub TaskQuery);

/// Sets a status outright, where `d` and `x` toggle.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = aven, no_json)]
pub struct SetStatus(pub TaskStatus);

/// Decides a review card with the status its key stands for.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = aven, no_json)]
pub struct ReviewDecide(pub char);

/// Every list the app can show: query, name, icon and hint.
pub const VIEWS: [(TaskQuery, &str, &str, &str); 15] = [
    (
        TaskQuery::Queue,
        "Queue",
        "icons/ic-queue.svg",
        "Open and available, most urgent first",
    ),
    (
        TaskQuery::Ready,
        "Ready",
        "icons/ic-ready.svg",
        "Unblocked and available, including Inbox and Backlog",
    ),
    (
        TaskQuery::Inbox,
        "Inbox",
        "icons/ic-inbox.svg",
        "Captured, not yet decided",
    ),
    (
        TaskQuery::Upcoming,
        "Upcoming",
        "icons/ic-upcoming.svg",
        "Deferred tasks, by when they become available",
    ),
    (
        TaskQuery::Overdue,
        "Overdue",
        "icons/ic-overdue.svg",
        "Past due and available now",
    ),
    (
        TaskQuery::Blocked,
        "Blocked",
        "icons/ic-blocked.svg",
        "Waiting on open dependencies",
    ),
    (
        TaskQuery::Epics,
        "Epics",
        "icons/ic-epics.svg",
        "Open epics. Closed ones stay under Show closed.",
    ),
    (
        TaskQuery::Recurring,
        "Recurring Tasks",
        "icons/ic-recurring.svg",
        "",
    ),
    (
        TaskQuery::Done,
        "Done",
        "icons/ic-done.svg",
        "Done and canceled, newest first",
    ),
    (TaskQuery::Open, "Open", "icons/ic-open.svg", ""),
    (TaskQuery::Backlog, "Backlog", "icons/ic-backlog.svg", ""),
    (TaskQuery::Todo, "Todo", "icons/ic-todo.svg", ""),
    (TaskQuery::Active, "Active", "icons/ic-active.svg", ""),
    (
        TaskQuery::RecentActions,
        "Recent actions",
        "icons/ic-recent.svg",
        "",
    ),
    (
        TaskQuery::Conflicts,
        "Conflicts",
        "icons/ic-conflicts.svg",
        "Fields that differ between devices",
    ),
];

/// The keys no setting changes: the system's and the window's, and those of
/// dialogs, the composer, the launcher, reviews and the welcome page.
pub fn fixed_key_bindings() -> Vec<KeyBinding> {
    let settings = Some("Settings && !TextInput && !Overlay");
    let review = Some("Review && !TextInput && !Overlay");
    let dialog = Some("Dialog");
    let composer = Some("Composer");
    let composer_field = Some("Composer > TextInput");
    let suggesting = Some("Suggesting > TextInput");
    let search = Some("Search > TextInput");
    let welcome = Some("Welcome && !TextInput && !Overlay");
    vec![
        KeyBinding::new(secondary!("q"), Quit, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-h", Hide, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-m", Minimize, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
        #[cfg(target_os = "linux")]
        KeyBinding::new("f11", ToggleFullScreen, None),
        KeyBinding::new(secondary!("w"), CloseWindow, None),
        KeyBinding::new("escape", CloseSettings, settings),
        KeyBinding::new("t", ReviewDecide('t'), review),
        KeyBinding::new("b", ReviewDecide('b'), review),
        KeyBinding::new("a", ReviewDecide('a'), review),
        KeyBinding::new("d", ReviewDecide('d'), review),
        KeyBinding::new("x", ReviewDecide('x'), review),
        KeyBinding::new("k", ReviewKeep, review),
        KeyBinding::new("p", ReviewBack, review),
        KeyBinding::new("u", ReviewUndo, review),
        KeyBinding::new("space", ReviewSkip, review),
        KeyBinding::new("escape", ReviewExit, review),
        KeyBinding::new("enter", ReviewNext, review),
        KeyBinding::new("!", ReviewPriority, review),
        KeyBinding::new("shift-1", ReviewPriority, review),
        KeyBinding::new("e", ReviewDefer, review),
        KeyBinding::new(secondary!("enter"), CreateTask, composer),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-enter", CreateTask, composer),
        KeyBinding::new("ctrl-s", CreateTask, composer),
        KeyBinding::new("ctrl-g", CreateAnother, composer),
        KeyBinding::new(secondary!("shift-backspace"), DiscardDraft, composer),
        KeyBinding::new("ctrl-n", ReadNotes, composer_field),
        KeyBinding::new("down", SuggestNext, suggesting),
        KeyBinding::new("up", SuggestPrevious, suggesting),
        KeyBinding::new("tab", AcceptSuggestion, suggesting),
        KeyBinding::new("enter", AcceptSuggestion, suggesting),
        KeyBinding::new("escape", CloseSuggestions, suggesting),
        KeyBinding::new(secondary!("enter"), LaunchReview, Some("Launcher")),
        KeyBinding::new("alt-enter", LaunchOther, Some("Launcher")),
        KeyBinding::new("tab", NextWorkspace, Some("Launcher && !Suggesting")),
        KeyBinding::new(
            "shift-tab",
            PreviousWorkspace,
            Some("Launcher && !Suggesting"),
        ),
        KeyBinding::new("ctrl-s", ToggleSearchScope, Some("Search")),
        KeyBinding::new("shift-enter", FullResults, search),
        KeyBinding::new(
            secondary!("enter"),
            SaveDescription,
            Some("BodyEditor > TextInput"),
        ),
        KeyBinding::new("escape", Dismiss, dialog),
        KeyBinding::new("j", MoveDown, Some("Dialog && Help")),
        KeyBinding::new("k", MoveUp, Some("Dialog && Help")),
        KeyBinding::new("down", MoveDown, Some("Dialog && Help")),
        KeyBinding::new("up", MoveUp, Some("Dialog && Help")),
        KeyBinding::new("pagedown", HelpPageDown, Some("Dialog && Help")),
        KeyBinding::new("pageup", HelpPageUp, Some("Dialog && Help")),
        KeyBinding::new("j", MoveDown, Some("Dialog && Notes")),
        KeyBinding::new("k", MoveUp, Some("Dialog && Notes")),
        KeyBinding::new("down", MoveDown, Some("Dialog && Notes")),
        KeyBinding::new("up", MoveUp, Some("Dialog && Notes")),
        KeyBinding::new("pagedown", HelpPageDown, Some("Dialog && Notes")),
        KeyBinding::new("pageup", HelpPageUp, Some("Dialog && Notes")),
        KeyBinding::new("enter", Accept, Some("Dialog && !TextInput")),
        KeyBinding::new("tab", NextField, dialog),
        KeyBinding::new("shift-tab", PreviousField, dialog),
        KeyBinding::new("a", FocusWelcome, welcome),
        KeyBinding::new("/", FocusWelcome, welcome),
        KeyBinding::new(
            secondary!("enter"),
            WelcomeDetails,
            Some("WelcomeInput > TextInput"),
        ),
    ]
}

pub fn menus() -> Vec<Menu> {
    vec![
        Menu::new("Aven").items([
            MenuItem::action("About Aven", OpenAbout),
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide Aven", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Aven", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Task", NewTask),
            MenuItem::action("New Epic", NewEpic),
            MenuItem::action("Review Tasks", ReviewTasks),
            MenuItem::separator(),
            MenuItem::action("Sync Now", SyncNow),
            MenuItem::action("Sync…", OpenSync),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::action("Emoji & Symbols", input::ShowCharacterPalette),
        ]),
        Menu::new("View").items(
            VIEWS
                .iter()
                .map(|view| MenuItem::action(view.1, ShowView(view.0)))
                .chain([
                    MenuItem::separator(),
                    MenuItem::action("List or Columns", ToggleLayout),
                    MenuItem::action("Toggle Sidebar", ToggleSidebar),
                    MenuItem::action("Toggle Details", ToggleDetails),
                    MenuItem::action("Toggle Theme", ToggleTheme),
                    MenuItem::separator(),
                    MenuItem::action("Toggle Full Screen", ToggleFullScreen),
                ]),
        ),
        Menu::new("Task").items([
            MenuItem::action("Expand", Expand),
            MenuItem::action("Mark Done", MarkDone),
            MenuItem::action("Cancel Task", CancelTask),
            MenuItem::separator(),
            MenuItem::action("Status…", ChangeStatus),
            MenuItem::action("Priority…", ChangePriority),
            MenuItem::action("Schedule…", EditAvailability),
            MenuItem::action("Due Date…", EditDue),
            MenuItem::action("Labels…", EditLabels),
            MenuItem::action("Metadata…", EditMetadata),
            MenuItem::action("Move to Project…", ChangeProject),
            MenuItem::action("Edit Title", EditTitle),
            MenuItem::action("Edit Description", EditDescription),
            MenuItem::action("Add Note", FocusNote),
            MenuItem::separator(),
            MenuItem::action("Add Blocker…", AddBlocker),
            MenuItem::action("Remove Blocker…", RemoveBlocker),
            MenuItem::action("Add Related…", AddRelated),
            MenuItem::action("Jump to Blocker", JumpToBlocker),
            MenuItem::action("Jump to Epic", JumpToEpic),
            MenuItem::separator(),
            MenuItem::action("Copy Ref", CopyRef),
            MenuItem::action("Copy ID", CopyId),
            MenuItem::action("Copy Title", CopyTitle),
            MenuItem::action("Copy Description", CopyDescription),
            MenuItem::action("Copy Notes", CopyNotes),
            MenuItem::action("Copy Task as Markdown", CopyReport),
            MenuItem::action("Publish as Secret Gist…", PublishGist),
            MenuItem::separator(),
            MenuItem::action("Add to Epic…", AddToEpic),
            MenuItem::action("Mark All Visible", MarkVisible),
            MenuItem::action("Clear Marks", ClearMarks),
            MenuItem::separator(),
            MenuItem::action("Delete", DeleteTask),
            MenuItem::action("Restore", RestoreTask),
        ]),
        Menu::new("Find").items([
            MenuItem::action("Search…", OpenSearch),
            MenuItem::action("Commands…", OpenPalette),
            MenuItem::action("Filter…", PickFilter),
            MenuItem::action("Order…", PickOrder),
            MenuItem::action("Group…", PickGroup),
            MenuItem::action("Clear Filters", ClearFilters),
            MenuItem::separator(),
            MenuItem::action("Project…", PickProject),
            MenuItem::action("All Projects", AllProjects),
            MenuItem::action("Workspace…", PickWorkspace),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
            MenuItem::separator(),
            MenuItem::action("Show Aven", ShowWindow),
        ]),
        Menu::new("Help").items([MenuItem::action("Keyboard Shortcuts", OpenHelp)]),
    ]
}
