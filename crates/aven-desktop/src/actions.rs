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

/// Every list the app can show: key, name, icon, chord key and hint.
pub const VIEWS: [(TaskQuery, &str, &str, &str, &str); 15] = [
    (
        TaskQuery::Queue,
        "Queue",
        "icons/ic-queue.svg",
        "v q",
        "Open and available, most urgent first",
    ),
    (
        TaskQuery::Ready,
        "Ready",
        "icons/ic-ready.svg",
        "v y",
        "Unblocked and available, including Inbox and Backlog",
    ),
    (
        TaskQuery::Inbox,
        "Inbox",
        "icons/ic-inbox.svg",
        "v i",
        "Captured, not yet decided",
    ),
    (
        TaskQuery::Upcoming,
        "Upcoming",
        "icons/ic-upcoming.svg",
        "v p",
        "Deferred tasks, by when they become available",
    ),
    (
        TaskQuery::Overdue,
        "Overdue",
        "icons/ic-overdue.svg",
        "v x",
        "Past due and available now",
    ),
    (
        TaskQuery::Blocked,
        "Blocked",
        "icons/ic-blocked.svg",
        "v k",
        "Waiting on open dependencies",
    ),
    (
        TaskQuery::Epics,
        "Epics",
        "icons/ic-epics.svg",
        "v e",
        "Open epics. Closed ones stay under Show closed.",
    ),
    (
        TaskQuery::Recurring,
        "Recurring Tasks",
        "icons/ic-recurring.svg",
        "v u",
        "",
    ),
    (
        TaskQuery::Done,
        "Done",
        "icons/ic-done.svg",
        "v d",
        "Done and canceled, newest first",
    ),
    (TaskQuery::Open, "Open", "icons/ic-open.svg", "v o", ""),
    (
        TaskQuery::Backlog,
        "Backlog",
        "icons/ic-backlog.svg",
        "v b",
        "",
    ),
    (TaskQuery::Todo, "Todo", "icons/ic-todo.svg", "v t", ""),
    (
        TaskQuery::Active,
        "Active",
        "icons/ic-active.svg",
        "v a",
        "",
    ),
    (
        TaskQuery::RecentActions,
        "Recent actions",
        "icons/ic-recent.svg",
        "v r",
        "",
    ),
    (
        TaskQuery::Conflicts,
        "Conflicts",
        "icons/ic-conflicts.svg",
        "v c",
        "Fields that differ between devices",
    ),
];

/// What each chord's second key does, for the hint bar.
pub const CHORDS: [(&str, &[(&str, &str)]); 6] = [
    (
        "g",
        &[
            ("g", "Top"),
            ("a", "All projects"),
            ("p", "Project"),
            ("w", "Workspace"),
            ("d", "Inspector"),
            ("b", "Sidebar"),
            ("B", "Jump to blocker"),
            ("e", "Jump to epic"),
        ],
    ),
    (
        "v",
        &[
            ("q", "Queue"),
            ("y", "Ready"),
            ("k", "Blocked"),
            ("x", "Overdue"),
            ("o", "Open"),
            ("i", "Inbox"),
            ("b", "Backlog"),
            ("t", "Todo"),
            ("a", "Active"),
            ("d", "Done"),
            ("c", "Conflicts"),
            ("e", "Epics"),
            ("u", "Recurring Tasks"),
            ("r", "Recent actions"),
            ("p", "Upcoming"),
            ("s", "Search results"),
            ("l", "List or columns"),
            ("g", "Group"),
        ],
    ),
    (
        "f",
        &[
            ("l", "Label"),
            ("p", "Priority"),
            ("m", "Metadata"),
            ("x", "Deleted"),
            ("r", "Recurring state"),
            ("c", "Clear"),
        ],
    ),
    (
        "e",
        &[
            ("t", "Title"),
            ("d", "Description"),
            ("j", "Project"),
            ("p", "Priority"),
            ("a", "Availability"),
            ("u", "Due date"),
            ("l", "Labels"),
            ("m", "Metadata"),
        ],
    ),
    (
        "t",
        &[
            ("i", "Inbox"),
            ("b", "Backlog"),
            ("t", "Todo"),
            ("a", "Active"),
            ("d", "Done"),
            ("x", "Canceled"),
            ("D", "Delete"),
            ("R", "Restore"),
            ("B", "Blockers"),
            ("U", "Remove blocker"),
            ("l", "Related"),
            ("c", "Epic"),
            ("V", "Mark visible"),
            ("C", "Clear marks"),
            ("g", "Gist"),
        ],
    ),
    (
        "y",
        &[
            ("r", "Ref"),
            ("i", "ID"),
            ("t", "Title"),
            ("d", "Description"),
            ("a", "Title and description"),
            ("n", "Notes"),
            ("m", "Markdown"),
        ],
    ),
];

pub fn key_bindings() -> Vec<KeyBinding> {
    let main = Some("Aven && !TextInput && !Overlay && !Review && !Settings");
    let settings = Some("Settings && !TextInput && !Overlay");
    let anywhere = Some("Aven && !TextInput && !Overlay && !Review");
    let review = Some("Review && !TextInput && !Overlay");
    let dialog = Some("Dialog");
    let composer = Some("Composer");
    let composer_field = Some("Composer > TextInput");
    let suggesting = Some("Suggesting > TextInput");
    let search = Some("Search > TextInput");
    let welcome = Some("Welcome && !TextInput && !Overlay");
    let mut bindings = vec![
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
        KeyBinding::new(secondary!("n"), NewTask, None),
        KeyBinding::new(secondary!("k"), OpenPalette, Some("Aven && !Overlay")),
        KeyBinding::new("a", NewTask, main),
        KeyBinding::new("shift-s", SyncNow, anywhere),
        KeyBinding::new(secondary!(","), OpenSettings, Some("Aven && !Overlay")),
        KeyBinding::new("escape", CloseSettings, settings),
        KeyBinding::new("j", MoveDown, main),
        KeyBinding::new("k", MoveUp, main),
        KeyBinding::new("down", MoveDown, main),
        KeyBinding::new("up", MoveUp, main),
        KeyBinding::new("]", MoveDown, main),
        KeyBinding::new("[", MoveUp, main),
        KeyBinding::new("enter", Expand, main),
        KeyBinding::new("escape", Back, main),
        KeyBinding::new("d", MarkDone, main),
        KeyBinding::new("x", CancelTask, main),
        KeyBinding::new("s", ChangeStatus, main),
        KeyBinding::new("!", ChangePriority, main),
        KeyBinding::new("shift-1", ChangePriority, main),
        KeyBinding::new("n", FocusNote, main),
        KeyBinding::new("u", input::Undo, main),
        KeyBinding::new(secondary!("z"), input::Undo, main),
        KeyBinding::new(secondary!("v"), PasteImage, main),
        KeyBinding::new("space", ToggleMark, main),
        KeyBinding::new("J", ExtendMarksDown, main),
        KeyBinding::new("shift-j", ExtendMarksDown, main),
        KeyBinding::new("K", ExtendMarksUp, main),
        KeyBinding::new("shift-k", ExtendMarksUp, main),
        KeyBinding::new("c", FocusChild, main),
        KeyBinding::new("o", PickOrder, main),
        KeyBinding::new("/", OpenSearch, main),
        KeyBinding::new(":", OpenPalette, main),
        KeyBinding::new("shift-;", OpenPalette, main),
        KeyBinding::new("?", OpenHelp, main),
        KeyBinding::new("shift-/", OpenHelp, main),
        KeyBinding::new("<", LaneBack, main),
        KeyBinding::new("shift-,", LaneBack, main),
        KeyBinding::new(">", LaneOn, main),
        KeyBinding::new("shift-.", LaneOn, main),
        KeyBinding::new("e t", EditTitle, main),
        KeyBinding::new("e d", EditDescription, main),
        KeyBinding::new("e j", ChangeProject, main),
        KeyBinding::new("e p", ChangePriority, main),
        KeyBinding::new("e a", EditAvailability, main),
        KeyBinding::new("e u", EditDue, main),
        KeyBinding::new("e l", EditLabels, main),
        KeyBinding::new("e m", EditMetadata, main),
        KeyBinding::new("t i", SetStatus(TaskStatus::Inbox), main),
        KeyBinding::new("t b", SetStatus(TaskStatus::Backlog), main),
        KeyBinding::new("t t", SetStatus(TaskStatus::Todo), main),
        KeyBinding::new("t a", SetStatus(TaskStatus::Active), main),
        KeyBinding::new("t d", SetStatus(TaskStatus::Done), main),
        KeyBinding::new("t x", SetStatus(TaskStatus::Canceled), main),
        KeyBinding::new("t shift-d", DeleteTask, main),
        KeyBinding::new("t shift-r", RestoreTask, main),
        KeyBinding::new("t shift-b", AddBlocker, main),
        KeyBinding::new("t shift-u", RemoveBlocker, main),
        KeyBinding::new("t l", AddRelated, main),
        KeyBinding::new("t c", AddToEpic, main),
        KeyBinding::new("t shift-v", MarkVisible, main),
        KeyBinding::new("t shift-c", ClearMarks, main),
        KeyBinding::new("t g", PublishGist, main),
        KeyBinding::new("g g", JumpToTop, main),
        KeyBinding::new("g a", AllProjects, main),
        KeyBinding::new("g p", PickProject, main),
        KeyBinding::new("g w", PickWorkspace, main),
        KeyBinding::new("g b", ToggleSidebar, main),
        KeyBinding::new("g d", ToggleDetails, main),
        KeyBinding::new("g shift-b", JumpToBlocker, main),
        KeyBinding::new("g e", JumpToEpic, main),
        KeyBinding::new("v l", ToggleLayout, main),
        KeyBinding::new("v g", PickGroup, main),
        KeyBinding::new("v s", ShowView(TaskQuery::Search), main),
        KeyBinding::new("f l", PickLabelFilter, main),
        KeyBinding::new("f p", PickPriorityFilter, main),
        KeyBinding::new("f m", PickMetadataFilter, main),
        KeyBinding::new("f x", CycleDeleted, main),
        KeyBinding::new("f r", CycleLifecycle, main),
        KeyBinding::new("f c", ClearFilters, main),
        KeyBinding::new("y r", CopyRef, main),
        KeyBinding::new("y i", CopyId, main),
        KeyBinding::new("y t", CopyTitle, main),
        KeyBinding::new("y d", CopyDescription, main),
        KeyBinding::new("y a", CopyTitleAndDescription, main),
        KeyBinding::new("y n", CopyNotes, main),
        KeyBinding::new("y m", CopyReport, main),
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
        KeyBinding::new("!", ChangePriority, review),
        KeyBinding::new("shift-1", ChangePriority, review),
        KeyBinding::new("e", EditAvailability, review),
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
        KeyBinding::new(
            secondary!("enter"),
            RunToastAction,
            Some("Aven && !TextInput && !Overlay"),
        ),
        KeyBinding::new("enter", Accept, Some("Dialog && !TextInput")),
        KeyBinding::new("tab", NextField, dialog),
        KeyBinding::new("shift-tab", PreviousField, dialog),
        KeyBinding::new("a", FocusWelcome, welcome),
        KeyBinding::new("/", FocusWelcome, welcome),
        KeyBinding::new("?", OpenHelp, welcome),
        KeyBinding::new("shift-/", OpenHelp, welcome),
        KeyBinding::new(
            secondary!("enter"),
            WelcomeDetails,
            Some("WelcomeInput > TextInput"),
        ),
    ];
    for (query, _, _, key, _) in VIEWS {
        bindings.push(KeyBinding::new(key, ShowView(query), main));
    }
    bindings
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

#[cfg(test)]
mod tests {
    use std::any::TypeId;

    #[test]
    fn gg_chord_binds_to_jump_to_top() {
        let bindings = super::key_bindings();
        assert!(bindings.iter().any(|binding| {
            binding.action().type_id() == TypeId::of::<super::JumpToTop>()
                && binding
                    .keystrokes()
                    .iter()
                    .map(|key| key.inner().key.as_str())
                    .eq(["g", "g"])
        }));
    }

    /// Super belongs to the desktop on Linux.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_bindings_leave_super_to_the_desktop() {
        for binding in crate::input::key_bindings()
            .into_iter()
            .chain(super::key_bindings())
        {
            let keys = binding.keystrokes();
            assert!(
                keys.iter().all(|key| !key.inner().modifiers.platform),
                "{keys:?}"
            );
        }
    }
}
