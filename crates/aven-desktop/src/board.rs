//! The columns layout: the view's groups side by side, with cards to drag.
use std::collections::HashMap;
use std::time::{Duration, Instant};

use accesskit::Role;
use aven_core::choices::TaskStatus;
use aven_core::ids::TaskId;
use gpui::{
    App, Axis, Context, FontWeight, ListAlignment, ListOffset, ListState, MouseButton,
    MouseDownEvent, Pixels, Point, Render, ScrollDelta, ScrollEvent, ScrollHandle, TouchPhase,
    Window, canvas, div, list, point, prelude::*,
};

use crate::adapter::{Group, Snapshot, TaskRow};
use crate::kit::*;
use crate::shell::Root;
use crate::theme::{Theme, theme};

const COLUMN_BASIS: f32 = 200.;
/// Around and between the cards of a column.
const CARD_GAP: f32 = 6.;
/// How far past the viewport a column measures its cards.
const OVERDRAW: f32 = 600.;
/// What a card and its gap take when it has not been measured: two lines of
/// title in the text size's own pixels.
const TYPICAL_CARD: f32 = 83.;

/// What the columns layout keeps between frames.
#[derive(Default)]
pub(crate) struct Board {
    columns: Vec<Column>,
    /// Scrolls the columns sideways.
    across: ScrollHandle,
    /// Holds a trackpad gesture to one axis, whichever column it is over.
    gesture: Gesture,
    /// A card to bring into view once its column has measured it.
    awaited: Option<TaskId>,
}

/// The axis a scroll gesture follows, from its recent travel. GPUI's
/// `OngoingScroll` holds on to the axis of the first packet until one of 6 px
/// arrives, so a slow swipe that starts with a pixel of drift goes nowhere.
#[derive(Default)]
struct Gesture {
    travel: Point<f32>,
    axis: Option<Axis>,
    last: Option<Instant>,
}

impl Gesture {
    /// How much of the earlier travel still counts at the next packet.
    const MEMORY: f32 = 0.8;
    /// How many times farther the other axis has to go to take over.
    const TURN: f32 = 1.5;
    /// A pause that ends a gesture. Wayland and X11 report no phases.
    const GAP: Duration = Duration::from_millis(250);

    fn axis(&mut self, event: &ScrollEvent, delta: Point<Pixels>, now: Instant) -> Axis {
        let (x, y) = (f32::from(delta.x.abs()), f32::from(delta.y.abs()));
        let longer = |x: f32, y: f32| {
            if x > y {
                Axis::Horizontal
            } else {
                Axis::Vertical
            }
        };
        // Every notch of a wheel is a gesture of its own.
        if matches!(event.delta, ScrollDelta::Lines(_)) {
            *self = Self::default();
            return longer(x, y);
        }
        // Momentum follows the fingers' lift and keeps their axis.
        let paused = |last| now.saturating_duration_since(last) >= Self::GAP;
        if event.touch_phase == TouchPhase::Started || self.last.is_some_and(paused) {
            *self = Self::default();
        }
        self.last = Some(now);
        self.travel = point(
            self.travel.x * Self::MEMORY + x,
            self.travel.y * Self::MEMORY + y,
        );
        let Point { x, y } = self.travel;
        let axis = match self.axis {
            Some(Axis::Horizontal) if y > x * Self::TURN => Axis::Vertical,
            Some(Axis::Vertical) if x > y * Self::TURN => Axis::Horizontal,
            Some(axis) => axis,
            None if x == y => return Axis::Vertical,
            None => longer(x, y),
        };
        self.axis = Some(axis);
        axis
    }
}

/// What a card's height depends on, and which card it is.
#[derive(PartialEq)]
struct Card {
    id: TaskId,
    title: String,
}

struct Column {
    name: String,
    /// The cards `list` has entries for.
    cards: Vec<Card>,
    list: ListState,
}

impl Board {
    /// Takes the cards of a new snapshot. Each column stays where it was
    /// scrolled to. `moved` is the task a local write moved, if one did.
    pub(crate) fn update(&mut self, snapshot: &Snapshot, moved: Option<&TaskId>) {
        if !snapshot.view.columns {
            *self = Self::default();
            return;
        }
        let mut old = std::mem::take(&mut self.columns);
        for group in &snapshot.groups {
            let known = old.iter().position(|column| column.name == group.name);
            let mut column = known.map_or_else(
                || Column {
                    name: group.name.clone(),
                    cards: Vec::new(),
                    list: ListState::new(0, ListAlignment::Top, gpui::px(OVERDRAW)),
                },
                |at| old.remove(at),
            );
            let cards = group.rows.iter().map(|row| {
                let task = &snapshot.tasks[*row];
                Card {
                    id: task.id.clone(),
                    title: task.title.clone(),
                }
            });
            column.update(cards.collect(), moved);
            self.columns.push(column);
        }
    }

    /// Measures every card again, for a new text size.
    pub(crate) fn remeasure(&self) {
        for column in &self.columns {
            column.list.remeasure();
        }
    }

    /// Scrolls everything back to the start.
    pub(crate) fn rewind(&mut self) {
        // A fresh handle also forgets a column it was asked to scroll to.
        self.across = ScrollHandle::new();
        self.awaited = None;
        for column in &self.columns {
            column.list.scroll_to(ListOffset::default());
        }
    }

    fn find(&self, id: &TaskId) -> Option<(usize, usize)> {
        self.columns.iter().enumerate().find_map(|(index, column)| {
            let card = column.cards.iter().position(|card| card.id == *id)?;
            Some((index, card))
        })
    }

    /// Scrolls as little as shows all of the card.
    pub(crate) fn reveal(&mut self, id: &TaskId) {
        self.awaited = None;
        if let Some((index, card)) = self.find(id) {
            self.across.scroll_to_item(index);
            // A card that just arrived may be in view already.
            if !self.columns[index].reveal(card) {
                self.awaited = Some(id.clone());
            }
        }
    }

    /// Reveals the awaited card after a layout, which measured it if it is
    /// anywhere near the view.
    fn reveal_awaited(&mut self) {
        if let Some((index, card)) = self.awaited.take().and_then(|id| self.find(&id)) {
            let column = &self.columns[index];
            if !column.reveal(card) {
                column.scroll_to_card(card);
            }
        }
    }

    /// Scrolls along the gesture's axis: the column under the pointer, or the
    /// columns sideways. Returns whether anything moved, and whether the event
    /// is used up.
    fn scroll(&mut self, column: usize, event: &ScrollEvent, now: Instant) -> (bool, bool) {
        let delta = event.delta.pixel_delta(px(UI_LINE_HEIGHT).round());
        if self.gesture.axis(event, delta, now) == Axis::Horizontal {
            let before = self.across.offset();
            let max = self.across.max_offset().x;
            let x = (before.x + delta.x).clamp(-max, gpui::px(0.));
            self.across.set_offset(point(x, before.y));
            return (x != before.x, true);
        }
        let column = &self.columns[column];
        let moved = column.scroll(delta.y);
        // Over a column with nothing to scroll, a wheel moves the columns.
        (moved, moved || column.scrolls())
    }
}

impl Column {
    /// Replaces only the entries that changed, so the others keep their
    /// measured heights.
    fn update(&mut self, cards: Vec<Card>, moved: Option<&TaskId>) {
        if cards == self.cards {
            return;
        }
        let top = self.list.logical_scroll_top();
        let shared = cards.len().min(self.cards.len());
        let start = (0..shared)
            .find(|ix| cards[*ix] != self.cards[*ix])
            .unwrap_or(shared);
        let end = (0..shared - start)
            .find(|ix| cards[cards.len() - 1 - ix] != self.cards[self.cards.len() - 1 - ix])
            .unwrap_or(shared - start);
        self.list
            .splice(start..self.cards.len() - end, cards.len() - end - start);
        self.list.scroll_to(self.place(&cards, top, moved));
        self.cards = cards;
    }

    /// Where `top` is once the column holds `cards`. A column at its start
    /// stays there, so cards added on top show. Otherwise the first card in
    /// view stays put, and if it left, the next one takes its place.
    fn place(&self, cards: &[Card], top: ListOffset, moved: Option<&TaskId>) -> ListOffset {
        if top == ListOffset::default() {
            return top;
        }
        let places: HashMap<&TaskId, usize> = cards
            .iter()
            .enumerate()
            .map(|(ix, card)| (&card.id, ix))
            .collect();
        let anchor = self.cards[top.item_ix.min(self.cards.len())..]
            .iter()
            .filter(|card| Some(&card.id) != moved)
            .find_map(|card| places.get(&card.id));
        ListOffset {
            item_ix: anchor.copied().unwrap_or(top.item_ix),
            ..top
        }
    }

    fn scrolls(&self) -> bool {
        self.list.max_offset_for_scrollbar().y > gpui::px(0.)
    }

    /// Scrolls by `delta`, down the column when negative. Returns whether the
    /// position changed.
    fn scroll(&self, delta: Pixels) -> bool {
        let before = self.list.logical_scroll_top();
        if !self.scrolls() {
            return false;
        }
        // Counted card by card: the list's own offsets in pixels give no height
        // to cards it has not measured, and would pass any number of them.
        let start = gpui::px(0.);
        let mut top = before;
        top.offset_in_item -= delta;
        while top.offset_in_item < start && top.item_ix > 0 {
            top.item_ix -= 1;
            top.offset_in_item += self.height(top.item_ix);
        }
        top.offset_in_item = top.offset_in_item.max(start);
        while top.item_ix < self.cards.len() {
            let height = self.height(top.item_ix);
            if top.offset_in_item < height {
                break;
            }
            top.item_ix += 1;
            top.offset_in_item -= height;
        }
        let end = self.end();
        if (top.item_ix, top.offset_in_item) > (end.item_ix, end.offset_in_item) {
            top = end;
        }
        self.list.scroll_to(top);
        top != before
    }

    /// What a card and its gap take, or an estimate for one not measured.
    /// Moves the list, which only tells the bounds of cards from its top on.
    fn height(&self, card: usize) -> Pixels {
        self.scroll_to_card(card);
        let bounds = self.list.bounds_for_item(card);
        bounds.map_or(px(TYPICAL_CARD), |bounds| bounds.size.height)
    }

    /// The position that shows the last card at the bottom. Moves the list.
    fn end(&self) -> ListOffset {
        let mut room = self.list.viewport_bounds().size.height - px(CARD_GAP);
        for card in (0..self.cards.len()).rev() {
            let height = self.height(card);
            if height >= room {
                return ListOffset {
                    item_ix: card,
                    offset_in_item: height - room,
                };
            }
            room -= height;
        }
        ListOffset::default()
    }

    /// Puts a card at the top of the view.
    fn scroll_to_card(&self, card: usize) {
        self.list.scroll_to(ListOffset {
            item_ix: card,
            offset_in_item: gpui::px(0.),
        });
    }

    /// Scrolls as little as shows all of the card. Returns false if that takes
    /// a height the column has not measured.
    fn reveal(&self, card: usize) -> bool {
        let view = self.list.viewport_bounds();
        if card < self.list.logical_scroll_top().item_ix {
            self.scroll_to_card(card);
            return true;
        }
        let Some(bounds) = self.list.bounds_for_item(card) else {
            return false;
        };
        if bounds.top() < view.top() {
            self.scroll_to_card(card);
            return true;
        }
        let hidden = bounds.bottom() + px(CARD_GAP) - view.bottom();
        if hidden > gpui::px(0.) {
            self.list.scroll_by(hidden.min(bounds.top() - view.top()));
        }
        true
    }
}

/// A card on its way to another column.
#[derive(Clone)]
struct CardDrag {
    id: TaskId,
    title: String,
    position: Point<Pixels>,
}

impl Render for CardDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div().pl(self.position.x).pt(self.position.y).child(
            div()
                .w(px(200.))
                .px(px(10.))
                .py(px(9.))
                .rounded(px(RADIUS_CONTROL))
                .bg(t.page)
                .shadow(t.menu_shadow())
                .text_color(t.ink)
                .truncate()
                .child(self.title.clone()),
        )
    }
}

impl Root {
    fn card(
        &self,
        row: &TaskRow,
        active: bool,
        cx: &mut Context<Self>,
        t: &Theme,
    ) -> impl IntoElement + use<> {
        let selected = self.session.selected.as_ref() == Some(&row.id);
        let (id, menu_id) = (row.id.clone(), row.id.clone());
        let drag = CardDrag {
            id: row.id.clone(),
            title: row.title.clone(),
            position: Point::default(),
        };
        let marked = self.session.marks.contains(&row.id);
        let ring = match (selected || marked, active) {
            (true, true) => t.accent,
            (true, false) => t.line2,
            (false, _) => t.line,
        };
        div()
            .id(gpui::ElementId::Name(format!("card-{}", row.id).into()))
            .role(Role::ListItem)
            .aria_label(format!("{} {}", row.reference, row.title))
            .aria_selected(selected)
            .flex_none()
            .px(px(10.))
            .py(px(9.))
            .rounded(px(RADIUS_CONTROL))
            .bg(t.page)
            .shadow(vec![t.ring(ring)])
            .on_drag(drag, |drag, offset, _, cx| {
                let mut drag = drag.clone();
                drag.position = offset;
                cx.new(|_| drag)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    this.select(id.clone(), window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.row_menu(menu_id.clone(), event.position, window, cx);
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(status_glyph(row.status, t))
                    .child(ref_label(&row.reference, &row.project_key, None, t))
                    .child(div().flex_1())
                    .child(priority_icon(row.priority, t)),
            )
            .child(
                div()
                    .mt(px(4.))
                    .text_color(if row.status == TaskStatus::Done {
                        t.faint
                    } else {
                        t.ink
                    })
                    .child(row.title.clone()),
            )
    }

    fn column(
        &self,
        index: usize,
        group: &Group,
        cx: &mut Context<Self>,
        t: &Theme,
    ) -> impl IntoElement + use<> {
        let lane = group.lane;
        let over = t.ring(t.accent);
        let state = self.board.columns[index].list.clone();
        let cards = list(
            state,
            cx.processor(move |this: &mut Self, ix: usize, window: &mut Window, cx| {
                let t = theme(cx);
                let snapshot = &this.session.snapshot;
                let row = &snapshot.tasks[snapshot.groups[index].rows[ix]];
                // The list ignores its own horizontal padding.
                div()
                    .px(px(CARD_GAP))
                    .pt(px(CARD_GAP))
                    .child(this.card(row, window.is_window_active(), cx, &t))
                    .into_any_element()
            }),
        )
        .size_full()
        .pb(px(CARD_GAP));
        // Over the list, so that wheel events get here before it sees them.
        let wheel = div().absolute().inset_0().on_scroll(cx.listener(
            move |this, event: &ScrollEvent, _, cx| {
                let (moved, used) = this
                    .board
                    .scroll(index, event, cx.background_executor().now());
                if used {
                    cx.stop_propagation();
                }
                if moved {
                    cx.notify();
                }
            },
        ));
        let awaited = (self.board.awaited.as_ref())
            .and_then(|id| self.board.find(id))
            .is_some_and(|(column, _)| column == index);
        let reveal = awaited.then(|| {
            let root = cx.weak_entity();
            let after_layout = move |_, _: &mut Window, cx: &mut App| {
                cx.defer(move |cx| {
                    root.update(cx, |root, cx| {
                        root.board.reveal_awaited();
                        cx.notify();
                    })
                    .ok();
                });
            };
            canvas(after_layout, |_, (), _, _| {}).absolute().size_0()
        });
        let cards = div()
            .id(("column-cards", index))
            .relative()
            .flex_1()
            .min_h_0()
            .child(cards)
            .child(wheel)
            .children(reveal);
        div()
            .id(("column", index))
            .role(Role::List)
            .aria_label(group.name.clone())
            .flex_1()
            .min_w(px(COLUMN_BASIS))
            .h_full()
            .flex()
            .flex_col()
            .rounded(px(RADIUS_SURFACE))
            .bg(t.panel)
            .shadow(vec![t.inset_ring(t.line)])
            .when(lane.is_some(), |column| {
                column
                    .drag_over::<CardDrag>(move |style, _, _, _| style.shadow(vec![over.clone()]))
                    .on_drop(cx.listener(move |this, drag: &CardDrag, _, cx| {
                        if let Some(lane) = lane {
                            this.drop_on_lane(&drag.id, lane, cx);
                        }
                    }))
            })
            .child(
                div()
                    .flex_none()
                    .h(px(36.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text(Text::Secondary)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.muted)
                    .child(group.name.clone())
                    .child(
                        div()
                            .text_color(t.faint)
                            .font_weight(FontWeight::NORMAL)
                            .child(group.rows.len().to_string()),
                    ),
            )
            .child(cards)
    }

    pub(crate) fn render_board(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let mut board = div()
            .id("board")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p(px(12.))
            .flex()
            .gap(px(10.))
            .overflow_x_scroll()
            .track_scroll(&self.board.across);
        for (index, group) in self.session.snapshot.groups.iter().enumerate() {
            board = board.child(self.column(index, group, cx, &t));
        }
        board
    }
}

#[cfg(test)]
mod tests;
