//! Which way a trackpad gesture scrolls.
use std::time::{Duration, Instant};

use gpui::{Axis, Pixels, Point, ScrollDelta, ScrollEvent, TouchPhase, point};

/// The axis a scroll gesture follows, from its recent travel. GPUI's
/// `OngoingScroll` holds on to the axis of the first packet until one of 6 px
/// arrives, so a slow swipe that starts with a pixel of drift goes nowhere.
#[derive(Default)]
pub(crate) struct Gesture {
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

    pub(crate) fn axis(&mut self, event: &ScrollEvent, delta: Point<Pixels>, now: Instant) -> Axis {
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
