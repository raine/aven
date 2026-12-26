//! Surfaces above the window: menus and the toast.
use std::cell::RefCell;
use std::f32::consts::{PI, TAU};
use std::rc::Rc;
use std::time::Duration;

use accesskit::Role;
use aven_core::choices::{TaskPriority, TaskStatus};
use aven_core::ids::TaskId;
use chrono::NaiveDate;
use gpui::{
    Action, Animation, AnimationExt, App, Bounds, Context, Div, Entity, FocusHandle, FontWeight,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, ScrollHandle, SharedString,
    Stateful, Subscription, Transformation, Window, div, point, prelude::*, radians, relative, svg,
};

use crate::actions::RunToastAction;
use crate::input::{Editor, EditorEvent, Mode, Undo};
use crate::keymap::shown;
use crate::kit::*;
use crate::lazy_row::LazyRow;
use crate::schedule::{CALENDAR_HEIGHT, Calendar};
use crate::shell::Root;
use crate::theme::{Theme, theme};
use crate::toast::{LEAVE, Pause, Tone};
use aven_core::labels::normalize_label;

const TOAST_ENTER: Duration = Duration::from_millis(200);
const TOAST_BUMP: Duration = Duration::from_millis(180);
const TOAST_SPIN: Duration = Duration::from_millis(800);
const TOAST_MAX_WIDTH: f32 = 560.;
const MENU_ENTER: Duration = Duration::from_millis(140);
const MENU_WIDTH: f32 = 280.;
const PLAIN_MENU_WIDTH: f32 = 236.;
const WIDE_MENU_WIDTH: f32 = 620.;
const MENU_PADDING: f32 = 5.;
const MENU_HEADER_HEIGHT: f32 = 28.;
const MENU_NOTE_HEIGHT: f32 = 52.;

pub type Run = Rc<dyn Fn(&mut Root, &mut Window, &mut Context<Root>)>;

#[derive(Clone)]
pub enum Mark {
    None,
    Status(TaskStatus),
    Priority(TaskPriority),
    Icon(&'static str),
    Project(String),
}

#[derive(Clone)]
pub struct Entry {
    pub head: bool,
    pub label: String,
    pub hint: String,
    pub mark: Mark,
    pub checked: bool,
    pub off: bool,
    pub sep: bool,
    pub danger: bool,
    /// Checking one entry of a group unchecks the rest.
    pub group: u8,
    /// Shown under the list while the entry is highlighted.
    pub note: Option<String>,
    /// The task it stands for, since several can share a label.
    task: Option<TaskId>,
    /// Picking it swaps the list for the menu's calendar.
    calendar: bool,
    key: Option<char>,
    run: Option<Run>,
}

impl Entry {
    pub fn new(
        label: impl Into<String>,
        run: impl Fn(&mut Root, &mut Window, &mut Context<Root>) + 'static,
    ) -> Self {
        Self {
            head: false,
            label: label.into(),
            hint: String::new(),
            mark: Mark::None,
            checked: false,
            off: false,
            sep: false,
            danger: false,
            group: 0,
            note: None,
            task: None,
            calendar: false,
            key: None,
            run: Some(Rc::new(run)),
        }
    }

    pub fn head(label: &str) -> Self {
        Self {
            head: true,
            run: None,
            ..Self::new(label, |_, _, _| {})
        }
    }

    /// An entry that dispatches a command, so it does what its key does.
    pub fn action(label: impl Into<String>, action: impl Action, cx: &App) -> Self {
        let keys = shown(&action, cx).unwrap_or_default();
        Self::new(label, move |_, window, cx| {
            window.dispatch_action(action.boxed_clone(), cx);
        })
        .hint(keys)
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn mark(mut self, mark: Mark) -> Self {
        self.mark = mark;
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }

    pub fn sep(mut self) -> Self {
        self.sep = true;
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn group(mut self, group: u8) -> Self {
        self.group = group;
        self
    }

    pub fn note(mut self, note: Option<String>) -> Self {
        self.note = note;
        self
    }

    pub fn task(mut self, task: TaskId) -> Self {
        self.task = Some(task);
        self
    }

    pub fn calendar(mut self) -> Self {
        self.calendar = true;
        self
    }

    /// The letter that picks this entry in a choice menu.
    pub fn key(mut self, key: char) -> Self {
        self.key = Some(key);
        self.hint = key.to_string();
        self
    }
}

pub(crate) fn status_entries(
    current: Option<TaskStatus>,
    keys: bool,
    is_epic: bool,
    on_pick: impl Fn(TaskStatus, &mut Root, &mut Window, &mut Context<Root>) + Clone + 'static,
) -> Vec<Entry> {
    STATUSES
        .iter()
        .filter(|(status, _)| !is_epic || *status != TaskStatus::Inbox)
        .map(|&(status, name)| {
            let on_pick = on_pick.clone();
            let entry = Entry::new(name, move |root, window, cx| {
                on_pick(status, root, window, cx)
            })
            .mark(Mark::Status(status))
            .checked(current == Some(status));
            if keys {
                entry.key(status_key(status))
            } else {
                entry
            }
        })
        .collect()
}

pub(crate) fn priority_entries(
    current: Option<TaskPriority>,
    keys: bool,
    on_pick: impl Fn(TaskPriority, &mut Root, &mut Window, &mut Context<Root>) + Clone + 'static,
) -> Vec<Entry> {
    PRIORITIES
        .iter()
        .map(|&(priority, name)| {
            let on_pick = on_pick.clone();
            let entry = Entry::new(name, move |root, window, cx| {
                on_pick(priority, root, window, cx)
            })
            .mark(Mark::Priority(priority))
            .checked(current == Some(priority));
            if keys {
                entry.key(priority_key(priority))
            } else {
                entry
            }
        })
        .collect()
}

/// Makes the entry a create line stands for.
pub type Create = Rc<dyn Fn(String) -> Entry>;

/// Makes sense of typed text as an entry of its own, if it can.
pub type Read = Rc<dyn Fn(&str) -> Option<Entry>>;

/// Names what a menu sets, and the menu Tab swaps it for.
pub struct MenuHeader {
    pub title: &'static str,
    pub subject: String,
    pub other: &'static str,
    pub swap: Run,
}

#[derive(Default)]
pub struct MenuOptions {
    pub wide: bool,
    pub plain: bool,
    pub multi: bool,
    pub create: Option<Create>,
    /// The title of a menu of fixed choices, which takes letters instead of a search.
    pub choice: Option<String>,
    pub read: Option<Read>,
    /// What the empty list says about the text that left nothing.
    pub unread: Option<fn(&str) -> String>,
    pub header: Option<MenuHeader>,
    pub calendar: Option<Calendar>,
}

#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Item(usize),
    Create,
    Read,
}

fn task_checked(entries: &[Entry], task: &TaskId) -> bool {
    let mut entries = entries.iter();
    entries.any(|entry| entry.checked && entry.task.as_ref() == Some(task))
}

/// What one typed text leaves of a menu.
struct Lines {
    query: String,
    /// How many entries there were to rank. Picking can add one.
    ranked: usize,
    /// What the text reads as, if the menu reads text.
    read: Option<Entry>,
    /// The entries left, closest first and otherwise in order. What the text
    /// reads as leads, in place of the entries that say the same.
    shown: Vec<Shown>,
    /// Where in `shown` the lines that can be picked are, in order.
    picks: Vec<usize>,
}

impl Lines {
    fn rank(entries: &[Entry], query: String, read: Option<&Read>, create: bool) -> Self {
        let text = query.trim();
        let read = read
            .filter(|_| !text.is_empty())
            .and_then(|read| read(text));
        let said = |entry: &Entry| {
            let said = read.as_ref();
            said.is_some_and(|read| entry.label == read.label || entry.hint == read.label)
        };
        let mut ranked: Vec<(Closeness, usize)> = (0..entries.len())
            .filter_map(|ix| {
                let entry = &entries[ix];
                if text.is_empty() {
                    return Some((Closeness::Exact, ix));
                }
                if entry.head || said(entry) {
                    return None;
                }
                let label = entry.label.to_lowercase();
                let found = closeness(text, &label, &entry.hint.to_lowercase());
                found.map(|closeness| (closeness, ix))
            })
            .collect();
        ranked.sort_by_key(|(closeness, _)| *closeness);
        let mut shown: Vec<Shown> = ranked.into_iter().map(|(_, ix)| Shown::Item(ix)).collect();
        let exact = || {
            entries
                .iter()
                .any(|entry| entry.label.to_lowercase() == text)
        };
        if create && !text.is_empty() && !exact() {
            shown.push(Shown::Create);
        }
        if read.is_some() {
            shown.insert(0, Shown::Read);
        }
        let can_pick = |line: &Shown| match line {
            Shown::Item(ix) => !entries[*ix].head && !entries[*ix].off,
            Shown::Create | Shown::Read => true,
        };
        let picks = (0..shown.len())
            .filter(|at| can_pick(&shown[*at]))
            .collect();
        Self {
            query,
            ranked: entries.len(),
            read,
            shown,
            picks,
        }
    }

    fn typing(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// The line picked by the highlight at `index`.
    fn picked(&self, index: usize) -> Option<Shown> {
        self.picks.get(index).map(|at| self.shown[*at])
    }

    /// The highlight index that picks the line at `at`, if it can be picked.
    fn pick_of(&self, at: usize) -> Option<usize> {
        self.picks.binary_search(&at).ok()
    }

    /// The entry `line` stands for, if it is not a line that creates one.
    fn entry<'a>(&'a self, entries: &'a [Entry], line: Shown) -> Option<&'a Entry> {
        match line {
            Shown::Item(ix) => entries.get(ix),
            Shown::Create => None,
            Shown::Read => self.read.as_ref(),
        }
    }
}

pub struct Menu {
    entries: Vec<Entry>,
    lines: RefCell<Option<Rc<Lines>>>,
    options: MenuOptions,
    input: Entity<Editor>,
    index: usize,
    anchor: Bounds<Pixels>,
    prior: Option<FocusHandle>,
    run: usize,
    scroll: ScrollHandle,
    choice_focus: FocusHandle,
    calendar_open: bool,
    _subscription: Subscription,
}

/// How closely typed text matches a menu entry, tightest first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Closeness {
    Exact,
    Prefix,
    /// Unbroken, starting at a word of the label such as `agent` in `slack-agent`.
    Segment,
    /// Unbroken, starting partway through a word of the label.
    Inside,
    /// Unbroken in the hint only.
    Hint,
    /// Letters in order, spread over `span` letters from `start` in the label.
    Scattered {
        span: usize,
        start: usize,
    },
}

/// How `word` sits unbroken in `label`, if it does.
fn unbroken(word: &str, label: &str) -> Option<Closeness> {
    let starts_segment = |(at, _): (usize, char)| {
        !label[..at].ends_with(char::is_alphanumeric) && label[at..].starts_with(word)
    };
    if label == word {
        Some(Closeness::Exact)
    } else if label.starts_with(word) {
        Some(Closeness::Prefix)
    } else if label.char_indices().any(starts_segment) {
        Some(Closeness::Segment)
    } else if label.contains(word) {
        Some(Closeness::Inside)
    } else {
        None
    }
}

/// The fewest letters of `text` that hold all of `word`'s letters in order, and
/// where the earliest such stretch starts.
fn shortest_span(word: &str, text: &str) -> Option<(usize, usize)> {
    let first = word.chars().next()?;
    text.char_indices()
        .filter(|(_, letter)| *letter == first)
        .filter_map(|(start, _)| {
            let mut letters = text[start..].chars().enumerate();
            let mut span = 0;
            let found = word.chars().all(|wanted| {
                letters.any(|(ix, letter)| {
                    span = ix + 1;
                    letter == wanted
                })
            });
            found.then_some((span, start))
        })
        .min()
}

/// How closely a lowercase `query` matches a lowercase entry, if at all. The
/// query as a whole counts first; otherwise each word must match and the
/// loosest word decides. Loose matching skips hints, where long text would
/// match almost anything.
fn closeness(query: &str, label: &str, hint: &str) -> Option<Closeness> {
    let phrase = unbroken(query, label);
    if phrase.is_some() {
        return phrase;
    }
    let mut words = query.split_whitespace();
    let whole: Option<Vec<Closeness>> = words
        .clone()
        .map(|word| unbroken(word, label).or(hint.contains(word).then_some(Closeness::Hint)))
        .collect();
    if let Some(whole) = whole {
        return whole.into_iter().max();
    }
    let (span, start) = words.try_fold((0, 0), |(span, start), word| {
        let (word_span, word_start) = shortest_span(word, label)?;
        Some((span + word_span, start + word_start))
    })?;
    Some(Closeness::Scattered { span, start })
}

/// Reveals a list child with breathing room without changing horizontal scrolling.
pub(crate) fn reveal_item(scroll: &ScrollHandle, child: usize, padding: Pixels) {
    if let Some(row) = scroll.bounds_for_item(child) {
        let offset = scroll.offset();
        let y = revealed_offset(row, scroll.bounds(), offset.y, padding);
        scroll.set_offset(point(offset.x, y.clamp(-scroll.max_offset().y, px(0.))));
    } else {
        scroll.scroll_to_item(child);
    }
}

/// The scroll offset that shows `row` inside `view` with padding around it.
fn revealed_offset(
    row: Bounds<Pixels>,
    view: Bounds<Pixels>,
    offset: Pixels,
    padding: Pixels,
) -> Pixels {
    // Preserve the whole row when the viewport cannot also fit the margin.
    let padding = padding.min(((view.size.height - row.size.height) / 2.).max(px(0.)));
    if row.top() + offset < view.top() + padding {
        view.top() + padding - row.top()
    } else if row.bottom() + offset > view.bottom() - padding {
        view.bottom() - padding - row.bottom()
    } else {
        offset
    }
}

impl Menu {
    fn query(&self, cx: &App) -> String {
        self.input.read(cx).text().to_lowercase()
    }

    fn row_height(&self) -> f32 {
        if self.options.plain { 28. } else { 30. }
    }

    /// The calendar, while it stands in for the list. Typing returns to the list.
    fn calendar(&self, cx: &App) -> Option<&Calendar> {
        let calendar = self.options.calendar.as_ref();
        calendar.filter(|_| self.calendar_open && self.query(cx).trim().is_empty())
    }

    /// The lines for the typed text, ranked again only when that changes.
    fn lines(&self, cx: &App) -> Rc<Lines> {
        let query = self.query(cx);
        let mut kept = self.lines.borrow_mut();
        let current =
            |lines: &&Rc<Lines>| lines.query == query && lines.ranked == self.entries.len();
        if let Some(lines) = kept.as_ref().filter(current) {
            return lines.clone();
        }
        let read = self.options.read.as_ref();
        let create = self.options.create.is_some();
        let lines = Rc::new(Lines::rank(&self.entries, query, read, create));
        *kept = Some(lines.clone());
        lines
    }
}

impl Root {
    pub(crate) fn open_menu(
        &mut self,
        entries: Vec<Entry>,
        placeholder: &'static str,
        anchor: Bounds<Pixels>,
        options: MenuOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu.is_some() {
            return;
        }
        let input = cx.new(|cx| Editor::new(Mode::Single, placeholder, window, cx).emit_arrows());
        let subscription = cx.subscribe_in(&input, window, Self::on_menu_event);
        let focus = input.read(cx).focus.clone();
        self.menu = Some(Menu {
            entries,
            lines: RefCell::default(),
            index: if options.plain { usize::MAX } else { 0 },
            options,
            choice_focus: cx.focus_handle(),
            calendar_open: false,
            run: self.session.motion.next_run(),
            input,
            anchor,
            prior: window.focused(cx),
            scroll: ScrollHandle::new(),
            _subscription: subscription,
        });
        if let Some(menu) = self
            .menu
            .as_mut()
            .filter(|menu| menu.options.choice.is_some())
        {
            let entries = &menu.entries;
            let lines = menu.lines(cx);
            let checked =
                |at: &usize| matches!(lines.shown[*at], Shown::Item(ix) if entries[ix].checked);
            let current = lines.picks.iter().position(checked);
            menu.index = current.unwrap_or(0);
            let focus = menu.choice_focus.clone();
            window.focus(&focus, cx);
        } else {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub(crate) fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.take() {
            let focus = menu.prior.unwrap_or_else(|| self.focus.clone());
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// Swaps the open menu for the one `open` opens, without animating it in again.
    pub(crate) fn replace_menu(
        &mut self,
        open: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let run = self.menu.as_ref().map(|menu| menu.run);
        self.close_menu(window, cx);
        open(self, window, cx);
        if let Some((menu, run)) = self.menu.as_mut().zip(run) {
            menu.run = run;
        }
    }

    /// The labels checked in the open menu, for a pick to act on.
    pub(crate) fn menu_checked(&self) -> Vec<String> {
        let entries = self.menu.iter().flat_map(|menu| &menu.entries);
        entries
            .filter(|entry| entry.checked)
            .map(|entry| entry.label.clone())
            .collect()
    }

    /// Whether the open menu has `task` checked, for a pick to act on.
    pub(crate) fn menu_checked_task(&self, task: &TaskId) -> bool {
        let menu = self.menu.as_ref();
        menu.is_some_and(|menu| task_checked(&menu.entries, task))
    }

    fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else {
            return;
        };
        let lines = menu.lines(cx);
        let Some(line) = lines.picked(index) else {
            return;
        };
        let ix = match line {
            Shown::Item(ix) => ix,
            Shown::Create => {
                let label = normalize_label(&lines.query);
                let create = menu.options.create.clone();
                let Some(entry) = create.map(|create| create(label)) else {
                    return;
                };
                menu.entries.push(entry);
                menu.entries.len() - 1
            }
            Shown::Read => {
                let Some(entry) = lines.read.clone() else {
                    return;
                };
                menu.entries.push(entry);
                menu.entries.len() - 1
            }
        };
        self.activate(ix, window, cx);
    }

    /// Runs the entry at `ix`, however it was chosen.
    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else {
            return;
        };
        if menu.entries[ix].calendar {
            menu.calendar_open = true;
            let input = menu.input.clone();
            input.update(cx, |input, cx| input.set_text("", cx));
            cx.notify();
            return;
        }
        let run = menu.entries[ix].run.clone();
        if menu.options.multi {
            let checked = !menu.entries[ix].checked;
            let group = menu.entries[ix].group;
            if group > 0 {
                for entry in &mut menu.entries {
                    if entry.group == group {
                        entry.checked = false;
                    }
                }
            }
            menu.entries[ix].checked = checked;
            let input = menu.input.clone();
            input.update(cx, |input, cx| input.set_text("", cx));
        } else {
            self.close_menu(window, cx);
        }
        if let Some(run) = run {
            run(self, window, cx);
        }
        cx.notify();
    }

    /// The open menu's calendar, for its controls to move.
    pub(crate) fn menu_calendar(&mut self) -> Option<&mut Calendar> {
        self.menu.as_mut()?.options.calendar.as_mut()
    }

    fn step_menu_calendar(&mut self, days: i64, cx: &mut Context<Self>) {
        if let Some(calendar) = self.menu_calendar() {
            calendar.move_days(days);
        }
        cx.notify();
    }

    pub(crate) fn pick_menu_day(
        &mut self,
        day: NaiveDate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pick = self.menu_calendar().map(|calendar| calendar.pick());
        self.close_menu(window, cx);
        if let Some(pick) = pick {
            pick(self, day);
        }
        cx.notify();
    }

    fn on_menu_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key != "tab" {
            return;
        }
        let header = self
            .menu
            .as_ref()
            .and_then(|menu| menu.options.header.as_ref());
        if let Some(swap) = header.map(|header| header.swap.clone()) {
            cx.stop_propagation();
            swap(self, window, cx);
        }
    }

    fn on_menu_event(
        &mut self,
        _: &Entity<Editor>,
        event: &EditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.menu.as_ref() else {
            return;
        };
        if let Some(day) = menu.calendar(cx).map(|calendar| calendar.day) {
            match event {
                EditorEvent::Up => return self.step_menu_calendar(-7, cx),
                EditorEvent::Down => return self.step_menu_calendar(7, cx),
                EditorEvent::Left => return self.step_menu_calendar(-1, cx),
                EditorEvent::Right => return self.step_menu_calendar(1, cx),
                EditorEvent::Submit => return self.pick_menu_day(day, window, cx),
                _ => {}
            }
        }
        let count = menu.lines(cx).picks.len();
        let index = if menu.index == usize::MAX {
            None
        } else {
            Some(menu.index)
        };
        match event {
            EditorEvent::Changed => self.set_menu_index(0, cx),
            EditorEvent::Up => {
                self.set_menu_index(index.map_or(0, |ix| ix.saturating_sub(1)), cx);
            }
            EditorEvent::Down => {
                let next = index.map_or(0, |ix| (ix + 1).min(count.saturating_sub(1)));
                self.set_menu_index(next, cx);
            }
            EditorEvent::Submit => self.pick(index.unwrap_or(0), window, cx),
            EditorEvent::Cancel => self.close_menu(window, cx),
            _ => {}
        }
    }

    fn on_choice_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_ref() else {
            return;
        };
        let stroke = &event.keystroke;
        if stroke.modifiers.platform || stroke.modifiers.control {
            return;
        }
        let index = menu.index;
        let last = menu.lines(cx).picks.len().saturating_sub(1);
        match stroke.key.as_str() {
            "escape" => self.close_menu(window, cx),
            "enter" => self.pick(index, window, cx),
            "up" => self.set_menu_index(index.saturating_sub(1), cx),
            "down" => self.set_menu_index((index + 1).min(last), cx),
            _ => {
                let typed = stroke
                    .key_char
                    .as_deref()
                    .and_then(|text| text.chars().next());
                let entry = typed.and_then(|typed| {
                    let keyed = |entry: &Entry| entry.key == Some(typed) && !entry.off;
                    menu.entries.iter().position(keyed)
                });
                if let Some(ix) = entry {
                    self.activate(ix, window, cx);
                }
            }
        }
    }

    fn set_menu_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.as_mut() {
            menu.index = index;
            let lines = menu.lines(cx);
            if index == 0 {
                // The list may have just been filtered, so old row bounds can't be trusted.
                menu.scroll.set_offset(point(px(0.), px(0.)));
            } else if let Some(position) = lines.picks.get(index).copied() {
                // A separator is a child of the list too.
                let typing = lines.typing();
                let separators = lines.shown[..=position]
                    .iter()
                    .filter(|line| {
                        matches!(line, Shown::Item(item) if menu.entries[*item].sep && !typing)
                    })
                    .count();
                let child = position + separators;
                reveal_item(&menu.scroll, child, px(MENU_PADDING));
            }
            cx.notify();
        }
    }

    pub(crate) fn render_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let menu = self.menu.as_ref()?;
        let t = theme(cx);
        let (wide, plain) = (menu.options.wide, menu.options.plain);
        let lines = menu.lines(cx);
        let typing = lines.typing();
        let width = if wide {
            WIDE_MENU_WIDTH
        } else if plain {
            PLAIN_MENU_WIDTH
        } else {
            MENU_WIDTH
        };
        let viewport = window.viewport_size();
        let row = menu.row_height();
        let choice = menu.options.choice.clone();
        let input_height = match (wide, plain && !typing) {
            _ if choice.is_some() => 34.,
            (true, _) => 48.,
            (_, true) => 0.,
            _ => 38.,
        };
        let header = menu.options.header.as_ref();
        let header_height = header.map_or(0., |_| MENU_HEADER_HEIGHT);
        let calendar = menu.calendar(cx);
        let note = lines
            .picked(menu.index)
            .and_then(|line| lines.entry(&menu.entries, line))
            .and_then(|entry| entry.note.clone())
            .filter(|_| calendar.is_none());
        let body: f32 = match calendar {
            Some(_) => CALENDAR_HEIGHT - 10.,
            None => lines.shown.len().max(1) as f32 * row,
        };
        let max_height = if wide {
            470.
        } else if plain {
            f32::MAX
        } else if header.is_some() {
            400.
        } else {
            340.
        };
        let note_height = note.as_ref().map_or(0., |_| MENU_NOTE_HEIGHT);
        let height = (header_height + input_height + 10. + body + note_height).min(max_height);
        let (left, top) = if wide {
            ((viewport.width - px(width)) / 2., viewport.height * 0.13)
        } else {
            let left = menu
                .anchor
                .left()
                .min(viewport.width - px(width + 12.))
                .max(px(12.));
            let below = menu.anchor.bottom() + px(4.);
            let top = if below + px(height) > viewport.height - px(12.)
                && menu.anchor.top() - px(height + 4.) >= px(12.)
            {
                menu.anchor.top() - px(height + 4.)
            } else {
                below
            };
            (
                left,
                top.min(viewport.height - px(height + 12.)).max(px(12.)),
            )
        };
        let rows = Self::render_menu_rows(menu, &lines, cx, &t);
        Some(
            div()
                .id("menu-layer")
                .absolute()
                .inset_0()
                .occlude()
                .when(wide, |layer| layer.bg(t.shade))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, window, cx| this.close_menu(window, cx)),
                )
                .child(
                    div()
                        .id("menu")
                        .role(Role::Menu)
                        .absolute()
                        .left(left)
                        .top(top)
                        .w(px(width))
                        .when(max_height < f32::MAX, |box_| box_.max_h(px(max_height)))
                        .when(choice.is_some(), |box_| {
                            box_.track_focus(&menu.choice_focus)
                                .on_key_down(cx.listener(Self::on_choice_key))
                        })
                        .when(header.is_some(), |box_| {
                            box_.on_key_down(cx.listener(Self::on_menu_key))
                        })
                        .flex()
                        .flex_col()
                        .rounded(px(RADIUS_SURFACE))
                        .bg(t.pop)
                        .shadow(t.menu_shadow())
                        .overflow_hidden()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .when_some(header, |box_, header| {
                            let raised = t.raised;
                            let swap = header.swap.clone();
                            let other = format!("⇥ {}", header.other);
                            box_.child(
                                small(Text::Secondary)
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .h(px(MENU_HEADER_HEIGHT))
                                    .pl(px(12.))
                                    .pr(px(6.))
                                    .text_color(t.faint)
                                    .child(
                                        div()
                                            .text_color(t.muted)
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(header.title),
                                    )
                                    .child("·")
                                    .child(div().min_w_0().truncate().child(header.subject.clone()))
                                    .child(
                                        div()
                                            .id("menu-swap")
                                            .role(Role::Button)
                                            .aria_label(other.clone())
                                            .ml_auto()
                                            .flex_none()
                                            .px(px(6.))
                                            .rounded(px(RADIUS_CHIP))
                                            .hover(move |style| style.bg(raised))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                swap(this, window, cx);
                                            }))
                                            .child(other),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .flex_none()
                                .h(px(input_height))
                                .when(input_height > 0., |input| {
                                    input.border_b_1().border_color(t.line)
                                })
                                .overflow_hidden()
                                .px(px(if wide { 16. } else { 12. }))
                                .flex()
                                .items_center()
                                .text_color(t.ink)
                                .when(wide, |input| input.text(Text::Title))
                                .map(|input| match &choice {
                                    Some(title) => input
                                        .text(Text::Secondary)
                                        .text_color(t.faint)
                                        .child(title.clone()),
                                    None => input.child(menu.input.clone()),
                                }),
                        )
                        .map(|box_| match calendar {
                            Some(calendar) => box_.child(Self::render_calendar(calendar, cx, &t)),
                            None => box_.child(rows),
                        })
                        .when_some(note, |box_, note| {
                            box_.child(
                                small(Text::Secondary)
                                    .flex_none()
                                    .px(px(12.))
                                    .py(px(8.))
                                    .border_t_1()
                                    .border_color(t.line)
                                    .text_color(t.muted)
                                    .child(note),
                            )
                        })
                        .with_animation(
                            ("menu-enter", menu.run),
                            Animation::new(MENU_ENTER),
                            move |menu, delta| {
                                let eased = 1. - (1. - delta).powi(3);
                                menu.top(top - px(4. * (1. - eased))).opacity(eased)
                            },
                        ),
                ),
        )
    }

    fn render_menu_rows(
        menu: &Menu,
        lines: &Rc<Lines>,
        cx: &mut Context<Self>,
        t: &Theme,
    ) -> Stateful<Div> {
        let mut rows = div()
            .id("menu-rows")
            .flex_1()
            .min_h_0()
            .p(px(MENU_PADDING))
            .overflow_y_scroll()
            .track_scroll(&menu.scroll);
        let root = cx.entity();
        for (at, line) in lines.shown.iter().enumerate() {
            let entry = lines.entry(&menu.entries, *line);
            if let Some(entry) = entry.filter(|entry| entry.head) {
                rows = rows.child(
                    div()
                        .flex()
                        .items_center()
                        .min_h(px(26.))
                        .px(px(8.))
                        .text(Text::Caption)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.faint)
                        .child(entry.label.clone()),
                );
                continue;
            }
            if entry.is_some_and(|entry| entry.sep) && !lines.typing() {
                rows = rows.child(div().h(px(1.)).my(px(5.)).mx(px(-5.)).bg(t.line));
            }
            let (root, lines) = (root.clone(), lines.clone());
            let row = LazyRow::new(px(menu.row_height()), move |_, cx| {
                root.update(cx, |this, cx| {
                    let t = theme(cx);
                    let menu = this.menu.as_ref();
                    menu.map_or_else(
                        || div().into_any_element(),
                        |menu| Self::render_menu_row(menu, &lines, at, cx, &t).into_any_element(),
                    )
                })
            });
            rows = rows.child(row.clipped());
        }
        if lines.shown.is_empty() {
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .min_h(px(menu.row_height()))
                    .px(px(8.))
                    .text_color(t.body)
                    .child(menu.options.unread.map_or_else(
                        || "No results".to_string(),
                        |unread| unread(menu.input.read(cx).text().trim()),
                    )),
            );
        }
        rows
    }

    /// The line at `at`, which is not a heading.
    fn render_menu_row(
        menu: &Menu,
        lines: &Lines,
        at: usize,
        cx: &mut Context<Self>,
        t: &Theme,
    ) -> Stateful<Div> {
        let (plain, multi) = (menu.options.plain, menu.options.multi);
        let (choice, header) = (&menu.options.choice, &menu.options.header);
        let pick = lines.pick_of(at);
        let on = pick.is_some_and(|pick| pick == menu.index);
        let entry = lines.entry(&menu.entries, lines.shown[at]);
        let label = entry.map_or_else(
            || format!("+ create \"{}\"", normalize_label(&lines.query)),
            |entry| entry.label.clone(),
        );
        let danger = entry.is_some_and(|entry| entry.danger);
        let off = entry.is_some_and(|entry| entry.off);
        let mark = entry.map_or(Mark::None, |entry| entry.mark.clone());
        let color = if danger { t.bad } else { t.muted };
        let mark = match mark {
            Mark::None if plain => Some(div().flex_none().size(px(16.)).into_any_element()),
            Mark::None => None,
            Mark::Status(status) => Some(status_glyph(status, t).into_any_element()),
            Mark::Priority(priority) => Some(priority_icon(priority, t).into_any_element()),
            Mark::Icon(path) => Some(icon(path, color).into_any_element()),
            Mark::Project(key) => Some(project_dot(&key, t).into_any_element()),
        };
        let hint = entry.map(|entry| entry.hint.clone()).unwrap_or_default();
        div()
            .id(("menu-item", at))
            .role(Role::MenuItem)
            .aria_label(label.clone())
            .flex()
            .items_center()
            .gap(px(9.))
            .w_full()
            .h(px(menu.row_height()))
            .px(px(8.))
            .rounded(px(RADIUS_CONTROL))
            .text_color(if danger {
                t.bad
            } else if off {
                t.faint
            } else if on {
                t.ink
            } else {
                t.body
            })
            .when(on, |row| row.bg(t.pick()))
            .when_some(pick, |row, pick| {
                row.on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                    if this.menu.as_ref().is_some_and(|menu| menu.index != pick) {
                        if let Some(menu) = this.menu.as_mut() {
                            menu.index = pick;
                        }
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick(pick, window, cx);
                }))
            })
            .when(multi || choice.is_some() || header.is_some(), |row| {
                let checked = entry.is_some_and(|entry| entry.checked);
                row.child(
                    div()
                        .flex_none()
                        .w(px(12.))
                        .text_color(t.accent)
                        .child(if checked { "✓" } else { "" }),
                )
            })
            .when_some(mark, |row, mark| {
                row.child(
                    div()
                        .flex_none()
                        .w(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(mark),
                )
            })
            // The height is fixed, so a label with line breaks has to fit one line.
            .child(div().min_w_0().truncate().child(label.replace('\n', " ")))
            .when(!hint.is_empty(), |row| {
                row.child(
                    small(Text::Secondary)
                        .ml_auto()
                        .flex_none()
                        .text_color(t.faint)
                        .child(hint),
                )
            })
    }

    fn render_toast_actions(
        &self,
        toast: &crate::toast::Toast,
        leaving: bool,
        cx: &mut Context<Self>,
        t: &Theme,
    ) -> (Option<Div>, Option<Stateful<Div>>) {
        let error = toast.tone == Tone::Error;
        // Undo leads when there is one; otherwise the action does.
        let undo = toast.undo.then(|| {
            toast_button("toast-undo", "Undo", shown(&Undo, cx), true, t).when(!leaving, |button| {
                button.on_click(cx.listener(|this, _, _, cx| {
                    this.session.run_toast_undo();
                    cx.notify();
                }))
            })
        });
        let action = toast.action.as_ref().map(|action| {
            toast_button(
                "toast-action",
                action.label(),
                shown(&RunToastAction, cx),
                !toast.undo,
                t,
            )
            .when(!leaving, |button| {
                button.on_click(cx.listener(|this, _, window, cx| {
                    this.run_toast_action(&RunToastAction, window, cx);
                }))
            })
        });
        let actions = (undo.is_some() || action.is_some()).then(|| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .ml(px(8.))
                .children(undo)
                .children(action)
        });
        let dismiss = toast.dismissable().then(|| {
            let (raised, ink) = (t.raised, t.ink);
            div()
                .id("toast-dismiss")
                .role(Role::Button)
                .aria_label("Dismiss")
                .flex_none()
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_CONTROL))
                .text_color(t.faint)
                .when(!error, |el| {
                    el.opacity(0.)
                        .group_hover("toast", |style| style.opacity(1.))
                })
                .hover(move |style| style.bg(raised).text_color(ink))
                .child(
                    svg()
                        .path("icons/toast-dismiss.svg")
                        .size(px(12.))
                        .text_color(t.faint),
                )
                .when(!leaving, |button| {
                    button.on_click(cx.listener(|this, _, _, cx| {
                        this.session.dismiss_toast();
                        cx.notify();
                    }))
                })
        });
        (actions, dismiss)
    }

    pub(crate) fn render_toast(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        // An ended toast stays only to fade out, so it takes no input.
        let (toast, leaving) = match self.session.toast() {
            Some(toast) => (toast, false),
            None => (self.session.toasts.leaving()?, true),
        };
        let t = theme(cx);
        let (tone, glyph) = toast_glyph(toast, &t);
        let error = toast.tone == Tone::Error;
        let mut spoken = toast.title.clone();
        if let Some(subject) = &toast.subject {
            spoken = format!("{spoken} {}", subject.reference);
        }
        if toast.times > 1 {
            spoken = format!("{spoken}, {} times", toast.times);
        }
        if let Some(detail) = &toast.detail {
            spoken = format!("{spoken}. {detail}");
        }
        let (title, detail) = toast_content(toast, &t);
        let (actions, dismiss) = self.render_toast_actions(toast, leaving, cx, &t);
        let padded = actions.is_some() || dismiss.is_some();
        let (run, bump) = (toast.run, toast.bump);
        let card = div()
            .id(("toast", run))
            .group("toast")
            .role(if error { Role::Alert } else { Role::Status })
            .aria_label(spoken)
            .relative()
            .min_w_0()
            .max_w(px(TOAST_MAX_WIDTH))
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(6.))
            .pr(px(if padded { 8. } else { 14. }))
            .py(px(6.))
            .rounded(px(RADIUS_SURFACE))
            .bg(t.pop)
            .shadow(t.menu_shadow())
            .text_color(t.ink)
            .when(!leaving, |card| {
                card.occlude()
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.session.pause_toast(Pause::Hover, *hovered);
                        cx.notify();
                    }))
            })
            .child(
                div()
                    .flex_none()
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_CONTROL))
                    .bg(tone.opacity(0.16))
                    .child(glyph),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(title)
                    .children(detail),
            )
            .children(actions)
            .children(dismiss);
        // A repeat nudges the card in place, keeping the entrance it had.
        let card = if bump == 0 {
            card.into_any_element()
        } else {
            card.with_animation(
                ("toast-bump", bump),
                Animation::new(TOAST_BUMP),
                |card, delta| card.top(px(-3. * (delta * PI).sin())),
            )
            .into_any_element()
        };
        let layer = div()
            .absolute()
            .bottom(px(22.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .max_w(relative(0.78))
                    .flex()
                    .justify_center()
                    .child(card),
            );
        Some(if leaving {
            layer
                .with_animation(
                    ("toast-leave", run),
                    Animation::new(LEAVE),
                    |layer, delta| {
                        let eased = delta * delta;
                        layer.bottom(px(22. - 4. * eased)).opacity(1. - eased)
                    },
                )
                .into_any_element()
        } else {
            layer
                .with_animation(
                    ("toast-enter", run),
                    Animation::new(TOAST_ENTER),
                    |layer, delta| {
                        let eased = 1. - (1. - delta).powi(3);
                        layer.bottom(px(22. - 8. * (1. - eased))).opacity(eased)
                    },
                )
                .into_any_element()
        })
    }
}

fn toast_glyph(toast: &crate::toast::Toast, t: &Theme) -> (gpui::Hsla, gpui::AnyElement) {
    let tone = match toast.tone {
        Tone::Done => t.good,
        Tone::Info => t.muted,
        Tone::Warn => t.warn,
        Tone::Error => t.bad,
        Tone::Progress => t.accent,
    };
    let icon = match toast.tone {
        Tone::Done => "icons/toast-done.svg",
        Tone::Info => "icons/toast-info.svg",
        Tone::Warn => "icons/toast-warn.svg",
        Tone::Error => "icons/toast-error.svg",
        Tone::Progress => "icons/toast-progress.svg",
    };
    let glyph = svg().path(icon).size(px(16.)).text_color(tone);
    let glyph = if toast.tone == Tone::Progress {
        glyph
            .with_animation(
                ("toast-spin", toast.run),
                Animation::new(TOAST_SPIN).repeat(),
                |glyph, delta| {
                    glyph.with_transformation(Transformation::rotate(radians(delta * TAU)))
                },
            )
            .into_any_element()
    } else {
        glyph.into_any_element()
    };
    (tone, glyph)
}

fn toast_content(toast: &crate::toast::Toast, t: &Theme) -> (Div, Option<Div>) {
    let error = toast.tone == Tone::Error;
    let title = div()
        .flex()
        .items_baseline()
        .min_w_0()
        .font_weight(FontWeight::SEMIBOLD)
        .child(div().min_w_0().truncate().child(toast.title.clone()))
        .when_some(toast.subject.as_ref(), |title, subject| {
            title.child(
                div()
                    .flex_none()
                    .ml(px(5.))
                    .font_family(MONO)
                    .text(Text::Secondary)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.project(&subject.project_key))
                    .child(subject.reference.clone()),
            )
        })
        .when(toast.times > 1, |title| {
            title.child(
                div()
                    .flex_none()
                    .ml(px(4.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.faint)
                    .child(format!("×{}", toast.times)),
            )
        });
    let detail = toast.detail.clone().map(|detail| {
        div()
            .min_w_0()
            .text(Text::Secondary)
            .text_color(t.muted)
            .map(|el| {
                if error {
                    let lines = detail.lines().map(str::to_string);
                    el.children(lines.map(|line| div().line_clamp(2).child(line)))
                } else {
                    el.truncate().child(detail)
                }
            })
    });
    (title, detail)
}

/// A toast's button, naming its key beside the label as the key is real.
fn toast_button(
    id: &'static str,
    label: &'static str,
    key: Option<SharedString>,
    main: bool,
    t: &Theme,
) -> Stateful<Div> {
    let (bg, color, hover_bg, hover_color) = if main {
        (t.tint, t.accent, t.accent.opacity(0.22), t.accent)
    } else {
        (t.raised, t.muted, t.line2, t.ink)
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .h(px(26.))
        .px(px(9.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(RADIUS_CONTROL))
        .bg(bg)
        .text_color(color)
        .font_weight(FontWeight::SEMIBOLD)
        .hover(move |style| style.bg(hover_bg).text_color(hover_color))
        .child(label)
        .when_some(key, |button, key| {
            button.child(
                div()
                    .font_family(MONO)
                    .font_weight(FontWeight::NORMAL)
                    .text(Text::Secondary)
                    .text_color(color.opacity(0.6))
                    .child(key),
            )
        })
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, point, size};

    use super::{
        Closeness, Entry, Lines, MENU_PADDING, Rc, Read, Shown, TaskId, closeness, px,
        revealed_offset, shortest_span, task_checked,
    };

    #[test]
    fn composer_choices_have_no_keys_or_checks_and_epics_omit_only_inbox() {
        use super::{priority_entries, status_entries};
        let tasks = status_entries(None, false, false, |_, _, _, _| {});
        let epics = status_entries(None, false, true, |_, _, _, _| {});
        let priorities = priority_entries(None, false, |_, _, _, _| {});
        assert_eq!(
            epics
                .iter()
                .map(|entry| entry.label.as_str())
                .collect::<Vec<_>>(),
            ["Active", "Todo", "Backlog", "Done", "Canceled"],
        );
        assert!(tasks.iter().any(|entry| entry.label == "Inbox"));
        for entry in tasks.iter().chain(&epics).chain(&priorities) {
            assert_eq!(entry.key, None);
            assert!(entry.hint.is_empty());
            assert!(!entry.checked);
        }
    }

    #[test]
    fn a_revealed_row_keeps_the_padding_around_it() {
        let view = Bounds::new(point(px(0.), px(100.)), size(px(200.), px(300.)));
        let row = |top: f32| Bounds::new(point(px(0.), px(top)), size(px(200.), px(30.)));

        let below = revealed_offset(row(500.), view, px(0.), px(MENU_PADDING));
        assert_eq!(px(530.) + below, view.bottom() - px(MENU_PADDING));
        let above = revealed_offset(row(120.), view, px(-200.), px(MENU_PADDING));
        assert_eq!(px(120.) + above, view.top() + px(MENU_PADDING));
        assert_eq!(
            revealed_offset(row(200.), view, px(-10.), px(MENU_PADDING)),
            px(-10.)
        );
    }

    #[test]
    fn search_sized_rows_remain_visible_through_navigation_in_both_directions() {
        let padding = px(6.);
        let view = Bounds::new(point(px(20.), px(100.)), size(px(600.), px(312.)));
        // Both ordinary results and recent results with a leading heading.
        for heading in [0., 26.] {
            let total = px(12. + heading + 35. * 50.);
            let mut offset = px(0.);
            for index in (0..35).chain((0..35).rev()) {
                let row = Bounds::new(
                    point(px(26.), px(106. + heading + index as f32 * 50.)),
                    size(px(588.), px(50.)),
                );
                offset = revealed_offset(row, view, offset, padding)
                    .clamp(view.size.height - total, px(0.));
                assert!(row.top() + offset >= view.top() + padding);
                assert!(row.bottom() + offset <= view.bottom() - padding);
                assert_eq!(revealed_offset(row, view, offset, padding), offset);
            }
        }
    }

    #[test]
    fn reveal_prioritizes_the_whole_row_in_a_short_viewport() {
        let view = Bounds::new(point(px(0.), px(100.)), size(px(200.), px(54.)));
        let row = Bounds::new(point(px(0.), px(200.)), size(px(200.), px(50.)));
        for current in [px(0.), px(-200.)] {
            let offset = revealed_offset(row, view, current, px(6.));
            assert_eq!(row.top() + offset, view.top() + px(2.));
            assert_eq!(row.bottom() + offset, view.bottom() - px(2.));
        }
    }

    #[test]
    fn tasks_that_share_a_title_are_checked_apart() {
        let (first, second) = (TaskId::new(), TaskId::new());
        let entry = |task: &TaskId| Entry::new("Same", |_, _, _| {}).task(task.clone());
        let entries = [entry(&first), entry(&second).checked(true)];
        assert!(!task_checked(&entries, &first));
        assert!(task_checked(&entries, &second));
    }

    #[test]
    fn a_highlight_skips_the_lines_that_cannot_be_picked() {
        let entry = |label: &str| Entry::new(label, |_, _, _| {});
        let entries = [
            Entry::head("Tasks"),
            entry("Sync notes"),
            entry("Async crash").off(true),
            entry("Sync"),
        ];
        let lines = Lines::rank(&entries, String::new(), None, true);
        let items = [0, 1, 2, 3].map(Shown::Item);
        assert!(lines.shown == items);
        assert!(lines.picked(0) == Some(Shown::Item(1)));
        assert!(lines.picked(1) == Some(Shown::Item(3)));
        assert!(lines.picked(2).is_none());
        assert_eq!(
            [0, 1, 2, 3].map(|at| lines.pick_of(at)),
            [None, Some(0), None, Some(1)]
        );

        // Typing drops headings and orders by closeness, not by place.
        let lines = Lines::rank(&entries, "sync".to_string(), None, true);
        assert!(lines.shown == [3, 1, 2].map(Shown::Item));
        assert_eq!(lines.picks, [0, 1]);
        let lines = Lines::rank(&entries, "syn ".to_string(), None, true);
        assert!(lines.shown.last() == Some(&Shown::Create));
        assert_eq!(lines.pick_of(3), Some(2));
    }

    #[test]
    fn what_the_text_reads_as_leads_in_place_of_the_same_entry() {
        let entry = |label: &str| Entry::new(label, |_, _, _| {});
        let entries = [entry("Today"), entry("Tomorrow")];
        let read: Read = Rc::new(move |text| (text == "to").then(|| entry("Tomorrow")));
        let lines = Lines::rank(&entries, "to".to_string(), Some(&read), false);
        assert!(lines.shown == [Shown::Read, Shown::Item(0)]);
        let first = lines.entry(&entries, lines.shown[0]).unwrap();
        assert_eq!(first.label, "Tomorrow");
        let lines = Lines::rank(&entries, String::new(), Some(&read), false);
        assert!(lines.read.is_none());
    }

    /// The labels `query` leaves, as a menu lists them.
    fn ranked<'a>(query: &str, entries: &[(&'a str, &str)]) -> Vec<&'a str> {
        let mut found: Vec<(Closeness, &str)> = entries
            .iter()
            .filter_map(|(label, hint)| Some((closeness(query, label, hint)?, *label)))
            .collect();
        found.sort_by_key(|(closeness, _)| *closeness);
        found.into_iter().map(|(_, label)| label).collect()
    }

    fn labels<'a>(labels: &[&'a str]) -> Vec<(&'a str, &'static str)> {
        labels.iter().map(|label| (*label, "")).collect()
    }

    #[test]
    fn a_word_matches_across_the_gaps_in_a_name() {
        assert!(shortest_span("claudehist", "claude-history").is_some());
        assert!(shortest_span("ch", "claude-history").is_some());
        assert!(shortest_span("claudehistz", "claude-history").is_none());
        assert!(shortest_span("hc", "ch").is_none());
    }

    #[test]
    fn the_shortest_span_is_not_always_the_first_one() {
        assert_eq!(shortest_span("ab", "a---ab"), Some((2, 4)));
        assert_eq!(shortest_span("sa", "slack-agent"), Some((3, 0)));
    }

    #[test]
    fn tighter_matches_list_first() {
        let menu = labels(&[
            "s-l-a-c-k",
            "backslack",
            "team-slack",
            "slack-agent",
            "slack",
        ]);
        assert_eq!(
            ranked("slack", &menu),
            [
                "slack",
                "slack-agent",
                "team-slack",
                "backslack",
                "s-l-a-c-k"
            ],
        );
    }

    #[test]
    fn slack_agent_leads_for_each_way_of_typing_it() {
        let menu = labels(&[
            "a-slack-agent",
            "backslack",
            "skills-agent",
            "slack-agent",
            "snack-bag",
            "support-team-agent",
        ]);
        assert_eq!(ranked("slack", &menu)[0], "slack-agent");
        assert_eq!(ranked("slack-a", &menu)[0], "slack-agent");
        assert_eq!(ranked("slackag", &menu)[0], "slack-agent");
        assert_eq!(
            ranked("sa", &menu),
            [
                "slack-agent",
                "snack-bag",
                "a-slack-agent",
                "backslack",
                "skills-agent",
                "support-team-agent",
            ],
        );
    }

    #[test]
    fn a_compact_scatter_beats_a_spread_one() {
        let menu = labels(&["slack-big-agent", "slack-agent"]);
        assert_eq!(ranked("slackag", &menu), ["slack-agent", "slack-big-agent"]);
    }

    #[test]
    fn equal_matches_keep_their_order() {
        let menu = labels(&["slack-beta", "slack-agent", "slack-alpha"]);
        assert_eq!(
            ranked("slack", &menu),
            ["slack-beta", "slack-agent", "slack-alpha"],
        );
    }

    #[test]
    fn a_hint_counts_below_the_label_and_above_a_scatter() {
        let menu = [("sl-a-ck", ""), ("inbox", "slack"), ("team-slack", "")];
        assert_eq!(ranked("slack", &menu), ["team-slack", "inbox", "sl-a-ck"]);
    }

    #[test]
    fn a_hint_never_matches_loosely() {
        assert_eq!(closeness("slk", "inbox", "slack"), None);
    }

    #[test]
    fn an_equal_scatter_prefers_the_earlier_start() {
        let menu = labels(&["a-slack-agent", "slack-agent"]);
        assert_eq!(ranked("slackag", &menu), ["slack-agent", "a-slack-agent"]);
    }

    #[test]
    fn segments_end_at_any_separator() {
        let menu = labels(&["reagent", "slack_agent", "slack agent", "slack-agent"]);
        assert_eq!(
            ranked("agent", &menu),
            ["slack_agent", "slack agent", "slack-agent", "reagent"],
        );
    }

    #[test]
    fn the_whole_query_counts_before_its_words() {
        let menu = labels(&["agent slack", "slack agent tools", "slack agent"]);
        assert_eq!(
            ranked("slack agent", &menu),
            ["slack agent", "slack agent tools", "agent slack"],
        );
    }

    #[test]
    fn the_loosest_word_decides() {
        let menu = labels(&["sxlxaxcxk one", "one slack"]);
        assert_eq!(ranked("one slack", &menu), ["one slack", "sxlxaxcxk one"]);
    }

    #[test]
    fn every_word_must_match() {
        assert_eq!(closeness("slack zebra", "slack-agent", ""), None);
        assert_eq!(
            closeness("slack zebra", "slack-agent", "zebra"),
            Some(Closeness::Hint)
        );
    }
}
