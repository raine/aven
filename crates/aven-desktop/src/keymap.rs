//! The commands whose keys can change, and the keys in effect for them. Key
//! bindings, chord hints, help, menus and every key shown beside a control come
//! from here. Keys with one fixed meaning are in `actions::fixed_key_bindings`
//! and `input::key_bindings`.
use std::rc::Rc;

use aven_core::choices::TaskStatus;
use aven_host::store::TaskQuery;
use gpui::{
    Action, App, Global, KeyBinding, KeyBindingContextPredicate, KeyDownEvent, KeybindingKeystroke,
    Keystroke, Modifiers, OperatingSystem, SharedString, Window,
};

use crate::actions::*;
use crate::input;

mod remap;

const OS: OperatingSystem = by_platform!(OperatingSystem::Mac, OperatingSystem::Linux);

/// Symbols some layouts report as Shift and another key.
const SHIFTED: [(&str, &str); 5] = [("!", "1"), (":", ";"), ("?", "/"), ("<", ","), (">", ".")];

/// The keys that go by a name, besides the function keys.
const NAMED: [&str; 15] = [
    "enter",
    "escape",
    "tab",
    "space",
    "backspace",
    "delete",
    "insert",
    "home",
    "end",
    "pageup",
    "pagedown",
    "up",
    "down",
    "left",
    "right",
];

const LIST: &str = "Aven && !TextInput && !Overlay && !Review && !Settings";

/// One keystroke, or several typed in a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key(Vec<Keystroke>);

impl Key {
    /// Reads keys such as `cmd-shift-p`, `t D` and `?`. Two spellings of one key
    /// are equal, as `t shift-d` is to `t D` and `shift-1` to `!`.
    pub fn parse(text: &str) -> Option<Self> {
        let strokes = text
            .split_whitespace()
            .map(stroke)
            .collect::<Option<Vec<_>>>()?;
        (!strokes.is_empty()).then_some(Self(strokes))
    }

    /// The key as shown to the user, such as `⇧⌘P`, `Ctrl+Shift+P` or `t D`.
    pub fn label(&self) -> String {
        label(&self.0)
    }

    /// Whether the key has a use in a text field, unlike Cmd+K or F1.
    fn types(&self) -> bool {
        let Keystroke { modifiers, key, .. } = &self.0[0];
        !modifiers.platform && !modifiers.control && !is_function_key(key)
    }

    /// The spellings to bind, so that the key works on every layout.
    fn spellings(&self) -> Vec<String> {
        let spell = |shifted: bool| {
            let strokes = self.0.iter().map(|stroke| {
                let pair = SHIFTED.iter().find(|(symbol, _)| *symbol == stroke.key);
                match pair.filter(|_| shifted && stroke.modifiers == Modifiers::none()) {
                    Some((_, base)) => format!("shift-{base}"),
                    None => stroke.unparse(OS),
                }
            });
            strokes.collect::<Vec<_>>().join(" ")
        };
        let mut spellings = vec![spell(false), spell(true)];
        spellings.dedup();
        spellings
    }

    /// What is left to type after `typed`, if this key starts with it.
    fn rest(&self, typed: &[Keystroke]) -> Option<&[Keystroke]> {
        let (start, rest) = self.0.split_at_checked(typed.len())?;
        let mut pairs = typed.iter().zip(start);
        let matches = pairs.all(|(typed, stroke)| {
            symbol(typed.clone()).should_match(&KeybindingKeystroke::from_keystroke(stroke.clone()))
        });
        (matches && !rest.is_empty()).then_some(rest)
    }
}

fn is_function_key(key: &str) -> bool {
    (1..=24).any(|number| key == format!("f{number}"))
}

/// Reads one keystroke. GPUI takes any word for the name of a key, so the name
/// and the modifiers are checked here.
fn stroke(text: &str) -> Option<Keystroke> {
    let start = match text.strip_suffix('-') {
        Some(before) => before.len(),
        None => text.rfind('-').map_or(0, |dash| dash + 1),
    };
    let (held, key) = text.split_at(start);
    let key = key.to_ascii_lowercase();
    let known = key.chars().count() == 1 || NAMED.contains(&&*key) || is_function_key(&key);
    let modifier = |name: &str| {
        let names = ["cmd", "ctrl", "alt", "shift"];
        names.iter().any(|known| name.eq_ignore_ascii_case(known))
    };
    let held = held.is_empty() || held.strip_suffix('-')?.split('-').all(modifier);
    if !known || !held {
        return None;
    }
    Keystroke::parse_with_os(text, OS).ok().map(symbol)
}

/// The keystroke with Shift and a key written as the symbol they stand for.
fn symbol(mut stroke: Keystroke) -> Keystroke {
    let pair = SHIFTED.iter().find(|(_, base)| *base == stroke.key);
    if let Some((symbol, _)) = pair.filter(|_| stroke.modifiers == Modifiers::shift()) {
        stroke.key = symbol.to_string();
        stroke.modifiers = Modifiers::none();
    }
    stroke
}

/// How keystrokes are shown to the user.
pub fn label(strokes: &[Keystroke]) -> String {
    let strokes: Vec<String> = strokes.iter().map(stroke_label).collect();
    strokes.join(" ")
}

fn stroke_label(stroke: &Keystroke) -> String {
    let Keystroke { modifiers, key, .. } = stroke;
    let letter = key.chars().count() == 1;
    let alone = !modifiers.platform && !modifiers.control && !modifiers.alt;
    if letter && alone {
        return if modifiers.shift {
            key.to_uppercase()
        } else {
            key.clone()
        };
    }
    let key = match key.as_str() {
        "enter" => "↩".to_string(),
        "escape" => "Esc".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        "backspace" => by_platform!("⌫", "Backspace").to_string(),
        "delete" => by_platform!("⌦", "Delete").to_string(),
        "pageup" => "PgUp".to_string(),
        "pagedown" => "PgDn".to_string(),
        key => {
            let mut letters = key.chars();
            let first = letters.next().into_iter().flat_map(char::to_uppercase);
            first.chain(letters).collect()
        }
    };
    let names = by_platform!(["⌃", "⌥", "⇧", "⌘"], ["Ctrl+", "Alt+", "Shift+", "Super+"]);
    let held = [
        modifiers.control,
        modifiers.alt,
        modifiers.shift,
        modifiers.platform,
    ];
    let held = names.into_iter().zip(held).filter(|(_, held)| *held);
    held.map(|(name, _)| name).collect::<String>() + &key
}

/// Where a command's keys work. Keys that type never work in a text field.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The task list, columns and an open task.
    List,
    /// The list and Settings.
    Page,
    /// The list, Settings and reviews.
    Toast,
    /// Everything but dialogs and menus.
    Window,
    /// The same, and the welcome page.
    Help,
    /// Everywhere.
    App,
}

impl Place {
    fn context(self, key: &Key) -> &'static str {
        // Elsewhere the start of a sequence could be a fixed key, which would
        // then wait for the next key.
        if key.0.len() > 1 {
            return LIST;
        }
        match self {
            Self::List => LIST,
            Self::Page => "Aven && !TextInput && !Overlay && !Review",
            Self::Toast => "Aven && !TextInput && !Overlay",
            Self::Help if key.types() => {
                "(Aven && !TextInput && !Overlay && !Review && !Settings) \
                 || (Welcome && !TextInput && !Overlay)"
            }
            Self::Help => "(Aven || Welcome) && !Overlay",
            Self::Window | Self::App if key.types() => LIST,
            Self::Window => "Aven && !Overlay",
            // True in every context of this app. GPUI's macOS menu bar shows a
            // binding that applies in Zed's `Workspace`, or that has no
            // context, before an action's first binding.
            Self::App => "!Workspace",
        }
    }

    /// Whether a shortcut works while a text field has focus.
    fn covers_text(self) -> bool {
        matches!(self, Self::Window | Self::Help | Self::App)
    }
}

#[derive(Clone)]
pub struct Command {
    /// What config calls the command. The TUI's name where it has the same one.
    pub name: &'static str,
    /// What the chord hints call it.
    label: &'static str,
    action: Rc<dyn Action>,
    place: Place,
    /// The first is the one shown where there is room for one. The macOS menu
    /// bar shows an action's first binding too.
    pub keys: Vec<Key>,
}

impl Command {
    fn shown(&self) -> Option<SharedString> {
        self.keys.first().map(|key| key.label().into())
    }

    fn at(self, place: Place) -> Self {
        Self { place, ..self }
    }
}

fn command(name: &'static str, label: &'static str, action: impl Action, keys: &[&str]) -> Command {
    let keys = keys.iter().filter(|key| !key.is_empty());
    Command {
        name,
        label,
        action: Rc::new(action),
        place: Place::List,
        keys: keys
            .map(|key| Key::parse(key).expect("a default key parses"))
            .collect(),
    }
}

/// Every command whose keys can change, with its default keys: shortcuts in the
/// style of other desktop apps, then letters and sequences. The chord hints list
/// commands in this order.
fn defaults() -> Vec<Command> {
    use TaskQuery as Q;
    let view = |name, query, keys: &[&str]| {
        command(
            name,
            crate::commands::view_name(query),
            ShowView(query),
            keys,
        )
    };
    let status = |name, label, status, keys: &[&str]| command(name, label, SetStatus(status), keys);
    vec![
        // Shortcuts and single keys
        command("add-task", "New task", NewTask, &[secondary!("n"), "a"]).at(Place::App),
        command("search", "Search", OpenSearch, &[secondary!("f"), "/"]),
        command("command", "Commands", OpenPalette, &[secondary!("k"), ":"]).at(Place::Window),
        command("settings", "Settings", OpenSettings, &[secondary!(",")]).at(Place::Window),
        command("help", "Help", OpenHelp, &[by_platform!("", "f1"), "?"]).at(Place::Help),
        command("sync-now", "Sync now", SyncNow, &[secondary!("r"), "S"]).at(Place::Page),
        command("sync", "Sync", OpenSync, &[]),
        command("toggle-theme", "Theme", ToggleTheme, &[]),
        command(
            "toast-action",
            "Toast action",
            RunToastAction,
            &[secondary!("enter")],
        )
        .at(Place::Toast),
        command("undo", "Undo", input::Undo, &[secondary!("z"), "u"]),
        command("move-down", "Next", MoveDown, &["j", "down", "]"]),
        command("move-up", "Previous", MoveUp, &["k", "up", "["]),
        command("detail", "Expand", Expand, &["enter"]),
        command("close", "Close", Back, &["escape"]),
        command("toggle-done", "Done", MarkDone, &[secondary!("d"), "d"]),
        command("toggle-canceled", "Canceled", CancelTask, &["x"]),
        command("status-picker", "Status", ChangeStatus, &["s"]),
        command("add-note", "Note", FocusNote, &["n"]),
        command("paste-image", "Paste image", PasteImage, &[secondary!("v")]),
        command("toggle-mark", "Mark", ToggleMark, &["space"]),
        command("extend-marks-down", "Mark next", ExtendMarksDown, &["J"]),
        command("extend-marks-up", "Mark previous", ExtendMarksUp, &["K"]),
        command("focus-epic-tasks", "Epic tasks", FocusChild, &["c"]),
        command("order-picker", "Order", PickOrder, &["o"]),
        command("move-column-left", "Previous lane", LaneBack, &["<"]),
        command("move-column-right", "Next lane", LaneOn, &[">"]),
        command(
            "filter-picker",
            "Filter",
            PickFilter,
            &[secondary!("shift-f")],
        ),
        command("add-epic", "New epic", NewEpic, &[]),
        command("triage", "Review tasks", ReviewTasks, &[]),
        // g
        command("first", "Top", JumpToTop, &["g g"]),
        command("scope-all", "All projects", AllProjects, &["g a"]),
        command(
            "scope-project",
            "Project",
            PickProject,
            &[secondary!("p"), "g p"],
        ),
        command("workspace-switch", "Workspace", PickWorkspace, &["g w"]),
        command(
            "toggle-inspector",
            "Inspector",
            ToggleDetails,
            &[secondary!("i"), "g d"],
        ),
        command(
            "toggle-sidebar",
            "Sidebar",
            ToggleSidebar,
            &[secondary!("b"), "g b"],
        ),
        command("go-to-blocker", "Jump to blocker", JumpToBlocker, &["g B"]),
        command("go-to-epic", "Jump to epic", JumpToEpic, &["g e"]),
        // v. The digits stay with their views however the sidebar is ordered.
        view("view-queue", Q::Queue, &[secondary!("1"), "v q"]),
        view("view-ready", Q::Ready, &[secondary!("2"), "v y"]),
        view("view-blocked", Q::Blocked, &[secondary!("6"), "v k"]),
        view("view-overdue", Q::Overdue, &[secondary!("5"), "v x"]),
        view("view-open", Q::Open, &["v o"]),
        view("view-inbox", Q::Inbox, &[secondary!("3"), "v i"]),
        view("view-backlog", Q::Backlog, &["v b"]),
        view("view-todo", Q::Todo, &["v t"]),
        view("view-active", Q::Active, &["v a"]),
        view("view-done", Q::Done, &[secondary!("9"), "v d"]),
        view("view-conflicts", Q::Conflicts, &["v c"]),
        view("view-epics", Q::Epics, &[secondary!("7"), "v e"]),
        view("view-recurring", Q::Recurring, &[secondary!("8"), "v u"]),
        view("view-recent", Q::RecentActions, &["v r"]),
        view("view-upcoming", Q::Upcoming, &[secondary!("4"), "v p"]),
        view("view-search", Q::Search, &["v s"]),
        command("layout-toggle", "List or columns", ToggleLayout, &["v l"]),
        command("group-picker", "Group", PickGroup, &["v g"]),
        // f
        command("filter-label", "Label", PickLabelFilter, &["f l"]),
        command("filter-priority", "Priority", PickPriorityFilter, &["f p"]),
        command("filter-metadata", "Metadata", PickMetadataFilter, &["f m"]),
        command("filter-deleted", "Deleted", CycleDeleted, &["f x"]),
        command(
            "filter-recurring-lifecycle",
            "Recurring state",
            CycleLifecycle,
            &["f r"],
        ),
        command("filter-clear", "Clear", ClearFilters, &["f c"]),
        // e
        command(
            "edit-title",
            "Title",
            EditTitle,
            &[by_platform!("", "f2"), "e t"],
        ),
        command("edit-description", "Description", EditDescription, &["e d"]),
        command(
            "edit-project",
            "Project",
            ChangeProject,
            &[secondary!("shift-p"), "e j"],
        ),
        command("edit-priority", "Priority", ChangePriority, &["!", "e p"]),
        command(
            "edit-availability",
            "Availability",
            EditAvailability,
            &["e a"],
        ),
        command("edit-due", "Due date", EditDue, &["e u"]),
        command("edit-labels", "Labels", EditLabels, &["e l"]),
        command("edit-metadata", "Metadata", EditMetadata, &["e m"]),
        // t
        status("status-inbox", "Inbox", TaskStatus::Inbox, &["t i"]),
        status("status-backlog", "Backlog", TaskStatus::Backlog, &["t b"]),
        status("status-todo", "Todo", TaskStatus::Todo, &["t t"]),
        status("status-active", "Active", TaskStatus::Active, &["t a"]),
        status("status-done", "Done", TaskStatus::Done, &["t d"]),
        status(
            "status-canceled",
            "Canceled",
            TaskStatus::Canceled,
            &["t x"],
        ),
        command(
            "delete",
            "Delete",
            DeleteTask,
            &[by_platform!("cmd-backspace", "delete"), "t D"],
        ),
        command("restore", "Restore", RestoreTask, &["t R"]),
        command("add-dependency", "Blockers", AddBlocker, &["t B"]),
        command(
            "remove-dependency",
            "Remove blocker",
            RemoveBlocker,
            &["t U"],
        ),
        command("add-related", "Related", AddRelated, &["t l"]),
        command("add-to-epic", "Epic", AddToEpic, &["t c"]),
        command("toggle-mark-all", "Mark visible", MarkVisible, &["t V"]),
        command("clear-marks", "Clear marks", ClearMarks, &["t C"]),
        command("create-gist", "Gist", PublishGist, &["t g"]),
        // y
        command(
            "copy-task",
            "Ref and title",
            input::Copy,
            &[secondary!("c")],
        ),
        command("copy-ref", "Ref", CopyRef, &["y r"]),
        command("copy-id", "ID", CopyId, &["y i"]),
        command("copy-title", "Title", CopyTitle, &["y t"]),
        command("copy-description", "Description", CopyDescription, &["y d"]),
        command(
            "copy-text",
            "Title and description",
            CopyTitleAndDescription,
            &["y a"],
        ),
        command("copy-notes", "Notes", CopyNotes, &["y n"]),
        command("copy-markdown", "Markdown", CopyReport, &["y m"]),
    ]
}

/// The keys in effect. [`Keymap::install`] replaces them while the app runs.
#[derive(Clone)]
pub struct Keymap {
    pub commands: Vec<Command>,
    /// The config entries that were ignored, one line each.
    pub problems: Vec<String>,
}

impl Global for Keymap {}

impl Default for Keymap {
    fn default() -> Self {
        Self {
            commands: defaults(),
            problems: Vec::new(),
        }
    }
}

impl Keymap {
    /// Puts these keys in effect in place of any before them, in every window
    /// and the menu bar.
    pub fn install(self, cx: &mut App) {
        cx.clear_key_bindings();
        // The menu bar shows an action's first binding, and between two that
        // apply the later one runs. So the fixed keys come last.
        cx.bind_keys(self.bindings(cx));
        cx.bind_keys(input::key_bindings());
        cx.bind_keys(fixed_key_bindings());
        cx.set_global(self);
        cx.set_menus(menus());
    }

    fn bindings(&self, cx: &App) -> Vec<KeyBinding> {
        let mut bindings = Vec::new();
        for command in &self.commands {
            for key in &command.keys {
                let context = KeyBindingContextPredicate::parse(command.place.context(key));
                let context = Rc::new(context.expect("a valid context"));
                for keys in key.spellings() {
                    let action = command.action.boxed_clone();
                    let binding =
                        KeyBinding::load(&keys, action, Some(context.clone()), false, None, cx);
                    bindings.push(binding.expect("a parsed key binds"));
                }
            }
        }
        bindings
    }

    pub fn named(&self, name: &str) -> Option<&Command> {
        self.commands.iter().find(|command| command.name == name)
    }

    /// The keys that can follow `typed`, with what each does.
    pub fn continuations(&self, typed: &[Keystroke]) -> Vec<(String, &'static str)> {
        let commands = self.commands.iter();
        commands
            .flat_map(|command| command.keys.iter().map(move |key| (key, command.label)))
            .filter_map(|(key, name)| Some((label(key.rest(typed)?), name)))
            .collect()
    }

    /// Every key of the commands `names`, for the help: alternatives joined by
    /// "or", and the keys of several commands side by side as in `j / k`. When
    /// they have unlike numbers of keys, each command's keys stay together.
    pub fn help(&self, names: &[&str]) -> String {
        let commands: Vec<&Command> = names.iter().filter_map(|name| self.named(name)).collect();
        let count = commands.first().map_or(0, |command| command.keys.len());
        let join = |keys: &mut dyn Iterator<Item = &Key>, by: &str| {
            keys.map(Key::label).collect::<Vec<_>>().join(by)
        };
        if commands.iter().all(|command| command.keys.len() == count) {
            let pairs = (0..count)
                .map(|ix| join(&mut commands.iter().map(|command| &command.keys[ix]), " / "));
            return pairs.collect::<Vec<_>>().join(" or ");
        }
        let each = commands.iter().map(|command| match command.keys.len() {
            0 => "none".to_string(),
            _ => join(&mut command.keys.iter(), " or "),
        });
        each.collect::<Vec<_>>().join(" / ")
    }
}

/// The key to show beside a control that runs `action`, if it has one.
pub fn shown(action: &dyn Action, cx: &App) -> Option<SharedString> {
    let mut commands = cx.global::<Keymap>().commands.iter();
    commands
        .find(|command| command.action.partial_eq(action))?
        .shown()
}

/// The key to show for the command called `name`, if it has one.
pub fn shown_named(name: &str, cx: &App) -> Option<SharedString> {
    cx.global::<Keymap>().named(name)?.shown()
}

/// Ends a key press that nothing in the window took, if it must go no further.
/// macOS offers such a key to the menu bar next, and a menu item runs without
/// its key's context: in a text field, or behind a dialog. The root element of
/// each page of the main window listens with this.
pub fn stop_at_window(event: &KeyDownEvent, _: &mut Window, cx: &mut App) {
    if stops_at_window(&event.keystroke, cx) {
        cx.stop_propagation();
    }
}

fn stops_at_window(pressed: &Keystroke, cx: &App) -> bool {
    let held = pressed.modifiers.platform || pressed.modifiers.control;
    if pressed.key_char.is_some() && !held {
        return false;
    }
    // The palette and Settings open from the menu bar over a popup menu too.
    let mut commands = cx.global::<Keymap>().commands.iter();
    let covers_text = commands.any(|command| {
        let mut keys = command.keys.iter().filter(|key| !key.types());
        // macOS adds the character to some keys, such as Ctrl+Space.
        let same =
            |stroke: &Keystroke| stroke.key == pressed.key && stroke.modifiers == pressed.modifiers;
        command.place.covers_text() && keys.any(|key| key.0.len() == 1 && same(&key.0[0]))
    });
    let bound = cx.all_bindings_for_input(std::slice::from_ref(pressed));
    !covers_text && bound.iter().any(|binding| binding.predicate().is_some())
}

#[cfg(test)]
mod tests;
