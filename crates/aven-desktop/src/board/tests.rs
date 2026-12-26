//! The columns layout: its scroll bookkeeping, and the whole window driven
//! with wheel, trackpad, pointer and keyboard events.
use std::time::Duration;

use aven_core::choices::TaskPriority;
use aven_host::store::TaskQuery;
use gpui::{
    Bounds, Modifiers, MouseMoveEvent, ScrollDelta, TestAppContext, TouchPhase, VisualTestContext,
    WindowHandle, size,
};
use tokio::sync::mpsc;

use super::*;
use crate::adapter::{Byline, Command, DateTone, Prefs, Reply, ReplyBody, Request};
use crate::session::Session;

fn ids(count: usize) -> Vec<TaskId> {
    (0..count).map(|_| TaskId::new()).collect()
}

fn cards(ids: &[TaskId]) -> Vec<Card> {
    let card = |id: &TaskId| Card {
        id: id.clone(),
        title: "Title".to_string(),
    };
    ids.iter().map(card).collect()
}

/// A column of `ids` scrolled 10 px into the card at `top`.
fn column(ids: &[TaskId], top: usize) -> Column {
    let mut column = Column {
        name: "Todo".to_string(),
        cards: Vec::new(),
        list: ListState::new(0, ListAlignment::Top, gpui::px(OVERDRAW)),
    };
    column.update(cards(ids), None);
    column.list.scroll_to(ListOffset {
        item_ix: top,
        offset_in_item: gpui::px(10.),
    });
    column
}

fn top(column: &Column) -> (usize, f32) {
    let top = column.list.logical_scroll_top();
    assert_eq!(column.list.item_count(), column.cards.len());
    (top.item_ix, f32::from(top.offset_in_item))
}

#[test]
fn a_refresh_keeps_the_first_card_in_view_where_it_is() {
    let all = ids(8);
    let mut column = column(&all[1..7], 2);
    assert_eq!(top(&column), (2, 10.));
    // One card arrives on top, one leaves from above and one from below.
    let next = [&all[..2], &all[3..6], &all[7..]].concat();
    column.update(cards(&next), None);
    assert_eq!(top(&column), (2, 10.));
    assert_eq!(column.cards[2].id, all[3]);

    let mut renamed = cards(&next);
    renamed[0].title = "A longer title".to_string();
    renamed[2].title = "A longer title".to_string();
    column.update(renamed, None);
    assert_eq!(top(&column), (2, 10.));
}

#[test]
fn a_card_that_leaves_from_the_top_of_the_view_is_replaced_by_the_next() {
    let all = ids(6);
    let mut left = column(&all, 2);
    left.update(cards(&[&all[..2], &all[3..]].concat()), Some(&all[2]));
    assert_eq!(top(&left), (2, 10.));

    // The view does not follow a card the user moved within its column.
    let mut reordered = column(&all, 2);
    let next = [&all[2..3], &all[..2], &all[3..]].concat();
    reordered.update(cards(&next), Some(&all[2]));
    assert_eq!(top(&reordered), (3, 10.));
}

#[test]
fn cards_added_to_a_column_at_its_start_show() {
    let all = ids(4);
    let mut column = column(&all[1..], 0);
    column.list.scroll_to(ListOffset::default());
    column.update(cards(&all), None);
    assert_eq!(top(&column), (0, 0.));
}

#[test]
fn another_workspace_keeps_the_place_and_an_emptied_column_starts_over() {
    let mut column = column(&ids(6), 3);
    column.update(cards(&ids(5)), None);
    assert_eq!(top(&column), (3, 10.));
    column.update(Vec::new(), None);
    assert_eq!(top(&column), (0, 0.));
}

#[test]
fn a_column_keeps_its_scroll_when_the_one_before_it_goes() {
    let group = |name: &str, rows: Vec<usize>| Group {
        name: name.to_string(),
        hint: String::new(),
        rows,
        lane: None,
    };
    let mut snapshot = Snapshot::default();
    snapshot.view.columns = true;
    snapshot.groups = vec![group("Inbox", Vec::new()), group("Todo", Vec::new())];
    let mut board = Board::default();
    board.update(&snapshot, None);
    let todo = board.columns[1].list.clone();
    snapshot.groups.remove(0);
    board.update(&snapshot, None);
    assert_eq!(board.columns.len(), 1);
    // A clone of a list state shares its scroll position.
    todo.splice(0..0, 3);
    assert_eq!(board.columns[0].list.item_count(), 3);

    snapshot.view.columns = false;
    board.update(&snapshot, None);
    assert!(board.columns.is_empty());
}

fn task(number: usize, status: TaskStatus) -> TaskRow {
    TaskRow {
        id: TaskId::new(),
        reference: format!("APP-{number}"),
        project: "APP".to_string(),
        project_key: "app".to_string(),
        // From one line to several, so that cards differ in height.
        title: format!(
            "Task {number}{}",
            " with a longer title".repeat(number * 7 % 5)
        ),
        status,
        priority: TaskPriority::None,
        reason: None,
        blocked: false,
        recurring: false,
        series: None,
        progress: None,
        labels: Vec::new(),
        due: String::new(),
        available: "Now".to_string(),
        date_tone: DateTone::Plain,
        deleted: false,
        is_epic: false,
        epic: None,
        created: None,
        updated: None,
        byline: Byline {
            created_ago: String::new(),
            created_on: String::new(),
            source: None,
            updated_ago: None,
        },
        activity: Vec::new(),
    }
}

const LANES: [(&str, TaskStatus); 5] = [
    ("Inbox", TaskStatus::Inbox),
    ("Backlog", TaskStatus::Backlog),
    ("Todo", TaskStatus::Todo),
    ("Active", TaskStatus::Active),
    ("Done", TaskStatus::Done),
];

/// `count` tasks in each column but the last, which is empty.
pub(crate) fn snapshot(count: usize) -> Snapshot {
    let mut snapshot = Snapshot::default();
    snapshot.view.query = TaskQuery::Open;
    snapshot.view.columns = true;
    for (lane, (name, status)) in LANES.into_iter().enumerate() {
        let first = snapshot.tasks.len();
        if lane < 4 {
            let tasks = (first..first + count).map(|number| task(number, status));
            snapshot.tasks.extend(tasks);
        }
        snapshot.groups.push(Group {
            name: name.to_string(),
            hint: String::new(),
            rows: (first..snapshot.tasks.len()).collect(),
            lane: Some(status),
        });
    }
    snapshot
}

pub(crate) struct BoardWindow {
    pub(crate) cx: VisualTestContext,
    pub(crate) window: WindowHandle<Root>,
    pub(crate) replies: mpsc::UnboundedSender<Reply>,
    pub(crate) requests: mpsc::UnboundedReceiver<Request>,
    _directory: tempfile::TempDir,
}

impl BoardWindow {
    pub(crate) fn open(snapshot: Snapshot, width: f32, cx: &mut TestAppContext) -> Self {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::keymap::Keymap::default().install(cx);
        });
        let (request, requests) = mpsc::unbounded_channel();
        let (replies, reply) = mpsc::unbounded_channel();
        let session = Session::new(snapshot, request);
        let directory = tempfile::tempdir().unwrap();
        let prefs = Prefs {
            nav_open: false,
            details_open: false,
            ..Prefs::default()
        };
        let path = directory.path().join("desktop-prefs.json");
        let window = cx.open_window(size(gpui::px(width), gpui::px(900.)), |window, cx| {
            Root::new(session, reply, prefs, path, window, cx)
        });
        let mut this = Self {
            cx: VisualTestContext::from_window(window.into(), cx),
            window,
            replies,
            requests,
            _directory: directory,
        };
        this.cx.update(|window, _| window.activate_window());
        this.cx.run_until_parked();
        this
    }

    fn board<R>(&mut self, read: impl FnOnce(&Board) -> R) -> R {
        self.window
            .update(&mut self.cx, |root, _, _| read(&root.board))
            .unwrap()
    }

    /// The scroll position of a column: the card at the top, and how far into it.
    fn top(&mut self, column: usize) -> ListOffset {
        self.board(|board| board.columns[column].list.logical_scroll_top())
    }

    fn tops(&mut self) -> Vec<ListOffset> {
        (0..LANES.len()).map(|column| self.top(column)).collect()
    }

    fn view(&mut self, column: usize) -> Bounds<Pixels> {
        self.board(|board| board.columns[column].list.viewport_bounds())
    }

    /// Where a card is, if the column has measured it and not scrolled past it.
    fn card(&mut self, column: usize, card: usize) -> Option<Bounds<Pixels>> {
        self.board(|board| board.columns[column].list.bounds_for_item(card))
    }

    /// A point on a card, under its top gap.
    fn on_card(&mut self, column: usize, card: usize) -> Point<Pixels> {
        let bounds = self.card(column, card).expect("a card on screen");
        bounds.origin + point(gpui::px(30.), gpui::px(CARD_GAP + 6.))
    }

    fn in_column(&mut self, column: usize) -> Point<Pixels> {
        self.view(column).center()
    }

    fn scroll(&mut self, position: Point<Pixels>, delta: ScrollDelta, touch_phase: TouchPhase) {
        self.cx.simulate_event(ScrollEvent {
            position,
            delta,
            touch_phase,
            ..ScrollEvent::default()
        });
    }

    /// One trackpad packet.
    fn packet(&mut self, position: Point<Pixels>, x: f32, y: f32, phase: TouchPhase) {
        let delta = ScrollDelta::Pixels(point(gpui::px(x), gpui::px(y)));
        self.scroll(position, delta, phase);
    }

    /// A two-finger swipe as macOS reports it: fingers down with no travel,
    /// travel, fingers up with none, then momentum that carries no phase.
    /// Returns the distance it covered.
    fn swipe(&mut self, position: Point<Pixels>, x: f32, y: f32) -> Point<f32> {
        let mut total = point(0., 0.);
        self.packet(position, 0., 0., TouchPhase::Started);
        for step in 1..=8 {
            let part = step as f32 / 8.;
            self.packet(position, x * part, y * part, TouchPhase::Moved);
            total += point(x * part, y * part);
        }
        self.packet(position, 0., 0., TouchPhase::Ended);
        let mut part = 0.9;
        while (x.abs().max(y.abs())) * part > 0.5 {
            self.packet(position, x * part, y * part, TouchPhase::Moved);
            total += point(x * part, y * part);
            part *= 0.85;
        }
        self.packet(position, 0., 0., TouchPhase::Moved);
        total
    }

    fn press(&mut self, position: Point<Pixels>) {
        self.cx
            .simulate_mouse_down(position, MouseButton::Left, Modifiers::default());
    }

    fn drag(&mut self, position: Point<Pixels>) {
        self.cx.simulate_event(MouseMoveEvent {
            position,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        });
    }

    /// Presses on a card and moves far enough to pick it up.
    fn pick_up(&mut self, column: usize, card: usize) {
        let at = self.on_card(column, card);
        self.press(at);
        self.drag(at + point(gpui::px(8.), gpui::px(8.)));
        assert!(self.cx.update(|_, cx| cx.has_active_drag()));
    }

    fn release(&mut self, position: Point<Pixels>) {
        self.drag(position);
        self.cx
            .simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
        assert!(!self.cx.update(|_, cx| cx.has_active_drag()));
    }

    /// The status writes since the last call.
    fn writes(&mut self) -> Vec<(TaskId, TaskStatus)> {
        let mut writes = Vec::new();
        while let Ok(request) = self.requests.try_recv() {
            if let Command::SetStatus(id, status) = request.command {
                writes.push((id, status));
            }
        }
        writes
    }

    fn take(&mut self, snapshot: &Snapshot) {
        let body = ReplyBody::List(Box::new(snapshot.clone()));
        let request = u64::MAX;
        self.replies.send(Reply { request, body }).unwrap();
        self.cx.run_until_parked();
    }

    /// Takes the list a new task arrived in and selects the task, as the store
    /// reports a task made here: with no frame between the two.
    fn create(&mut self, snapshot: &Snapshot, id: &TaskId) {
        let list = ReplyBody::List(Box::new(snapshot.clone()));
        let replies = [list, ReplyBody::Select(id.clone())];
        self.window
            .update(&mut self.cx, |root, window, cx| {
                for body in replies {
                    let request = u64::MAX;
                    root.take_reply(Reply { request, body }, window, cx);
                }
            })
            .unwrap();
        self.cx.run_until_parked();
    }

    /// Fails unless all of a card is inside its column's viewport.
    fn assert_in_view(&mut self, column: usize, card: usize) {
        let bounds = self.card(column, card).expect("a card on screen");
        let view = self.view(column);
        assert!(bounds.top() >= view.top() - gpui::px(0.01), "card {card}");
        assert!(bounds.bottom() <= view.bottom(), "card {card}");
    }

    fn selected(&mut self) -> TaskId {
        self.window
            .update(&mut self.cx, |root, _, _| root.session.selected.clone())
            .unwrap()
            .expect("a selection")
    }

    /// Fails if a column shows a hole, a gap or the wrong cards.
    fn check(&mut self, snapshot: &Snapshot) {
        for (column, group) in snapshot.groups.iter().enumerate() {
            let view = self.view(column);
            let shown = self.board(|board| {
                let ids = board.columns[column]
                    .cards
                    .iter()
                    .map(|card| card.id.clone());
                ids.collect::<Vec<_>>()
            });
            let ids = group.rows.iter().map(|row| snapshot.tasks[*row].id.clone());
            assert!(ids.eq(shown), "column {column} has other cards");
            let mut top = self.top(column).item_ix;
            if group.rows.is_empty() {
                continue;
            }
            let first = self.card(column, top).expect("the first card in view");
            assert!(first.top() <= view.top(), "a hole above column {column}");
            let mut bottom = first.top();
            while bottom < view.bottom() && top < group.rows.len() {
                let bounds = self.card(column, top).expect("a card in view");
                assert!((bounds.top() - bottom).abs() < gpui::px(0.01));
                bottom = bounds.bottom();
                top += 1;
            }
            let start = self.top(column) == ListOffset::default();
            assert!(
                start || bottom + gpui::px(CARD_GAP + 0.01) >= view.bottom(),
                "a hole below column {column}"
            );
        }
    }
}

/// Wide enough for five columns side by side, and too narrow for them.
const WIDE: f32 = 1440.;
const NARROW: f32 = 700.;

#[gpui::test]
fn only_cards_near_the_viewport_are_laid_out(cx: &mut TestAppContext) {
    let mut window = BoardWindow::open(snapshot(500), WIDE, cx);
    let measured = window.board(|board| {
        let list = &board.columns[0].list;
        (0..500)
            .filter(|card| list.bounds_for_item(*card).is_some())
            .count()
    });
    assert!((10..60).contains(&measured), "{measured}");
}

#[gpui::test]
fn a_dragged_card_takes_the_status_of_the_column_it_lands_on(cx: &mut TestAppContext) {
    let snapshot = snapshot(40);
    let mut window = BoardWindow::open(snapshot.clone(), WIDE, cx);
    for (target, (_, status)) in LANES.into_iter().enumerate() {
        window.writes();
        window.pick_up(2, 1);
        let landing = window.in_column(target);
        window.release(landing);
        let id = snapshot.tasks[snapshot.groups[2].rows[1]].id.clone();
        let expected = (target != 2).then_some((id, status));
        assert_eq!(window.writes(), Vec::from_iter(expected), "onto {target}");
        // The write was not answered; put the card back for the next round.
        window.take(&snapshot);
        window
            .window
            .update(&mut window.cx, |root, _, _| {
                root.session.snapshot = snapshot.clone();
            })
            .unwrap();
    }
}

#[gpui::test]
fn a_drag_outlives_its_card_scrolling_away_and_the_list_refreshing(cx: &mut TestAppContext) {
    let mut snapshot = snapshot(200);
    let mut window = BoardWindow::open(snapshot.clone(), WIDE, cx);
    window.writes();
    window.pick_up(2, 1);
    let held = window.in_column(2);
    window.drag(held);
    for _ in 0..40 {
        window.packet(held, 0., -60., TouchPhase::Moved);
        // macOS repeats the last drag position while the button is down.
        window.drag(held);
    }
    assert!(window.top(2).item_ix > 10);
    assert_eq!(window.card(2, 1), None);
    window.check(&snapshot);

    let dragged = snapshot.tasks[snapshot.groups[2].rows[1]].id.clone();
    let kept = window.top(2);
    snapshot.groups[2].rows.remove(0);
    window.take(&snapshot);
    assert_eq!(window.top(2).item_ix, kept.item_ix - 1);
    assert_eq!(window.top(2).offset_in_item, kept.offset_in_item);

    let empty = window.in_column(4);
    window.release(empty);
    assert_eq!(window.writes(), [(dragged, TaskStatus::Done)]);
}

#[gpui::test]
fn a_trackpad_swipe_and_its_momentum_move_a_column_by_their_distance(cx: &mut TestAppContext) {
    let snapshot = snapshot(300);
    let mut window = BoardWindow::open(snapshot.clone(), WIDE, cx);
    let at = window.in_column(1);
    let others = window.tops();
    // Card 0 stays measured, so the distance from it is the scroll position.
    let first = window.card(1, 0).unwrap().top();
    let total = window.swipe(at, -1.5, -20.);
    let offset = window.board(|board| {
        let list = &board.columns[1].list;
        f32::from(list.scroll_px_offset_for_scrollbar().y)
    });
    assert!(
        (offset - total.y).abs() < 0.05,
        "{offset} is not {}",
        total.y
    );
    window.check(&snapshot);
    window.swipe(at, 1.5, 20.);
    window.swipe(at, 0., 5.);
    assert_eq!(window.card(1, 0).unwrap().top(), first);
    assert_eq!(window.tops(), others);
}

#[gpui::test]
fn a_gesture_scrolls_the_column_or_the_columns_but_not_both(cx: &mut TestAppContext) {
    let snapshot = snapshot(300);
    let mut window = BoardWindow::open(snapshot.clone(), NARROW, cx);
    let across =
        |window: &mut BoardWindow| window.board(|board| f32::from(board.across.offset().x));
    let at = window.in_column(1);
    let still = window.tops();

    window.swipe(at, -20., -6.);
    assert!(across(&mut window) < -100.);
    assert_eq!(window.tops(), still, "a sideways swipe scrolled a column");

    let before = across(&mut window);
    let at = window.in_column(2);
    window.swipe(at, -6., -20.);
    assert_eq!(across(&mut window), before, "a column took the board along");
    assert!(window.top(2).item_ix > 0);
    let scrolled = window.top(2);

    // Wheel notches come in lines, and with Shift held they come sideways.
    window.scroll(at, ScrollDelta::Lines(point(0., -3.)), TouchPhase::Moved);
    assert_eq!(across(&mut window), before);
    assert_ne!(window.top(2), scrolled);
    let scrolled = window.top(2);
    window.scroll(at, ScrollDelta::Lines(point(3., 0.)), TouchPhase::Moved);
    assert!(across(&mut window) > before);
    assert_eq!(window.top(2), scrolled);
    window.check(&snapshot);
}

#[gpui::test]
fn a_slow_swipe_that_starts_with_drift_still_scrolls(cx: &mut TestAppContext) {
    let mut window = BoardWindow::open(snapshot(100), NARROW, cx);
    let at = window.in_column(1);
    window.packet(at, 0., 0., TouchPhase::Started);
    window.packet(at, -1., 0., TouchPhase::Started);
    for _ in 0..40 {
        window.packet(at, 0., -1., TouchPhase::Moved);
    }
    let list = window.board(|board| board.columns[1].list.clone());
    let offset = f32::from(list.scroll_px_offset_for_scrollbar().y);
    assert!((-40. ..=-38.).contains(&offset), "{offset}");

    // Turning without lifting the fingers changes axis within a few packets.
    for _ in 0..12 {
        window.packet(at, -10., 1., TouchPhase::Moved);
    }
    let across = window.board(|board| board.across.offset().x);
    assert!(across < gpui::px(-100.), "{across}");
}

#[gpui::test]
fn a_swipe_that_wavers_keeps_its_axis(cx: &mut TestAppContext) {
    let mut window = BoardWindow::open(snapshot(100), NARROW, cx);
    let at = window.in_column(1);
    window.packet(at, 0., 0., TouchPhase::Started);
    let steady = [(0., -8.); 10];
    // One stray packet, then a long slant just past the diagonal.
    let wavering = [(-9., -6.)].into_iter().chain([(-6., -5.); 20]);
    for (x, y) in steady.into_iter().chain(wavering) {
        window.packet(at, x, y, TouchPhase::Moved);
        assert_eq!(window.board(|board| board.across.offset().x), gpui::px(0.));
    }
    let list = window.board(|board| board.columns[1].list.clone());
    let offset = f32::from(list.scroll_px_offset_for_scrollbar().y);
    assert!((offset + 186.).abs() < 0.5, "{offset}");
}

#[gpui::test]
fn a_wheel_over_a_short_column_moves_the_columns(cx: &mut TestAppContext) {
    let mut window = BoardWindow::open(snapshot(2), NARROW, cx);
    let at = window.in_column(1);
    window.scroll(at, ScrollDelta::Lines(point(0., -3.)), TouchPhase::Moved);
    let across = window.board(|board| board.across.offset().x);
    assert!(across < gpui::px(0.));
}

#[gpui::test]
fn a_flick_past_the_measured_cards_lands_near_its_distance(cx: &mut TestAppContext) {
    let snapshot = snapshot(500);
    let mut window = BoardWindow::open(snapshot.clone(), WIDE, cx);
    let at = window.in_column(1);
    let height = |window: &mut BoardWindow, cards: std::ops::Range<usize>| {
        // What the skipped cards take, measured by walking over them.
        let mut total = 0.;
        for card in cards {
            window.board(|board| {
                board.columns[1].list.scroll_to(ListOffset {
                    item_ix: card,
                    offset_in_item: gpui::px(0.),
                });
            });
            window.cx.update(|window, _| window.refresh());
            window.cx.run_until_parked();
            total += f32::from(window.card(1, card).unwrap().size.height);
        }
        total
    };
    window.packet(at, 0., -9000., TouchPhase::Moved);
    window.check(&snapshot);
    let landed = window.top(1);
    let distance = height(&mut window, 0..landed.item_ix) + f32::from(landed.offset_in_item);
    assert!((6000. ..12000.).contains(&distance), "{distance}");

    // Two packets in one frame go on from there, not back.
    let (first, second) = window
        .window
        .update(&mut window.cx, |root, _, _| {
            let column = &root.board.columns[1];
            column.scroll(gpui::px(-3000.));
            let first = column.list.logical_scroll_top().item_ix;
            column.scroll(gpui::px(-3000.));
            (first, column.list.logical_scroll_top().item_ix)
        })
        .unwrap();
    assert!(second > first + 10, "{first} then {second}");

    for _ in 0..12 {
        window.packet(at, 0., -9000., TouchPhase::Moved);
        window.check(&snapshot);
    }
    let last = window.card(1, 499).expect("the last card at the end");
    let view = window.view(1);
    assert!((last.bottom() + gpui::px(CARD_GAP) - view.bottom()).abs() < gpui::px(0.05));
    for _ in 0..20 {
        window.packet(at, 0., 9000., TouchPhase::Moved);
        window.check(&snapshot);
    }
    assert_eq!(window.top(1), ListOffset::default());
}

#[gpui::test]
fn the_keyboard_keeps_the_selected_card_in_view_and_a_click_scrolls_nothing(
    cx: &mut TestAppContext,
) {
    let snapshot = snapshot(60);
    let mut window = BoardWindow::open(snapshot.clone(), WIDE, cx);
    let order: Vec<usize> = snapshot.ordered().collect();
    for (keys, steps) in [("down", 1..130_usize), ("up", 0..129)] {
        let steps: Vec<usize> = if keys == "up" {
            steps.rev().collect()
        } else {
            steps.collect()
        };
        for step in steps {
            window.cx.simulate_keystrokes(keys);
            assert_eq!(window.selected(), snapshot.tasks[order[step]].id);
            let (column, card) = (step / 60, step % 60);
            let bounds = window.card(column, card).expect("the selected card");
            let view = window.view(column);
            assert!(bounds.top() >= view.top() - gpui::px(0.01), "{keys} {step}");
            assert!(bounds.bottom() <= view.bottom(), "{keys} {step}");
        }
    }

    let at = window.in_column(1);
    window.packet(at, 0., -333., TouchPhase::Moved);
    let still = window.tops();
    let view = window.view(1);
    window.press(point(at.x, view.bottom() - gpui::px(20.)));
    let column = &snapshot.groups[1].rows;
    let selected = window.selected();
    assert!(column.iter().any(|row| snapshot.tasks[*row].id == selected));
    assert_eq!(window.tops(), still);
}

#[gpui::test]
fn any_mix_of_scrolling_and_refreshing_shows_the_right_cards(cx: &mut TestAppContext) {
    let mut snapshot = snapshot(120);
    let mut window = BoardWindow::open(snapshot.clone(), WIDE, cx);
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut below = |limit: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % limit as u64) as usize
    };
    for _ in 0..400 {
        let column = below(4);
        let rows = snapshot.groups[column].rows.len();
        match below(8) {
            0 if rows > 0 => {
                let row = below(rows);
                snapshot.groups[column].rows.remove(row);
                window.take(&snapshot);
            }
            1 => {
                snapshot.tasks.push(task(below(1000), LANES[column].1));
                let new = snapshot.tasks.len() - 1;
                snapshot.groups[column].rows.insert(below(rows + 1), new);
                window.take(&snapshot);
            }
            2 if rows > 0 => {
                let row = snapshot.groups[column].rows.remove(below(rows));
                let to = below(5);
                let end = snapshot.groups[to].rows.len();
                snapshot.groups[to].rows.insert(below(end + 1), row);
                window.take(&snapshot);
            }
            3 if rows > 0 => {
                let row = snapshot.groups[column].rows[below(rows)];
                snapshot.tasks[row].title = "Renamed ".repeat(1 + below(20));
                window.take(&snapshot);
            }
            kind => {
                let at = window.in_column(column);
                let far = if kind == 7 { 4000 } else { 200 };
                let delta = below(far) as f32 - far as f32 / 2.;
                window.packet(at, 0., delta, TouchPhase::Started);
            }
        }
        window.check(&snapshot);
    }
}

#[gpui::test]
fn extending_marks_with_the_keyboard_keeps_the_selected_card_in_view(cx: &mut TestAppContext) {
    let snapshot = snapshot(60);
    let mut window = BoardWindow::open(snapshot.clone(), WIDE, cx);
    let order: Vec<usize> = snapshot.ordered().collect();
    for (keys, steps) in [
        ("shift-j", (1..90).collect::<Vec<usize>>()),
        ("shift-k", (0..89).rev().collect()),
    ] {
        for step in steps {
            window.cx.simulate_keystrokes(keys);
            assert_eq!(window.selected(), snapshot.tasks[order[step]].id);
            window.assert_in_view(step / 60, step % 60);
        }
    }
}

#[gpui::test]
fn a_flick_after_a_jump_does_not_skip_the_cards_between(cx: &mut TestAppContext) {
    let snapshot = snapshot(500);
    let mut window = BoardWindow::open(snapshot.clone(), WIDE, cx);
    let at = window.in_column(1);
    let jump = |window: &mut BoardWindow, card: usize| {
        window.board(|board| {
            board.columns[1].list.scroll_to(ListOffset {
                item_ix: card,
                offset_in_item: gpui::px(0.),
            });
        });
        window.cx.update(|window, _| window.refresh());
        window.cx.run_until_parked();
    };
    // The cards at both places are measured, and none between them.
    jump(&mut window, 300);
    window.packet(at, 0., 1500., TouchPhase::Moved);
    let up = window.top(1).item_ix;
    assert!((270..295).contains(&up), "{up}");
    window.check(&snapshot);

    jump(&mut window, 0);
    window.packet(at, 0., -2400., TouchPhase::Moved);
    let down = window.top(1).item_ix;
    assert!((15..50).contains(&down), "{down}");
    window.check(&snapshot);
}

#[gpui::test]
fn a_new_task_already_in_view_scrolls_nothing(cx: &mut TestAppContext) {
    let mut snapshot = snapshot(60);
    let mut window = BoardWindow::open(snapshot.clone(), WIDE, cx);
    for (row, shown) in [(3, true), (40, false)] {
        let before = window.top(0);
        snapshot.tasks.push(task(1000 + row, TaskStatus::Inbox));
        let new = snapshot.tasks.len() - 1;
        snapshot.groups[0].rows.insert(row, new);
        window.create(&snapshot, &snapshot.tasks[new].id);
        assert_eq!(window.selected(), snapshot.tasks[new].id);
        window.assert_in_view(0, row);
        assert_eq!(window.top(0) == before, shown);
    }
}

#[gpui::test]
fn a_card_revealed_behind_an_open_task_moves_no_columns_later(cx: &mut TestAppContext) {
    let mut snapshot = snapshot(3);
    let all = snapshot.clone();
    let mut window = BoardWindow::open(snapshot.clone(), NARROW, cx);
    window.cx.simulate_keystrokes("enter");
    for _ in 0..11 {
        window.cx.simulate_keystrokes("j");
    }
    snapshot.groups.truncate(2);
    window.take(&snapshot);
    window.cx.simulate_keystrokes("escape");
    window.take(&all);
    let across = window.board(|board| board.across.offset().x);
    assert_eq!(across, gpui::px(0.));
}

#[gpui::test]
fn a_pause_ends_a_gesture_that_reports_no_phases(cx: &mut TestAppContext) {
    let mut window = BoardWindow::open(snapshot(100), NARROW, cx);
    let at = window.in_column(1);
    for _ in 0..20 {
        window.packet(at, 0., -20., TouchPhase::Moved);
    }
    window.cx.executor().advance_clock(Duration::from_secs(1));
    let still = window.top(1);
    for _ in 0..5 {
        window.packet(at, -6., -1., TouchPhase::Moved);
    }
    assert_eq!(window.top(1), still);
    let across = window.board(|board| board.across.offset().x);
    assert_eq!(across, gpui::px(-30.));
}
