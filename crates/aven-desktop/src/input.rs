//! Text editing built directly on GPUI.
//!
//! Derived from Zed's `crates/gpui/examples/input.rs`, Copyright 2022 - 2025
//! Zed Industries, Inc., licensed under Apache-2.0. Extended with soft
//! wrapping, hard lines, vertical movement, word and line movement, undo,
//! click counts, drag selection outside the element, horizontal and vertical
//! scrolling, a blinking caret and a read-only selectable mode.

use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font, FontFeatures, FontId,
    FontStyle, FontWeight, GlobalElementId, Hsla, KeyBinding, LayoutId, LineLayout, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, PathBuilder, Pixels, Point,
    ScrollEvent, SharedString, Size, Style, TextRun, TextStyle, UTF16Selection, UnderlineStyle,
    Window, WindowTextSystem, WrappedLine, actions, div, fill, point, prelude::*, px, quad,
    relative, size, transparent_black,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::images::{PastedImage, clipboard_image};
use crate::markdown::{self, Align, Block, BlockKind, ListLine, Quote, Rendered, Span};
use crate::theme::{Theme, theme};

actions!(
    text_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteToLineStart,
        DeleteToParagraphEnd,
        Left,
        Right,
        Up,
        Down,
        WordLeft,
        WordRight,
        LineStart,
        LineEnd,
        ParagraphStart,
        ParagraphEnd,
        DocStart,
        DocEnd,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectLineStart,
        SelectLineEnd,
        SelectParagraphStart,
        SelectParagraphEnd,
        SelectDocStart,
        SelectDocEnd,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        Submit,
        InsertNewline,
        Cancel,
        ShowCharacterPalette,
    ]
);

/// Text editing keys. macOS follows the Cocoa text system, with Emacs-style
/// Ctrl keys and Cmd moving by line and document. Linux follows GTK and Qt,
/// where Ctrl moves by word and Ctrl+Home and Ctrl+End by document.
pub fn key_bindings() -> Vec<KeyBinding> {
    let c = Some("TextInput");
    vec![
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("shift-backspace", Backspace, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-h", Backspace, c),
        KeyBinding::new("delete", Delete, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-d", Delete, c),
        KeyBinding::new("alt-backspace", DeleteWordLeft, c),
        KeyBinding::new("alt-delete", DeleteWordRight, c),
        #[cfg(target_os = "linux")]
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, c),
        #[cfg(target_os = "linux")]
        KeyBinding::new("ctrl-delete", DeleteWordRight, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-backspace", DeleteToLineStart, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-k", DeleteToParagraphEnd, c),
        KeyBinding::new("left", Left, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-b", Left, c),
        KeyBinding::new("right", Right, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-f", Right, c),
        KeyBinding::new("up", Up, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-p", Up, c),
        KeyBinding::new("down", Down, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-n", Down, c),
        KeyBinding::new("alt-left", WordLeft, c),
        KeyBinding::new("alt-right", WordRight, c),
        #[cfg(target_os = "linux")]
        KeyBinding::new("ctrl-left", WordLeft, c),
        #[cfg(target_os = "linux")]
        KeyBinding::new("ctrl-right", WordRight, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-left", LineStart, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-right", LineEnd, c),
        KeyBinding::new("home", LineStart, c),
        KeyBinding::new("end", LineEnd, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-a", ParagraphStart, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-e", ParagraphEnd, c),
        KeyBinding::new("alt-up", ParagraphStart, c),
        KeyBinding::new("alt-down", ParagraphEnd, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-up", DocStart, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-down", DocEnd, c),
        #[cfg(target_os = "linux")]
        KeyBinding::new("ctrl-home", DocStart, c),
        #[cfg(target_os = "linux")]
        KeyBinding::new("ctrl-end", DocEnd, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        KeyBinding::new("shift-up", SelectUp, c),
        KeyBinding::new("shift-down", SelectDown, c),
        KeyBinding::new("alt-shift-left", SelectWordLeft, c),
        KeyBinding::new("alt-shift-right", SelectWordRight, c),
        #[cfg(target_os = "linux")]
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, c),
        #[cfg(target_os = "linux")]
        KeyBinding::new("ctrl-shift-right", SelectWordRight, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-left", SelectLineStart, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-right", SelectLineEnd, c),
        KeyBinding::new("shift-home", SelectLineStart, c),
        KeyBinding::new("shift-end", SelectLineEnd, c),
        KeyBinding::new("alt-shift-up", SelectParagraphStart, c),
        KeyBinding::new("alt-shift-down", SelectParagraphEnd, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-up", SelectDocStart, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-down", SelectDocEnd, c),
        #[cfg(target_os = "linux")]
        KeyBinding::new("ctrl-shift-home", SelectDocStart, c),
        #[cfg(target_os = "linux")]
        KeyBinding::new("ctrl-shift-end", SelectDocEnd, c),
        KeyBinding::new(secondary!("a"), SelectAll, c),
        KeyBinding::new(secondary!("c"), Copy, c),
        KeyBinding::new(secondary!("x"), Cut, c),
        KeyBinding::new(secondary!("v"), Paste, c),
        KeyBinding::new(secondary!("z"), Undo, c),
        KeyBinding::new(secondary!("shift-z"), Redo, c),
        #[cfg(target_os = "linux")]
        KeyBinding::new("ctrl-y", Redo, c),
        KeyBinding::new("enter", Submit, c),
        KeyBinding::new("shift-enter", InsertNewline, c),
        KeyBinding::new("escape", Cancel, c),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, c),
    ]
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// One line, scrolling sideways.
    Single,
    /// Soft wraps, never holds a newline.
    Wrap,
    /// Soft wraps and holds hard lines.
    Multi,
}

pub enum EditorEvent {
    Changed,
    Submit,
    Cancel,
    Blur,
    Up,
    Down,
    /// An arrow pressed with no text for it to move through.
    Left,
    Right,
    /// A paste the editor cannot hold, for a surface that takes images.
    PastedImage(PastedImage),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Typing,
    Deleting,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragUnit {
    Char,
    Word,
    Paragraph,
}

/// How far each level of block quote moves its text in.
const QUOTE_INDENT: Pixels = px(14.);
const QUOTE_BAR_WIDTH: Pixels = px(2.);
/// A task list checkbox's side, relative to the font size.
const CHECK_SCALE: f32 = 0.93;
/// How far a code block's panel reaches around its text.
const CODE_PAD: Point<Pixels> = point(px(10.), px(6.));
/// How far a table cell's text sits from its edges.
const CELL_PAD: Point<Pixels> = point(px(10.), px(5.));
/// The space above a minor heading, on top of the paragraph gap. Section
/// headings get twice this.
const HEADING_GAP: Pixels = px(6.);
const CHIP_RADIUS: Pixels = px(4.);
/// Code block text size relative to body text.
const CODE_SCALE: f32 = 0.92;
/// How much further in a wrapped code line's later rows start.
const CODE_HANG: Pixels = px(16.);

/// Text size relative to body text, for heading levels one to four.
fn heading_scale(level: u8) -> f32 {
    match level {
        1 => 1.6,
        2 => 1.35,
        3 => 1.15,
        _ => 1.,
    }
}

/// What's drawn under or between the text of a block.
#[derive(Clone, Copy, PartialEq)]
enum Backdrop {
    /// The panel behind a code block.
    Panel,
    /// A rule, or the line under a table's header.
    Line,
    /// The faint line between table rows.
    Seam,
    /// The elbow in front of a wrapped code line's later rows.
    Hook,
}

/// Colours laid over a stretch of an editor's text.
#[derive(Clone, PartialEq)]
pub struct Tint {
    pub range: Range<usize>,
    pub color: Hsla,
    pub background: Hsla,
}

struct Snapshot {
    content: String,
    selected: Range<usize>,
}

struct Row {
    start: usize,
    end: usize,
    x0: Pixels,
    top: Pixels,
}

struct Para {
    source_line: usize,
    marker: bool,
    /// Whether the source line goes on in the next para, so the end of this one
    /// is where that one starts.
    wraps_on: bool,
    line_height: Pixels,
    start: usize,
    end: usize,
    line: Rc<WrappedLine>,
    /// Whether the line's glyphs are in text order.
    in_order: bool,
    rows: Vec<Row>,
    left: Pixels,
    top: Pixels,
}

impl Para {
    /// How many rows at the start are `before`. Rows follow the glyphs, so
    /// their offsets can go back too unless the glyphs are in text order.
    fn rows_until(&self, before: impl Fn(&Row) -> bool) -> usize {
        if self.in_order {
            self.rows.partition_point(before)
        } else {
            let first = self.rows.iter().position(|row| !before(row));
            first.unwrap_or(self.rows.len())
        }
    }
}

/// Marker and body ranges occupy separate columns at the same vertical origin.
fn text_columns(
    range: Range<usize>,
    quote_left: Pixels,
    item: Option<&ListLine>,
    widths: &[Pixels],
) -> Vec<(Range<usize>, Pixels, bool)> {
    let Some(item) = item else {
        return vec![(range, quote_left, false)];
    };
    let left = quote_left + widths[..item.depth].iter().copied().sum::<Pixels>();
    let mut parts = Vec::with_capacity(2);
    if !item.marker.is_empty() {
        parts.push((item.marker.clone(), left, true));
    }
    parts.push((item.marker.end..range.end, left + widths[item.depth], false));
    parts
}

/// Narrows the widest columns until the table fits `room`, leaving the
/// columns already narrow enough at their natural width.
fn fit_columns(widths: &mut [Pixels], room: Pixels) {
    let total: Pixels = widths.iter().copied().sum();
    if total <= room || room <= px(0.) {
        return;
    }
    let mut order: Vec<usize> = (0..widths.len()).collect();
    order.sort_by(|a, b| f32::from(widths[*a]).total_cmp(&f32::from(widths[*b])));
    let mut left = room;
    for (done, &column) in order.iter().enumerate() {
        let share = left / (order.len() - done) as f32;
        if widths[column] > share {
            for &rest in &order[done..] {
                widths[rest] = share.floor();
            }
            return;
        }
        left -= widths[column];
    }
}

/// Shapes a code line, which starts at `left` and may be `wrap` wide. When it
/// wraps, everything after its first row is a second piece `CODE_HANG` further
/// in. Each piece comes with the offset and the left edge it starts at.
fn shape_code_line(
    range: Range<usize>,
    left: Pixels,
    wrap: Option<Pixels>,
    mut shape: impl FnMut(Range<usize>, Option<Pixels>) -> Option<WrappedLine>,
) -> Vec<(usize, Pixels, WrappedLine)> {
    let Some(line) = shape(range.clone(), wrap) else {
        return Vec::new();
    };
    let Some(boundary) = line.wrap_boundaries.first() else {
        return vec![(range.start, left, line)];
    };
    let glyphs = &line.unwrapped_layout.runs[boundary.run_ix].glyphs;
    let cut = range.start + glyphs[boundary.glyph_ix].index;
    let rest = wrap.map(|wrap| (wrap - CODE_HANG).max(px(0.)));
    let first = shape(range.start..cut, None).map(|line| (range.start, left, line));
    let rest = shape(cut..range.end, rest).map(|line| (cut, left + CODE_HANG, line));
    first.into_iter().chain(rest).collect()
}

/// The rows a shaped line wraps into, and the width of the widest. `start` is
/// the line's offset in the text.
fn wrapped_rows(
    line: &WrappedLine,
    start: usize,
    top: Pixels,
    line_height: Pixels,
) -> (Vec<Row>, Pixels) {
    let layout = &line.unwrapped_layout;
    let breaks = line.wrap_boundaries.iter().map(|boundary| {
        let glyph = &layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix];
        (glyph.index, glyph.position.x)
    });
    let mut rows = Vec::with_capacity(line.wrap_boundaries.len() + 1);
    let mut widest = px(0.);
    let (mut from, mut x0, mut top) = (0, px(0.), top);
    for (to, x1) in breaks.chain([(line.text.len(), layout.width)]) {
        rows.push(Row {
            start: start + from,
            end: start + to,
            x0,
            top,
        });
        widest = widest.max(x1 - x0);
        (from, x0) = (to, x1);
        top += line_height;
    }
    (rows, widest)
}

/// `LineLayout::x_for_index`, by binary search where the glyphs are in text
/// order, as they are outside right-to-left text.
fn x_for_index(layout: &LineLayout, in_order: bool, index: usize) -> Pixels {
    if !in_order {
        return layout.x_for_index(index);
    }
    let run = layout
        .runs
        .partition_point(|run| run.glyphs.last().is_some_and(|glyph| glyph.index < index));
    let Some(run) = layout.runs.get(run) else {
        return layout.width;
    };
    let glyph = run.glyphs.partition_point(|glyph| glyph.index < index);
    run.glyphs[glyph].position.x
}

/// Whether every run holds glyphs and their offsets never go back.
fn glyphs_in_order(layout: &LineLayout) -> bool {
    layout.runs.iter().all(|run| !run.glyphs.is_empty())
        && layout
            .runs
            .iter()
            .flat_map(|run| &run.glyphs)
            .is_sorted_by_key(|glyph| glyph.index)
}

/// The item of `items`, which are in order, that holds `line`.
fn on_line<T>(items: &[T], lines: impl Fn(&T) -> Range<usize>, line: usize) -> Option<&T> {
    let ix = items.partition_point(|item| lines(item).end <= line);
    items.get(ix).filter(|item| lines(item).contains(&line))
}

struct TextLayout {
    /// In text order.
    paras: Vec<Para>,
    backdrops: Vec<(Bounds<Pixels>, Backdrop)>,
    line_height: Pixels,
    height: Pixels,
    width: Pixels,
    is_placeholder: bool,
}

impl TextLayout {
    fn rows(&self) -> impl Iterator<Item = (&Para, &Row)> {
        self.paras
            .iter()
            .flat_map(|para| para.rows.iter().map(move |row| (para, row)))
    }

    fn x_of(para: &Para, row: &Row, offset: usize) -> Pixels {
        let index = offset.saturating_sub(para.start);
        x_for_index(&para.line.unwrapped_layout, para.in_order, index) - row.x0 + para.left
    }

    fn locate(&self, offset: usize) -> Option<(&Para, &Row)> {
        let before = |para: &Para| {
            offset > para.end || (offset == para.end && (para.marker || para.wraps_on))
        };
        let para = self
            .paras
            .get(self.paras.partition_point(before))
            .or(self.paras.last())?;
        let row = para
            .rows
            .get(para.rows_until(|row| row.end <= offset))
            .or(para.rows.last())?;
        Some((para, row))
    }

    /// The rows holding any of `range`.
    fn rows_in(&self, range: Range<usize>) -> impl Iterator<Item = (&Para, &Row)> {
        let from = self.paras.partition_point(|para| para.end <= range.start);
        self.paras[from..]
            .iter()
            .take_while(move |para| para.start < range.end)
            .flat_map(move |para| {
                let from = para.rows_until(|row| row.end <= range.start);
                para.rows[from..]
                    .iter()
                    .take_while(move |row| !para.in_order || row.start < range.end)
                    .filter(move |row| row.start.max(range.start) < row.end.min(range.end))
                    .map(move |row| (para, row))
            })
    }

    fn position(&self, offset: usize) -> Point<Pixels> {
        match self.locate(offset) {
            Some((para, row)) => point(Self::x_of(para, row, offset), row.top),
            None => point(px(0.), px(0.)),
        }
    }

    fn offset_in_row(para: &Para, row: &Row, x: Pixels, text: &str) -> usize {
        let x = x - para.left + row.x0;
        let index = para.line.unwrapped_layout.closest_index_for_x(x) + para.start;
        let is_last_row =
            !para.wraps_on && para.rows.last().is_some_and(|last| last.start == row.start);
        let index = if !is_last_row && index >= row.end {
            prev_char(text, row.end)
        } else {
            index.min(row.end)
        };
        floor_char(text, index.max(row.start))
    }

    fn offset_at(&self, position: Point<Pixels>, text: &str) -> usize {
        // Rows side by side, like a marker and its text or a table's cells, share
        // the band; the one starting furthest left of the pointer wins.
        let band = self
            .rows()
            .find(|(para, row)| position.y < row.top + para.line_height)
            .map(|(_, row)| row.top);
        let hit = band
            .and_then(|top| {
                let beside = || {
                    self.rows().filter(move |(para, row)| {
                        row.top <= top && top < row.top + para.line_height
                    })
                };
                beside()
                    .filter(|(para, _)| para.left <= position.x)
                    .max_by(|a, b| f32::from(a.0.left).total_cmp(&f32::from(b.0.left)))
                    .or_else(|| {
                        beside().min_by(|a, b| f32::from(a.0.left).total_cmp(&f32::from(b.0.left)))
                    })
            })
            .or_else(|| self.rows().last());
        match hit {
            Some((para, row)) => Self::offset_in_row(para, row, position.x, text),
            None => 0,
        }
    }
}

/// Where the character before `offset` starts, as a reader sees characters.
fn prev_char(text: &str, offset: usize) -> usize {
    text[..offset]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(ix, _)| ix)
}

fn floor_char(text: &str, mut offset: usize) -> usize {
    offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn is_word(segment: &str) -> bool {
    segment.chars().any(char::is_alphanumeric)
}

/// What an editor holds that its layout depends on. Laying out reads nothing
/// else of the editor's, so a layout stands while this and its `Look` do.
#[derive(Clone, PartialEq)]
struct Contents {
    mode: Mode,
    content: String,
    placeholder: SharedString,
    placeholder_tints: Vec<Tint>,
    marked: Option<Range<usize>>,
    spans: Vec<Span>,
    tight: Vec<usize>,
    quotes: Vec<Quote>,
    lists: Vec<ListLine>,
    blocks: Vec<Block>,
    tints: Vec<Tint>,
    paragraph_gap: Option<Pixels>,
}

/// What a layout depends on from around the editor.
#[derive(Clone, PartialEq)]
struct Look {
    style: TextStyle,
    /// What the fonts in use resolve to, which changes when fonts load.
    fonts: [FontId; 8],
    rem_size: Pixels,
    line_height: Pixels,
    wrap_width: Option<Pixels>,
    theme: Theme,
}

impl Look {
    fn new(line_height: Pixels, wrap_width: Option<Pixels>, window: &Window, cx: &App) -> Self {
        let style = window.text_style();
        let fonts = std::array::from_fn(|ix| {
            let font = font(&style, ix & 1 != 0, ix & 2 != 0, ix & 4 != 0);
            window.text_system().resolve_font(&font)
        });
        Self {
            style,
            fonts,
            rem_size: window.rem_size(),
            line_height,
            wrap_width,
            theme: theme(cx),
        }
    }
}

fn font(style: &TextStyle, bold: bool, italic: bool, code: bool) -> Font {
    let mut font = style.font();
    if bold {
        font.weight = FontWeight::SEMIBOLD;
    }
    if italic {
        font.style = FontStyle::Italic;
    }
    if code {
        font.family = crate::kit::MONO.into();
        font.features = FontFeatures::disable_ligatures();
    }
    font
}

/// The layouts of one text, the latest used last.
struct LaidOut {
    contents: Contents,
    layouts: Vec<(Look, Rc<TextLayout>)>,
}

/// How many layouts of a text to keep. A frame measures it at a few widths.
const KEPT_LAYOUTS: usize = 4;

pub struct Editor {
    pub focus: FocusHandle,
    mode: Mode,
    read_only: bool,
    emit_arrows: bool,
    /// Return breaks the line, leaving saving to the surface around the editor.
    enter_breaks: bool,
    takes_images: bool,
    content: String,
    /// The Markdown that `content` was read from, until it changes.
    markdown: Option<String>,
    placeholder: SharedString,
    /// Colours for stretches of the placeholder, which is otherwise faint.
    placeholder_tints: Vec<Tint>,
    selected: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    spans: Vec<Span>,
    tight: Vec<usize>,
    quotes: Vec<Quote>,
    lists: Vec<ListLine>,
    blocks: Vec<Block>,
    /// Tints for `tinted`, the text they were worked out for.
    tints: Vec<Tint>,
    tinted: String,
    paragraph_gap: Option<Pixels>,
    layout: Option<Rc<TextLayout>>,
    laid_out: Option<LaidOut>,
    bounds: Option<Bounds<Pixels>>,
    scroll: Point<Pixels>,
    autoscroll: bool,
    max_height: Option<Pixels>,
    drag: Option<DragUnit>,
    anchor: Range<usize>,
    goal_x: Option<Pixels>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_edit: Option<(EditKind, Instant)>,
    /// Whether the editor has the focus in an active window.
    focused: bool,
    caret_on: bool,
    blink_epoch: usize,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Editor {
    pub fn new(
        mode: Mode,
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        cx.on_focus(&focus, window, |this, _, cx| {
            this.focused = true;
            this.restart_blink(cx);
        })
        .detach();
        cx.on_blur(&focus, window, |this, _, cx| {
            this.focused = false;
            this.blink_epoch += 1;
            this.drag = None;
            if this.read_only {
                this.selected = 0..0;
            }
            cx.emit(EditorEvent::Blur);
            cx.notify();
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() && this.focus.is_focused(window) {
                this.restart_blink(cx);
            }
            cx.notify();
        })
        .detach();
        Self {
            focus,
            mode,
            read_only: false,
            emit_arrows: false,
            enter_breaks: false,
            takes_images: false,
            content: String::new(),
            markdown: None,
            placeholder: placeholder.into(),
            placeholder_tints: Vec::new(),
            selected: 0..0,
            reversed: false,
            marked: None,
            spans: Vec::new(),
            tight: Vec::new(),
            quotes: Vec::new(),
            lists: Vec::new(),
            blocks: Vec::new(),
            tints: Vec::new(),
            tinted: String::new(),
            paragraph_gap: None,
            layout: None,
            laid_out: None,
            bounds: None,
            scroll: point(px(0.), px(0.)),
            autoscroll: false,
            max_height: None,
            drag: None,
            anchor: 0..0,
            goal_x: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: None,
            focused: false,
            caret_on: true,
            blink_epoch: 0,
        }
    }

    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    pub fn set_read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        if self.read_only != read_only {
            self.read_only = read_only;
            if self.focused {
                self.restart_blink(cx);
            }
        }
        cx.notify();
    }

    pub fn emit_arrows(mut self) -> Self {
        self.emit_arrows = true;
        self
    }

    pub fn enter_breaks(mut self) -> Self {
        self.enter_breaks = true;
        self
    }

    pub fn takes_images(mut self) -> Self {
        self.takes_images = true;
        self
    }

    pub fn max_height(mut self, height: Pixels) -> Self {
        self.max_height = Some(height);
        self
    }

    pub fn paragraph_gap(mut self, gap: Pixels) -> Self {
        self.paragraph_gap = Some(gap);
        self
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.content = self.sanitize(text);
        self.markdown = None;
        self.selected = self.content.len()..self.content.len();
        self.reversed = false;
        self.marked = None;
        self.spans.clear();
        self.tight.clear();
        self.quotes.clear();
        self.lists.clear();
        self.blocks.clear();
        self.undo.clear();
        self.redo.clear();
        self.last_edit = None;
        self.scroll = point(px(0.), px(0.));
        cx.notify();
    }

    /// Shows Markdown as styled text, leaving the editor alone if it does so
    /// already.
    pub fn show_markdown(&mut self, source: &str, cx: &mut Context<Self>) {
        if self.markdown.as_deref() == Some(source) {
            return;
        }
        let rendered = markdown::render(source);
        if !self.shows(&rendered) {
            self.set_rendered(rendered, cx);
        }
        self.markdown = Some(source.to_string());
    }

    fn set_rendered(&mut self, rendered: Rendered, cx: &mut Context<Self>) {
        self.set_text("", cx);
        // Kept as rendered: table cells are split by tabs, and the styles
        // point into this exact text.
        self.content = rendered.text;
        self.selected = self.content.len()..self.content.len();
        self.spans = rendered.spans;
        self.tight = rendered.tight;
        self.quotes = rendered.quotes;
        self.lists = rendered.lists;
        self.blocks = rendered.blocks;
    }

    /// Whether this is what the editor shows already, down to its styling.
    fn shows(&self, rendered: &Rendered) -> bool {
        self.content == rendered.text
            && self.spans == rendered.spans
            && self.tight == rendered.tight
            && self.quotes == rendered.quotes
            && self.lists == rendered.lists
            && self.blocks == rendered.blocks
    }

    /// Colours stretches of the current text until it changes.
    pub fn set_tints(&mut self, tints: Vec<Tint>, cx: &mut Context<Self>) {
        self.tinted = self.content.clone();
        self.tints = tints;
        cx.notify();
    }

    /// Colours stretches of the placeholder. Backgrounds are ignored.
    pub fn set_placeholder_tints(&mut self, tints: Vec<Tint>, cx: &mut Context<Self>) {
        self.placeholder_tints = tints;
        cx.notify();
    }

    fn tints(&self) -> &[Tint] {
        if self.tinted == self.content {
            &self.tints
        } else {
            &[]
        }
    }

    /// Replaces `range` as one undoable edit, leaving the caret after `text`.
    pub fn replace(
        &mut self,
        range: Range<usize>,
        text: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only || self.marked.is_some() {
            return;
        }
        self.record(EditKind::Other);
        self.splice(range, text, window, cx);
    }

    /// Whether an input method is still composing text.
    pub fn is_composing(&self) -> bool {
        self.marked.is_some()
    }

    /// Whether the last edit was typed, rather than pasted, undone or set.
    pub fn typed(&self) -> bool {
        matches!(self.last_edit, Some((EditKind::Typing, _)))
    }

    pub fn has_selection(&self) -> bool {
        !self.selected.is_empty()
    }

    /// Where the text at `offset` was last drawn, in window coordinates.
    pub fn offset_origin(&self, offset: usize) -> Option<Point<Pixels>> {
        let (position, _) = self.caret_bounds(offset)?;
        Some(self.bounds?.origin + position - self.scroll)
    }

    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.selected = 0..self.content.len();
        self.reversed = false;
        cx.notify();
    }

    fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.caret_on = true;
        self.blink_epoch += 1;
        cx.notify();
        // Read-only text shows no caret.
        if self.read_only {
            return;
        }
        let epoch = self.blink_epoch;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let keep_going = this.update(cx, |this, cx| {
                    if this.blink_epoch != epoch {
                        return false;
                    }
                    this.caret_on = !this.caret_on;
                    cx.notify();
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn sanitize(&self, text: &str) -> String {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        text.chars()
            .filter_map(|ch| match ch {
                '\n' if self.mode == Mode::Multi => Some('\n'),
                '\n' | '\t' => Some(' '),
                ch if ch.is_control() => None,
                ch => Some(ch),
            })
            .collect()
    }

    pub fn cursor(&self) -> usize {
        if self.reversed {
            self.selected.start
        } else {
            self.selected.end
        }
    }

    fn selection_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.autoscroll = true;
        self.last_edit = None;
        window.notify_text_selection_changed(&self.focus);
        if self.focus.is_focused(window) {
            self.restart_blink(cx);
        }
        cx.notify();
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected = offset..offset;
        self.reversed = false;
        self.goal_x = None;
        self.selection_changed(window, cx);
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.reversed {
            self.selected.start = offset;
        } else {
            self.selected.end = offset;
        }
        if self.selected.end < self.selected.start {
            self.reversed = !self.reversed;
            self.selected = self.selected.end..self.selected.start;
        }
        self.goal_x = None;
        self.selection_changed(window, cx);
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content[..offset]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(ix, _)| ix)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content[offset..]
            .graphemes(true)
            .next()
            .map_or(self.content.len(), |grapheme| offset + grapheme.len())
    }

    fn previous_word(&self, offset: usize) -> usize {
        self.content
            .split_word_bound_indices()
            .rev()
            .find(|(ix, segment)| *ix < offset && is_word(segment))
            .map_or(0, |(ix, _)| ix)
    }

    fn next_word(&self, offset: usize) -> usize {
        self.content
            .split_word_bound_indices()
            .find(|(ix, segment)| ix + segment.len() > offset && is_word(segment))
            .map_or(self.content.len(), |(ix, segment)| ix + segment.len())
    }

    fn word_range(&self, offset: usize) -> Range<usize> {
        self.content
            .split_word_bound_indices()
            .find(|(ix, segment)| offset < ix + segment.len())
            .map_or(offset..offset, |(ix, segment)| ix..ix + segment.len())
    }

    fn paragraph_start(&self, offset: usize) -> usize {
        self.content[..offset].rfind('\n').map_or(0, |ix| ix + 1)
    }

    fn paragraph_end(&self, offset: usize) -> usize {
        self.content[offset..]
            .find('\n')
            .map_or(self.content.len(), |ix| offset + ix)
    }

    fn line_start(&self, offset: usize) -> usize {
        self.layout
            .as_ref()
            .and_then(|layout| layout.locate(offset))
            .map_or(0, |(_, row)| row.start)
    }

    fn line_end(&self, offset: usize) -> usize {
        // The layout of an empty editor holds the placeholder.
        if self.content.is_empty() {
            return 0;
        }
        let Some((para, row)) = self
            .layout
            .as_ref()
            .and_then(|layout| layout.locate(offset))
        else {
            return self.content.len();
        };
        if row.end == para.end && !para.wraps_on {
            row.end
        } else {
            prev_char(&self.content, row.end)
        }
    }

    fn vertical(&mut self, down: bool, from: usize) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let Some(layout) = self.layout.as_ref() else {
            return from;
        };
        let rows: Vec<_> = layout.rows().collect();
        let Some((para, row)) = layout.locate(from) else {
            return from;
        };
        let goal = self
            .goal_x
            .unwrap_or_else(|| TextLayout::x_of(para, row, from));
        let ix = rows
            .iter()
            .position(|(_, candidate)| candidate.start == row.start)
            .unwrap_or(0);
        let target = if down {
            ix.checked_add(1).filter(|ix| *ix < rows.len())
        } else {
            ix.checked_sub(1)
        };
        let offset = match target {
            Some(ix) => TextLayout::offset_in_row(rows[ix].0, rows[ix].1, goal, &self.content),
            None if down => self.content.len(),
            None => 0,
        };
        self.goal_x = Some(goal);
        offset
    }

    fn collapse_or(&self, start_side: bool, moved: impl FnOnce(&Self) -> usize) -> usize {
        match (self.selected.is_empty(), start_side) {
            (true, _) => moved(self),
            (false, true) => self.selected.start,
            (false, false) => self.selected.end,
        }
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.emit_arrows && self.content.is_empty() {
            cx.emit(EditorEvent::Left);
            return;
        }
        let offset = self.collapse_or(true, |this| this.previous_boundary(this.cursor()));
        self.move_to(offset, window, cx);
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.emit_arrows && self.content.is_empty() {
            cx.emit(EditorEvent::Right);
            return;
        }
        let offset = self.collapse_or(false, |this| this.next_boundary(this.cursor()));
        self.move_to(offset, window, cx);
    }

    fn up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        if self.emit_arrows {
            cx.emit(EditorEvent::Up);
            return;
        }
        let from = if self.selected.is_empty() {
            self.cursor()
        } else {
            self.selected.start
        };
        let goal = self.goal_x;
        let offset = self.vertical(false, from);
        let kept = self.goal_x.or(goal);
        self.move_to(offset, window, cx);
        self.goal_x = kept;
    }

    fn down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        if self.emit_arrows {
            cx.emit(EditorEvent::Down);
            return;
        }
        let from = if self.selected.is_empty() {
            self.cursor()
        } else {
            self.selected.end
        };
        let offset = self.vertical(true, from);
        let kept = self.goal_x;
        self.move_to(offset, window, cx);
        self.goal_x = kept;
    }

    fn word_left(&mut self, _: &WordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.previous_word(self.cursor()), window, cx);
    }

    fn word_right(&mut self, _: &WordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.next_word(self.cursor()), window, cx);
    }

    fn line_start_action(&mut self, _: &LineStart, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_start(self.cursor()), window, cx);
    }

    fn line_end_action(&mut self, _: &LineEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_end(self.cursor()), window, cx);
    }

    fn paragraph_start_action(
        &mut self,
        _: &ParagraphStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to(self.paragraph_start(self.cursor()), window, cx);
    }

    fn paragraph_end_action(
        &mut self,
        _: &ParagraphEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to(self.paragraph_end(self.cursor()), window, cx);
    }

    fn doc_start(&mut self, _: &DocStart, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn doc_end(&mut self, _: &DocEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), window, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor()), window, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        let offset = self.vertical(false, self.cursor());
        let kept = self.goal_x;
        self.select_to(offset, window, cx);
        self.goal_x = kept;
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        let offset = self.vertical(true, self.cursor());
        let kept = self.goal_x;
        self.select_to(offset, window, cx);
        self.goal_x = kept;
    }

    fn select_word_left(
        &mut self,
        _: &SelectWordLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(self.previous_word(self.cursor()), window, cx);
    }

    fn select_word_right(
        &mut self,
        _: &SelectWordRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(self.next_word(self.cursor()), window, cx);
    }

    fn select_line_start(
        &mut self,
        _: &SelectLineStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(self.line_start(self.cursor()), window, cx);
    }

    fn select_line_end(&mut self, _: &SelectLineEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.line_end(self.cursor()), window, cx);
    }

    fn select_paragraph_start(
        &mut self,
        _: &SelectParagraphStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(self.paragraph_start(self.cursor()), window, cx);
    }

    fn select_paragraph_end(
        &mut self,
        _: &SelectParagraphEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(self.paragraph_end(self.cursor()), window, cx);
    }

    fn select_doc_start(
        &mut self,
        _: &SelectDocStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(0, window, cx);
    }

    fn select_doc_end(&mut self, _: &SelectDocEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.content.len(), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = 0..self.content.len();
        self.reversed = false;
        self.selection_changed(window, cx);
        self.autoscroll = false;
    }

    fn record(&mut self, kind: EditKind) {
        let coalesce = kind != EditKind::Other
            && self.selected.is_empty()
            && self.last_edit.is_some_and(|(last, at)| {
                last == kind && at.elapsed() < Duration::from_millis(1200)
            });
        if !coalesce {
            self.undo.push(Snapshot {
                content: self.content.clone(),
                selected: self.selected.clone(),
            });
        }
        self.redo.clear();
        self.last_edit = Some((kind, Instant::now()));
    }

    fn edited(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.markdown = None;
        self.autoscroll = true;
        self.goal_x = None;
        self.reversed = false;
        window.notify_text_input_changed(&self.focus);
        self.restart_blink(cx);
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    fn splice(&mut self, range: Range<usize>, text: &str, window: &Window, cx: &mut Context<Self>) {
        self.content.replace_range(range.clone(), text);
        let caret = range.start + text.len();
        self.selected = caret..caret;
        self.edited(window, cx);
    }

    fn delete_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let range = if self.selected.is_empty() {
            let cursor = self.cursor();
            cursor.min(offset)..cursor.max(offset)
        } else {
            self.selected.clone()
        };
        if range.is_empty() {
            return;
        }
        self.record(EditKind::Deleting);
        self.splice(range, "", window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(self.previous_boundary(self.cursor()), window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(self.next_boundary(self.cursor()), window, cx);
    }

    fn delete_word_left(
        &mut self,
        _: &DeleteWordLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_to(self.previous_word(self.cursor()), window, cx);
    }

    fn delete_word_right(
        &mut self,
        _: &DeleteWordRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_to(self.next_word(self.cursor()), window, cx);
    }

    fn delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_to(self.line_start(self.cursor()), window, cx);
    }

    fn delete_to_paragraph_end(
        &mut self,
        _: &DeleteToParagraphEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_to(self.paragraph_end(self.cursor()), window, cx);
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected.is_empty() {
            let mut text = self.content[self.selected.clone()].to_string();
            // Rendered text keeps thin spaces around code chips, for show.
            if self.read_only {
                text.retain(|c| c != '\u{2009}');
            }
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.selected.is_empty() {
            return;
        }
        let text = self.content[self.selected.clone()].to_string();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.record(EditKind::Other);
        self.splice(self.selected.clone(), "", window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if self.takes_images
            && let Some(image) = clipboard_image(cx)
        {
            cx.emit(EditorEvent::PastedImage(image));
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = self.sanitize(&text);
            self.record(EditKind::Other);
            self.splice(self.selected.clone(), &text, window, cx);
        }
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(snapshot) = self.undo.pop() {
            let current = Snapshot {
                content: std::mem::replace(&mut self.content, snapshot.content),
                selected: std::mem::replace(&mut self.selected, snapshot.selected),
            };
            self.redo.push(current);
            self.marked = None;
            self.last_edit = None;
            self.edited(window, cx);
        }
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(snapshot) = self.redo.pop() {
            let current = Snapshot {
                content: std::mem::replace(&mut self.content, snapshot.content),
                selected: std::mem::replace(&mut self.selected, snapshot.selected),
            };
            self.undo.push(current);
            self.marked = None;
            self.last_edit = None;
            self.edited(window, cx);
        }
    }

    fn submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        if self.enter_breaks {
            self.insert_newline(&InsertNewline, window, cx);
        } else {
            cx.emit(EditorEvent::Submit);
        }
    }

    fn insert_newline(&mut self, _: &InsertNewline, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::Multi && !self.read_only {
            self.record(EditKind::Other);
            self.splice(self.selected.clone(), "\n", window, cx);
        } else {
            cx.emit(EditorEvent::Submit);
        }
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::Cancel);
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn index_for_position(&self, position: Point<Pixels>) -> usize {
        match (&self.layout, self.bounds) {
            (Some(layout), Some(bounds)) if !layout.is_placeholder => {
                layout.offset_at(position - bounds.origin + self.scroll, &self.content)
            }
            _ => 0,
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = self.index_for_position(event.position);
        if self.read_only
            && event.click_count == 1
            && let Some(url) = self.link_at(offset)
        {
            cx.open_url(&url);
            cx.stop_propagation();
            return;
        }
        match event.click_count {
            1 => {
                self.drag = Some(DragUnit::Char);
                if event.modifiers.shift {
                    self.select_to(offset, window, cx);
                } else {
                    self.move_to(offset, window, cx);
                }
            }
            2 => {
                self.drag = Some(DragUnit::Word);
                self.anchor = self.word_range(offset);
                self.selected = self.anchor.clone();
                self.reversed = false;
                self.selection_changed(window, cx);
            }
            _ => {
                self.drag = Some(DragUnit::Paragraph);
                self.anchor = self.paragraph_start(offset)..self.paragraph_end(offset);
                self.selected = self.anchor.clone();
                self.reversed = false;
                self.selection_changed(window, cx);
            }
        }
    }

    fn link_at(&self, offset: usize) -> Option<String> {
        self.spans
            .iter()
            .find(|span| span.range.contains(&offset))
            .and_then(|span| span.style.link.clone())
    }

    fn drag_to(&mut self, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let offset = self.index_for_position(position);
        let span = match self.drag {
            Some(DragUnit::Char) => return self.select_to(offset, window, cx),
            Some(DragUnit::Word) => self.word_range(offset),
            Some(DragUnit::Paragraph) => self.paragraph_start(offset)..self.paragraph_end(offset),
            None => return,
        };
        self.reversed = span.start < self.anchor.start;
        self.selected = self.anchor.start.min(span.start)..self.anchor.end.max(span.end);
        self.selection_changed(window, cx);
    }

    fn on_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = &self.layout else { return };
        let Some(bounds) = self.bounds else { return };
        let delta = event.delta.pixel_delta(window.line_height());
        match self.mode {
            Mode::Single => {
                let max = (layout.width - bounds.size.width + px(2.)).max(px(0.));
                self.scroll.x = (self.scroll.x - delta.x).clamp(px(0.), max);
            }
            _ => {
                let max = (layout.height - bounds.size.height).max(px(0.));
                if max > px(0.) {
                    cx.stop_propagation();
                }
                self.scroll.y = (self.scroll.y - delta.y).clamp(px(0.), max);
            }
        }
        cx.notify();
    }

    /// Lays the text out, or finds the layout from last time if nothing it
    /// depends on has changed.
    fn lay_out(&mut self, look: Look, text_system: &WindowTextSystem) -> Rc<TextLayout> {
        let kept = self.laid_out.take();
        let mut laid_out = kept
            .filter(|laid_out| laid_out.contents.are_of(self))
            .unwrap_or_else(|| LaidOut {
                contents: Contents::of(self),
                layouts: Vec::new(),
            });
        let LaidOut { contents, layouts } = &mut laid_out;
        let latest = match layouts.iter().position(|(kept, _)| *kept == look) {
            Some(ix) => layouts.remove(ix),
            None => {
                if layouts.len() == KEPT_LAYOUTS {
                    layouts.remove(0);
                }
                let layout = contents.shape(&look, text_system);
                (look, Rc::new(layout))
            }
        };
        let layout = latest.1.clone();
        layouts.push(latest);
        self.laid_out = Some(laid_out);
        layout
    }
}

impl Contents {
    fn of(editor: &Editor) -> Self {
        Self {
            mode: editor.mode,
            content: editor.content.clone(),
            placeholder: editor.placeholder.clone(),
            placeholder_tints: editor.placeholder_tints.clone(),
            marked: editor.marked.clone(),
            spans: editor.spans.clone(),
            tight: editor.tight.clone(),
            quotes: editor.quotes.clone(),
            lists: editor.lists.clone(),
            blocks: editor.blocks.clone(),
            tints: editor.tints().to_vec(),
            paragraph_gap: editor.paragraph_gap,
        }
    }

    /// Whether `editor` still holds just this.
    fn are_of(&self, editor: &Editor) -> bool {
        let Self {
            mode,
            content,
            placeholder,
            placeholder_tints,
            marked,
            spans,
            tight,
            quotes,
            lists,
            blocks,
            tints,
            paragraph_gap,
        } = self;
        *mode == editor.mode
            && *content == editor.content
            && *placeholder == editor.placeholder
            && *placeholder_tints == editor.placeholder_tints
            && *marked == editor.marked
            && *spans == editor.spans
            && *tight == editor.tight
            && *quotes == editor.quotes
            && *lists == editor.lists
            && *blocks == editor.blocks
            && *tints == editor.tints()
            && *paragraph_gap == editor.paragraph_gap
    }

    /// Runs for one line of the placeholder, `range` of it.
    fn placeholder_runs(
        &self,
        range: Range<usize>,
        style: &TextStyle,
        color: Hsla,
    ) -> Vec<TextRun> {
        let inside = |offset: usize| offset > range.start && offset < range.end;
        let mut cuts = vec![range.start, range.end];
        for tint in &self.placeholder_tints {
            cuts.extend(
                [tint.range.start, tint.range.end]
                    .into_iter()
                    .filter(|o| inside(*o)),
            );
        }
        cuts.sort_unstable();
        cuts.dedup();
        cuts.windows(2)
            .map(|pair| {
                let (start, end) = (pair[0], pair[1]);
                let tint = self
                    .placeholder_tints
                    .iter()
                    .find(|tint| tint.range.start <= start && end <= tint.range.end);
                TextRun {
                    len: end - start,
                    font: style.font(),
                    color: tint.map_or(color, |tint| tint.color),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }
            })
            .collect()
    }

    fn runs(&self, range: Range<usize>, look: &Look, color: Hsla) -> Vec<TextRun> {
        let Look { style, theme, .. } = look;
        let mut cuts = vec![range.start, range.end];
        let inside = |offset: usize| offset > range.start && offset < range.end;
        let from = self
            .spans
            .partition_point(|span| span.range.end <= range.start);
        let near = &self.spans[from..];
        let near = &near[..near.partition_point(|span| span.range.start < range.end)];
        let spans = near.iter().map(|span| &span.range);
        let tints = &self.tints;
        let tinted = tints.iter().map(|tint| &tint.range);
        for span in self.marked.iter().chain(spans).chain(tinted) {
            cuts.extend([span.start, span.end].into_iter().filter(|o| inside(*o)));
        }
        cuts.sort_unstable();
        cuts.dedup();
        let mut near = near.iter().peekable();
        cuts.windows(2)
            .map(|pair| {
                let (start, end) = (pair[0], pair[1]);
                let contains = |span: &Range<usize>| span.start <= start && end <= span.end;
                while near.next_if(|span| span.range.end <= start).is_some() {}
                let span = near.peek().filter(|span| contains(&span.range));
                let marks = span.map(|span| span.style.clone()).unwrap_or_default();
                let painted = tints.iter().find(|tint| contains(&tint.range));
                let font = font(style, marks.bold, marks.italic, marks.code);
                let link = marks.link.is_some();
                let tint = if marks.check.is_some() || marks.bullet.is_some() {
                    transparent_black()
                } else if link {
                    theme.accent
                } else if marks.dim {
                    theme.muted
                } else if let Some(painted) = painted {
                    painted.color
                } else {
                    color
                };
                let underline = self.marked.as_ref().is_some_and(contains) || link;
                TextRun {
                    len: end - start,
                    font,
                    color: tint,
                    background_color: painted.map(|painted| painted.background),
                    underline: underline.then_some(UnderlineStyle {
                        color: Some(tint),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    strikethrough: marks.strike.then_some(gpui::StrikethroughStyle {
                        color: Some(tint),
                        thickness: px(1.),
                    }),
                }
            })
            .collect()
    }

    fn shape(&self, look: &Look, text_system: &WindowTextSystem) -> TextLayout {
        let Look {
            style,
            line_height,
            wrap_width,
            theme,
            ..
        } = look;
        let line_height = *line_height;
        let is_placeholder = self.content.is_empty();
        let (text, color): (&str, Hsla) = if is_placeholder {
            (self.placeholder.as_ref(), theme.faint)
        } else {
            (self.content.as_str(), style.color)
        };
        let font_size = style.font_size.to_pixels(look.rem_size);
        let wrap_width = wrap_width.filter(|_| self.mode != Mode::Single);
        let full = wrap_width.unwrap_or(px(0.));
        let measure = |range: Range<usize>, size: Pixels| {
            text_system
                .shape_text(
                    text[range.clone()].to_string().into(),
                    size,
                    &self.runs(range, look, color),
                    None,
                    None,
                )
                .ok()
                .and_then(|lines| lines.first().map(|line| line.unwrapped_layout.width))
                .unwrap_or_default()
        };
        let mut paras = Vec::new();
        let mut backdrops = Vec::new();
        let mut top = px(0.);
        let mut width = px(0.);
        let mut start = 0;
        // All markers at a nesting level share a column, including multi-digit
        // numbers and numbered checkboxes. Measure without wrapping.
        let mut columns: Vec<Pixels> = Vec::new();
        for item in &self.lists {
            columns.resize(columns.len().max(item.depth + 1), font_size * 1.5);
            let marker = measure(item.marker.clone(), font_size);
            columns[item.depth] = columns[item.depth].max(marker);
        }
        let sources: Vec<&str> = text.split('\n').collect();
        let mut line_starts = Vec::with_capacity(sources.len());
        let mut at = 0;
        for source in &sources {
            line_starts.push(at);
            at += source.len() + 1;
        }
        let cells = |ix: usize| {
            let mut at = line_starts[ix];
            sources[ix]
                .split('\t')
                .map(move |cell| {
                    let range = at..at + cell.len();
                    at = range.end + 1;
                    range
                })
                .collect::<Vec<_>>()
        };
        // How many quotes hold each line, and the lines quotes start and end at.
        let mut depths = vec![0_isize; sources.len() + 1];
        let mut quote_starts = vec![false; sources.len() + 1];
        let mut quote_ends = vec![false; sources.len() + 1];
        for Quote { lines, .. } in &self.quotes {
            if lines.end < depths.len() {
                depths[lines.start] += 1;
                depths[lines.end] -= 1;
                quote_starts[lines.start] = true;
                quote_ends[lines.end] = true;
            }
        }
        let mut depth = 0;
        // The current table's column widths, inside their padding.
        let mut table: Vec<Pixels> = Vec::new();
        let mut code_top = px(0.);
        // Where the current code block's panel goes, beneath its marks.
        let mut code_backdrop = 0;
        for (ix, source) in sources.iter().enumerate() {
            let end = start + source.len();
            let block =
                on_line(&self.blocks, |block| block.lines.clone(), ix).filter(|_| !is_placeholder);
            let kind = block.map(|block| &block.kind);
            let first = block.is_some_and(|block| block.lines.start == ix);
            let last = block.is_some_and(|block| block.lines.end == ix + 1);
            depth += depths[ix];
            let quote_left = QUOTE_INDENT * depth as f32;
            let item = on_line(&self.lists, |item| item.line..item.line + 1, ix);
            let mut parts = text_columns(start..end, quote_left, item, &columns);
            let base = parts.last().map_or(quote_left, |part| part.1);
            let (size, height, ink) = match kind {
                Some(BlockKind::Heading(level)) => {
                    let scale = heading_scale(*level);
                    (
                        (font_size * scale).round(),
                        (line_height * scale).round(),
                        theme.ink,
                    )
                }
                Some(BlockKind::Rule) => (font_size, line_height, transparent_black()),
                // Monospace sets large beside the body face.
                Some(BlockKind::Code) => ((font_size * CODE_SCALE).round(), line_height, color),
                _ => (font_size, line_height, color),
            };
            if first && ix > 0 {
                top += match kind {
                    Some(BlockKind::Heading(level)) if *level <= 2 => HEADING_GAP * 2.,
                    // A frameless table needs room to read apart from rows
                    // above it.
                    Some(BlockKind::Heading(_) | BlockKind::Table(_)) => HEADING_GAP,
                    _ => px(0.),
                };
            }
            // Each part is a range, where it starts, whether it's a marker, and
            // how wide it may wrap.
            let mut laid: Vec<(Range<usize>, Pixels, bool, Option<Pixels>)> = Vec::new();
            let mut first_cell = 0;
            match kind {
                Some(BlockKind::Code) => {
                    if first {
                        code_top = top;
                        code_backdrop = backdrops.len();
                        top += CODE_PAD.y;
                    }
                    let body = parts.pop().map_or(start..end, |part| part.0);
                    laid.extend(
                        parts
                            .drain(..)
                            .map(|(range, left, marker)| (range, left, marker, None)),
                    );
                    // Wrapped rows hang at the line's own indent.
                    let line = &text[body.clone()];
                    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
                    let left = base + CODE_PAD.x;
                    let wrap = wrap_width.map(|width| (width - left - CODE_PAD.x).max(px(0.)));
                    if indent > 0 && indent < line.len() {
                        let lead = body.start..body.start + indent;
                        let lead_width = measure(lead.clone(), size);
                        laid.push((lead, left, true, None));
                        laid.push((
                            body.start + indent..body.end,
                            left + lead_width,
                            false,
                            wrap.map(|wrap| (wrap - lead_width).max(px(0.))),
                        ));
                    } else {
                        laid.push((body, left, false, wrap));
                    }
                }
                Some(BlockKind::Table(_)) => {
                    let body = parts.pop().map_or(start..end, |part| part.0);
                    laid.extend(
                        parts
                            .drain(..)
                            .map(|(range, left, marker)| (range, left, marker, None)),
                    );
                    if first {
                        table.clear();
                        let lines = block.map_or(ix..ix + 1, |block| block.lines.clone());
                        for line in lines {
                            for (column, cell) in cells(line).into_iter().enumerate() {
                                let natural = measure(cell, size);
                                match table.get_mut(column) {
                                    Some(width) => *width = (*width).max(natural),
                                    None => table.push(natural),
                                }
                            }
                        }
                        let padding = CELL_PAD.x * 2. * table.len().saturating_sub(1) as f32;
                        fit_columns(&mut table, full - base - padding);
                    }
                    first_cell = laid.len();
                    // The outer columns sit flush with the text around the
                    // table, which has no frame.
                    let mut left = base;
                    for (column, cell) in cells(ix).into_iter().enumerate() {
                        let Some(&inner) = table.get(column) else {
                            break;
                        };
                        let cell = if column == 0 {
                            body.start.max(cell.start)..cell.end
                        } else {
                            cell
                        };
                        laid.push((cell, left, false, Some(inner)));
                        left += inner + CELL_PAD.x * 2.;
                    }
                }
                _ => {
                    for (range, mut left, marker) in parts {
                        let wrap = wrap_width
                            .filter(|_| !marker)
                            .map(|width| (width - left).max(px(0.)));
                        // Numbers line up on their dots.
                        if marker
                            && let Some(item) = item
                            && text[range.clone()].starts_with(|c: char| c.is_ascii_digit())
                        {
                            let room = columns[item.depth] - measure(range.clone(), size);
                            left += room.max(px(0.));
                        }
                        laid.push((range, left, marker, wrap));
                    }
                }
            }
            let row_pad = if matches!(kind, Some(BlockKind::Table(_))) {
                CELL_PAD.y
            } else {
                px(0.)
            };
            let source_top = top;
            let mut bottom = top + row_pad * 2. + height;
            let shape_part = |range: Range<usize>, wrap: Option<Pixels>| {
                let runs = if is_placeholder {
                    let mut runs = self.runs(0..0, look, color);
                    runs.extend(self.placeholder_runs(range.clone(), style, color));
                    runs
                } else {
                    self.runs(range.clone(), look, ink)
                };
                text_system
                    .shape_text(text[range].to_string().into(), size, &runs, wrap, None)
                    .ok()
                    .and_then(|mut lines| {
                        if lines.is_empty() {
                            None
                        } else {
                            Some(lines.swap_remove(0))
                        }
                    })
            };
            for (column, (range, left, marker, wrap)) in laid.into_iter().enumerate() {
                let code = matches!(kind, Some(BlockKind::Code)) && !marker;
                let pieces = if code {
                    shape_code_line(range, left, wrap, &shape_part)
                } else {
                    let start = range.start;
                    shape_part(range, wrap)
                        .map(|line| (start, left, line))
                        .into_iter()
                        .collect()
                };
                let count = pieces.len();
                let mut para_top = source_top + row_pad;
                for (piece, (start, mut left, line)) in pieces.into_iter().enumerate() {
                    if let Some(BlockKind::Table(aligns)) = kind
                        && column >= first_cell
                        && line.wrap_boundaries.is_empty()
                        && let Some(inner) = wrap
                    {
                        let room = (inner - line.unwrapped_layout.width).max(px(0.));
                        left += match aligns
                            .get(column.wrapping_sub(first_cell))
                            .copied()
                            .unwrap_or(Align::Left)
                        {
                            Align::Left => px(0.),
                            Align::Center => (room / 2.).round(),
                            Align::Right => room,
                        };
                    }
                    let (rows, widest) = wrapped_rows(&line, start, para_top, height);
                    width = width.max(left + widest);
                    // A mark in front of a code line's later rows keeps them
                    // from passing for lines of their own.
                    if piece > 0 {
                        let mark = left - CODE_HANG;
                        backdrops.extend(rows.iter().map(|row| {
                            (
                                Bounds::from_corners(
                                    point(mark + px(3.), row.top + (height * 0.2).round()),
                                    point(mark + px(9.), row.top + (height * 0.55).round()),
                                ),
                                Backdrop::Hook,
                            )
                        }));
                    }
                    let next_top = para_top + height * rows.len() as f32;
                    bottom = bottom.max(next_top + row_pad);
                    paras.push(Para {
                        source_line: ix,
                        marker,
                        wraps_on: piece + 1 < count,
                        line_height: height,
                        start,
                        end: start + line.text.len(),
                        in_order: glyphs_in_order(&line.unwrapped_layout),
                        line: line.into(),
                        rows,
                        left,
                        top: para_top,
                    });
                    para_top = next_top;
                }
            }
            top = bottom;
            match kind {
                Some(BlockKind::Code) if last => {
                    top += CODE_PAD.y;
                    backdrops.insert(
                        code_backdrop,
                        (
                            Bounds::from_corners(point(base, code_top), point(full, top)),
                            Backdrop::Panel,
                        ),
                    );
                }
                Some(BlockKind::Table(_)) => {
                    let right = base
                        + table.iter().copied().sum::<Pixels>()
                        + CELL_PAD.x * 2. * table.len().saturating_sub(1) as f32;
                    backdrops.push((
                        Bounds::from_corners(point(base, top), point(right, top + px(1.))),
                        if first && !last {
                            Backdrop::Line
                        } else {
                            Backdrop::Seam
                        },
                    ));
                }
                Some(BlockKind::Rule) => {
                    let middle = (source_top + height / 2.).round();
                    backdrops.push((
                        Bounds::from_corners(point(base, middle), point(full, middle + px(1.))),
                        Backdrop::Line,
                    ));
                }
                _ => {}
            }
            if let Some(gap) = self.paragraph_gap
                && ix + 1 < sources.len()
                && self.tight.binary_search(&ix).is_err()
            {
                top += gap;
                // Quotes in a row keep apart, so their bars don't join up.
                if quote_ends[ix + 1] && quote_starts[ix + 1] {
                    top += gap;
                }
            }
            start = end + 1;
        }
        TextLayout {
            paras,
            backdrops,
            line_height,
            // Room for the rule under a table that ends the text.
            height: (top + px(1.)).max(line_height),
            width,
            is_placeholder,
        }
    }
}

impl Editor {
    fn caret_bounds(&self, offset: usize) -> Option<(Point<Pixels>, Pixels)> {
        let layout = self.layout.as_ref()?;
        Some((layout.position(offset), layout.line_height))
    }

    fn scroll_caret_into_view(&mut self, size: Size<Pixels>) {
        let Some(layout) = &self.layout else { return };
        let caret = layout.position(self.cursor());
        let (width, height, line_height) = (layout.width, layout.height, layout.line_height);
        if std::mem::take(&mut self.autoscroll) {
            if self.mode == Mode::Single {
                if caret.x < self.scroll.x {
                    self.scroll.x = caret.x;
                } else if caret.x + px(2.) > self.scroll.x + size.width {
                    self.scroll.x = caret.x + px(2.) - size.width;
                }
            } else if caret.y < self.scroll.y {
                self.scroll.y = caret.y;
            } else if caret.y + line_height > self.scroll.y + size.height {
                self.scroll.y = caret.y + line_height - size.height;
            }
        }
        self.scroll.x = self
            .scroll
            .x
            .clamp(px(0.), (width - size.width + px(2.)).max(px(0.)));
        self.scroll.y = self
            .scroll
            .y
            .clamp(px(0.), (height - size.height).max(px(0.)));
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8 = 0;
        let mut utf16 = 0;
        for ch in self.content.chars() {
            if utf16 >= offset {
                break;
            }
            utf16 += ch.len_utf16();
            utf8 += ch.len_utf8();
        }
        utf8
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        self.content[..floor_char(&self.content, offset)]
            .encode_utf16()
            .count()
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected),
            reversed: self.reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = self.range_from_utf16(&range_utf16);
        self.reversed = false;
        self.selection_changed(window, cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or(self.marked.clone())
            .unwrap_or(self.selected.clone());
        let text = self.sanitize(new_text);
        if self.marked.take().is_none() {
            self.record(EditKind::Typing);
        }
        self.splice(range, &text, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or(self.marked.clone())
            .unwrap_or(self.selected.clone());
        if self.marked.is_none() {
            self.record(EditKind::Other);
        }
        self.content.replace_range(range.clone(), new_text);
        self.marked = (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        let start_utf16 = self.offset_to_utf16(range.start);
        let length_utf16 = new_text.encode_utf16().count();
        self.selected = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(start_utf16 + selected.start.min(length_utf16)
                        ..start_utf16 + selected.end.min(length_utf16)),
                )
            })
            .unwrap_or(range.start + new_text.len()..range.start + new_text.len());
        self.edited(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let (start, line_height) = self.caret_bounds(range.start)?;
        let (end, _) = self.caret_bounds(range.end)?;
        let origin = bounds.origin + start - self.scroll;
        let width = if start.y == end.y {
            end.x - start.x
        } else {
            px(1.)
        };
        Some(Bounds::new(origin, size(width, line_height)))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let offset = self.index_for_position(point);
        Some(self.offset_to_utf16(offset))
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .key_context("TextInput")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::delete_to_line_start))
            .on_action(cx.listener(Self::delete_to_paragraph_end))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::line_start_action))
            .on_action(cx.listener(Self::line_end_action))
            .on_action(cx.listener(Self::paragraph_start_action))
            .on_action(cx.listener(Self::paragraph_end_action))
            .on_action(cx.listener(Self::doc_start))
            .on_action(cx.listener(Self::doc_end))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_line_start))
            .on_action(cx.listener(Self::select_line_end))
            .on_action(cx.listener(Self::select_paragraph_start))
            .on_action(cx.listener(Self::select_paragraph_end))
            .on_action(cx.listener(Self::select_doc_start))
            .on_action(cx.listener(Self::select_doc_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::insert_newline))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::show_character_palette))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_scroll(cx.listener(Self::on_scroll))
            .child(EditorElement {
                editor: cx.entity(),
            })
    }
}

struct EditorElement {
    editor: Entity<Editor>,
}

struct Prepaint {
    /// Code panels and chips, table lines and rules, under the text.
    backdrops: Vec<PaintQuad>,
    quote_bars: Vec<PaintQuad>,
    /// Task list checkboxes and whether each is done.
    checks: Vec<(Bounds<Pixels>, bool)>,
    selections: Vec<PaintQuad>,
    caret: Option<PaintQuad>,
    paints: Vec<(Rc<WrappedLine>, Point<Pixels>, Pixels)>,
}

impl IntoElement for EditorElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        // Measuring happens outside the styles around the editor.
        let look = Look::new(window.line_height(), None, window, cx);
        let editor = self.editor.clone();
        let layout_id =
            window.request_measured_layout(style, move |known, available, window, cx| {
                let width = known.width.or(match available.width {
                    gpui::AvailableSpace::Definite(width) => Some(width),
                    _ => None,
                });
                let text_system = window.text_system().clone();
                let height = editor.update(cx, |editor, _| {
                    let height = if editor.mode == Mode::Single {
                        look.line_height
                    } else {
                        let look = Look {
                            wrap_width: width,
                            ..look.clone()
                        };
                        editor.lay_out(look, &text_system).height
                    };
                    editor.max_height.map_or(height, |max| height.min(max))
                });
                size(width.unwrap_or(px(0.)), height)
            });
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let style = window.text_style();
        let line_height = window.line_height();
        let look = Look::new(line_height, Some(bounds.size.width), window, cx);
        let text_system = window.text_system().clone();
        self.editor.update(cx, |editor, _| {
            editor.layout = Some(editor.lay_out(look, &text_system));
            editor.bounds = Some(bounds);
            editor.scroll_caret_into_view(bounds.size);
        });

        let colors = theme(cx);
        let active = window.is_window_active();
        let editor = self.editor.read(cx);
        let focused = editor.focus.is_focused(window);
        let origin = bounds.origin - editor.scroll;
        let layout = editor.layout.as_ref().expect("layout was just stored");

        let quote_bars = editor
            .quotes
            .iter()
            .filter_map(|quote| {
                let line =
                    |line: usize| layout.paras.partition_point(|para| para.source_line < line);
                let paras = &layout.paras[line(quote.lines.start)..line(quote.lines.end)];
                let (first, last) = (paras.first()?, paras.last()?);
                let top = first.top;
                let bottom = last.rows.last()?.top + last.line_height;
                let left = QUOTE_INDENT * quote.depth as f32;
                Some(fill(
                    Bounds::new(
                        origin + point(left, top),
                        size(QUOTE_BAR_WIDTH, bottom - top),
                    ),
                    colors.line2,
                ))
            })
            .collect();

        let font_size = style.font_size.to_pixels(window.rem_size());
        let side = (font_size * CHECK_SCALE).round();
        let checks = editor
            .spans
            .iter()
            .filter_map(|span| {
                let checked = span.style.check?;
                let (para, row) = layout.locate(span.range.start)?;
                let left = TextLayout::x_of(para, row, span.range.start);
                let top = row.top + ((para.line_height - side) / 2.).round();
                Some((
                    Bounds::new(origin + point(left, top), size(side, side)),
                    checked,
                ))
            })
            .collect();

        let mut selections = Vec::new();
        if !editor.selected.is_empty() {
            let color = if focused && active {
                colors.accent.opacity(0.32)
            } else {
                colors.faint.opacity(0.28)
            };
            for (para, row) in layout.rows() {
                let start = editor.selected.start.max(row.start);
                let end = editor.selected.end.min(row.end);
                let crosses_newline = !para.marker
                    && !para.wraps_on
                    && editor.selected.end > para.end
                    && row.end == para.end;
                if start > end || (start == end && !crosses_newline) {
                    continue;
                }
                let left = TextLayout::x_of(para, row, start);
                let mut right = TextLayout::x_of(para, row, end);
                if crosses_newline {
                    right += px(5.);
                }
                selections.push(fill(
                    Bounds::from_corners(
                        origin + point(left, row.top),
                        origin + point(right, row.top + para.line_height),
                    ),
                    color,
                ));
            }
        }

        let caret = (focused
            && active
            && !editor.read_only
            && editor.caret_on
            && editor.selected.is_empty())
        .then(|| {
            let position = layout.position(editor.cursor());
            fill(
                Bounds::new(origin + position, size(px(1.), line_height)),
                colors.ink,
            )
        });

        let paints = layout
            .paras
            .iter()
            .map(|para| {
                let at = origin + point(para.left, para.top);
                (para.line.clone(), at, para.line_height)
            })
            .collect();

        let mut backdrops: Vec<PaintQuad> = Vec::new();
        for (bounds, backdrop) in &layout.backdrops {
            let bounds = Bounds::new(origin + bounds.origin, bounds.size);
            match backdrop {
                Backdrop::Panel => backdrops.push(quad(
                    bounds,
                    px(6.),
                    colors.panel,
                    px(1.),
                    colors.line,
                    Default::default(),
                )),
                Backdrop::Line => backdrops.push(fill(bounds, colors.line2)),
                Backdrop::Seam => backdrops.push(fill(bounds, colors.line)),
                Backdrop::Hook => {
                    let corner = bounds.bottom_left();
                    backdrops.push(fill(
                        Bounds::from_corners(bounds.origin, corner + point(px(1.), px(0.))),
                        colors.faint,
                    ));
                    backdrops.push(fill(
                        Bounds::from_corners(corner - point(px(0.), px(1.)), bounds.bottom_right()),
                        colors.faint,
                    ));
                }
            }
        }
        // Inline code sits on a chip, row by row where it wraps. Code blocks
        // have their panel instead.
        let code_lines: Vec<Range<usize>> = editor
            .blocks
            .iter()
            .filter(|block| block.kind == BlockKind::Code)
            .map(|block| block.lines.clone())
            .collect();
        // Neighbouring spans of one chip, like a styled run inside a key,
        // share it.
        let mut chips: Vec<(Range<usize>, bool)> = Vec::new();
        for span in &editor.spans {
            if !span.style.code && !span.style.key {
                continue;
            }
            match chips.last_mut() {
                Some((range, key)) if range.end == span.range.start && *key == span.style.key => {
                    range.end = span.range.end;
                }
                _ => chips.push((span.range.clone(), span.style.key)),
            }
        }
        for (range, key) in chips {
            for (para, row) in layout.rows_in(range.clone()) {
                if on_line(&code_lines, Range::clone, para.source_line).is_some() {
                    continue;
                }
                let start = range.start.max(row.start);
                let end = range.end.min(row.end);
                // Keys carry their padding inside the cap.
                let pad = if key { px(0.) } else { px(3.) };
                let left = TextLayout::x_of(para, row, start) - pad;
                let right = TextLayout::x_of(para, row, end) + pad;
                let inset = ((para.line_height - font_size * 1.35) / 2.)
                    .max(px(0.))
                    .round();
                let (border, edge) = if key {
                    (px(1.), colors.line2)
                } else {
                    (px(0.), transparent_black())
                };
                backdrops.push(quad(
                    Bounds::from_corners(
                        origin + point(left, row.top + inset),
                        origin + point(right, row.top + para.line_height - inset),
                    ),
                    CHIP_RADIUS,
                    colors.raised,
                    border,
                    edge,
                    Default::default(),
                ));
            }
        }

        // Bullets are drawn in place of their glyphs: a dot, a ring, then a
        // square, by depth.
        let dot = (font_size * 0.36).round();
        for span in &editor.spans {
            let Some(depth) = span.style.bullet else {
                continue;
            };
            let Some((para, row)) = layout.locate(span.range.start) else {
                continue;
            };
            let glyph = editor.content[span.range.clone()]
                .chars()
                .next()
                .map_or(0, char::len_utf8);
            // Centered where a checkbox would be, so bullets and boxes in one
            // list share an axis.
            let left = TextLayout::x_of(para, row, span.range.start);
            let width = TextLayout::x_of(para, row, span.range.start + glyph) - left;
            let center = point(left + width.max(side) / 2., row.top + para.line_height / 2.);
            let bounds = Bounds::new(origin + center - point(dot / 2., dot / 2.), size(dot, dot));
            backdrops.push(match depth % 3 {
                0 => quad(
                    bounds,
                    dot / 2.,
                    colors.muted,
                    px(0.),
                    transparent_black(),
                    Default::default(),
                ),
                1 => quad(
                    bounds,
                    dot / 2.,
                    transparent_black(),
                    px(1.),
                    colors.muted,
                    Default::default(),
                ),
                _ => quad(
                    bounds,
                    px(1.),
                    colors.muted,
                    px(0.),
                    transparent_black(),
                    Default::default(),
                ),
            });
        }

        Prepaint {
            backdrops,
            quote_bars,
            checks,
            selections,
            caret,
            paints,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let editor = self.editor.read(cx);
        let focus = editor.focus.clone();
        let read_only = editor.read_only;
        let dragging = editor.drag.is_some();
        if !read_only {
            // GPUI keeps a line's shape only while every frame asks for it. A
            // text being edited relies on that to shape just the changed line,
            // so it's laid out anew each frame.
            self.editor.update(cx, |editor, _| editor.laid_out = None);
            window.handle_input(
                &focus,
                ElementInputHandler::new(bounds, self.editor.clone()),
                cx,
            );
        }
        let mask_bounds = Bounds::from_corners(
            bounds.origin - point(px(1.), px(0.)),
            bounds.bottom_right() + point(px(2.), px(0.)),
        );
        let backdrops = std::mem::take(&mut prepaint.backdrops);
        let quote_bars = std::mem::take(&mut prepaint.quote_bars);
        let checks = std::mem::take(&mut prepaint.checks);
        let selections = std::mem::take(&mut prepaint.selections);
        let paints = std::mem::take(&mut prepaint.paints);
        let caret = prepaint.caret.take();
        window.with_content_mask(
            Some(gpui::ContentMask {
                bounds: mask_bounds,
            }),
            |window| {
                for quad in backdrops.into_iter().chain(quote_bars).chain(selections) {
                    window.paint_quad(quad);
                }
                for (line, origin, line_height) in paints {
                    line.paint(origin, line_height, gpui::TextAlign::Left, None, window, cx)
                        .ok();
                }
                for (bounds, checked) in checks {
                    paint_check(bounds, checked, window, cx);
                }
                if let Some(caret) = caret {
                    window.paint_quad(caret);
                }
            },
        );
        if dragging {
            let editor = self.editor.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase.bubble() && event.dragging() {
                    editor.update(cx, |editor, cx| editor.drag_to(event.position, window, cx));
                }
            });
            let editor = self.editor.clone();
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase.bubble() {
                    editor.update(cx, |editor, cx| {
                        editor.drag = None;
                        cx.notify();
                    });
                }
            });
        }
    }
}

/// A rounded box, filled with a tick when done, matching the task list's
/// mark boxes.
fn paint_check(bounds: Bounds<Pixels>, checked: bool, window: &mut Window, cx: &App) {
    let colors = theme(cx);
    let side = bounds.size.width;
    let radius = side * 0.28;
    if !checked {
        window.paint_quad(quad(
            bounds,
            radius,
            transparent_black(),
            px(1.),
            colors.faint,
            Default::default(),
        ));
        return;
    }
    window.paint_quad(quad(
        bounds,
        radius,
        colors.accent,
        px(0.),
        transparent_black(),
        Default::default(),
    ));
    let at = |x: f32, y: f32| bounds.origin + point(side * x, side * y);
    let mut tick = PathBuilder::stroke(px(1.5));
    tick.move_to(at(0.27, 0.52));
    tick.line_to(at(0.44, 0.69));
    tick.line_to(at(0.74, 0.34));
    if let Ok(tick) = tick.build() {
        window.paint_path(tick, colors.on_fill);
    }
}

#[cfg(test)]
mod list_layout_tests {
    use super::*;

    #[test]
    fn list_bodies_and_continuations_share_a_column_inside_quotes() {
        for marker in ["-", "10.", "- [ ]", "- [x]", "10. [ ]"] {
            let rendered =
                crate::markdown::render(&format!("> {marker} first line\\\n>    continuation"));
            let widths = [px(40.)];
            let mut offset = 0;
            for (ix, line) in rendered.text.lines().enumerate() {
                let item = rendered.lists.iter().find(|item| item.line == ix);
                let parts = text_columns(offset..offset + line.len(), px(14.), item, &widths);
                let (range, left, is_marker) = parts.last().unwrap();
                assert_eq!(*left, px(54.), "{marker}");
                assert!(!is_marker);
                assert_eq!(range.end, offset + line.len());
                if ix == 0 {
                    assert_eq!(parts.len(), 2);
                    assert_eq!(parts[0].1, px(14.));
                    assert!(parts[0].2);
                    assert_eq!(&rendered.text[range.clone()], "first line");
                } else {
                    assert_eq!(parts.len(), 1);
                    assert_eq!(&rendered.text[range.clone()], "continuation");
                }
                offset += line.len() + 1;
            }
        }
    }

    #[test]
    fn nested_columns_start_after_the_parent_marker_column() {
        let item = ListLine {
            line: 0,
            depth: 1,
            marker: 3..8,
        };
        let parts = text_columns(0..20, px(14.), Some(&item), &[px(30.), px(22.)]);
        assert_eq!(parts, vec![(3..8, px(44.), true), (8..20, px(66.), false)]);
        assert_eq!(
            text_columns(0..20, px(14.), None, &[]),
            vec![(0..20, px(14.), false)]
        );
    }

    #[test]
    fn narrow_columns_keep_their_width_while_wide_ones_share_the_rest() {
        let mut widths = [px(40.), px(300.), px(200.)];
        super::fit_columns(&mut widths, px(340.));
        assert_eq!(widths, [px(40.), px(150.), px(150.)]);
        let mut roomy = [px(40.), px(60.)];
        super::fit_columns(&mut roomy, px(340.));
        assert_eq!(roomy, [px(40.), px(60.)]);
    }
}

#[cfg(test)]
mod code_wrap_tests {
    use std::cell::RefCell;
    use std::sync::Arc;

    use gpui::{NoopTextSystem, TextSystem, WindowTextSystem};

    use super::*;

    const LEFT: Pixels = px(10.);
    const HEIGHT: Pixels = px(20.);
    /// Every character is this wide, and those outside the BMP twice that.
    const CELL: Pixels = px(6.);

    /// Lays `text` out as one code line `wrap` wide. Also returns how many
    /// bytes were shaped.
    fn lay_out(text: &str, wrap: Pixels) -> (TextLayout, usize) {
        let system = WindowTextSystem::new(Arc::new(TextSystem::new(Arc::new(NoopTextSystem))));
        let shaped = RefCell::new(0);
        let pieces = shape_code_line(0..text.len(), LEFT, Some(wrap), |range, wrap| {
            *shaped.borrow_mut() += range.len();
            let run = TextRun {
                len: range.len(),
                font: gpui::font(crate::kit::MONO),
                color: transparent_black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            system
                .shape_text(text[range].to_string().into(), px(10.), &[run], wrap, None)
                .ok()
                .map(|mut lines| lines.swap_remove(0))
        });
        let count = pieces.len();
        let mut top = px(0.);
        let mut paras = Vec::new();
        for (piece, (start, left, line)) in pieces.into_iter().enumerate() {
            let (rows, _) = wrapped_rows(&line, start, top, HEIGHT);
            let para_top = top;
            top += HEIGHT * rows.len() as f32;
            paras.push(Para {
                source_line: 0,
                marker: false,
                wraps_on: piece + 1 < count,
                line_height: HEIGHT,
                start,
                end: start + line.text.len(),
                in_order: glyphs_in_order(&line.unwrapped_layout),
                line: line.into(),
                rows,
                left,
                top: para_top,
            });
        }
        let layout = TextLayout {
            paras,
            backdrops: Vec::new(),
            line_height: HEIGHT,
            height: top,
            width: wrap,
            is_placeholder: false,
        };
        (layout, shaped.into_inner())
    }

    #[test]
    fn later_rows_share_one_indent_and_fill_the_width() {
        let text = "x".repeat(200);
        let (layout, _) = lay_out(&text, CELL * 20.);
        let rows: Vec<_> = layout
            .rows()
            .map(|(para, row)| (para.left, row.start, row.end, row.top))
            .collect();
        assert_eq!(rows[0], (LEFT, 0, 20, px(0.)));
        // The indent takes 16 of 120 pixels, which leaves room for 17 cells.
        for (ix, row) in rows.iter().enumerate().skip(1) {
            let start = 20 + (ix - 1) * 17;
            let end = (start + 17).min(200);
            assert_eq!(*row, (LEFT + CODE_HANG, start, end, HEIGHT * ix as f32));
        }
        assert_eq!(rows.last().unwrap().2, 200);
    }

    #[test]
    fn a_line_that_fits_stays_in_one_piece() {
        let (layout, shaped) = lay_out("short", CELL * 20.);
        assert_eq!(layout.rows().count(), 1);
        assert_eq!(layout.paras[0].left, LEFT);
        assert!(!layout.paras[0].wraps_on);
        assert_eq!(shaped, 5);
    }

    #[test]
    fn shaping_grows_with_the_line_and_not_with_its_rows() {
        for len in [1_000, 10_000] {
            let (layout, shaped) = lay_out(&"x".repeat(len), CELL * 20.);
            assert!(layout.rows().count() > len / 20);
            assert_eq!(shaped, len * 2);
        }
    }

    #[test]
    fn offsets_and_positions_agree_across_wrapped_rows() {
        let text = "{\"日本語\": \"żółć 🎉🎉\", \"key\": [1, 2, 3], ".repeat(6);
        let (layout, _) = lay_out(&text, CELL * 24.);
        assert!(layout.rows().count() > 4);
        let mut covered = 0;
        for (_, row) in layout.rows() {
            assert_eq!(row.start, covered);
            covered = row.end;
        }
        assert_eq!(covered, text.len());
        // A click anywhere on the last character lands after it.
        let last = prev_char(&text, text.len());
        for (offset, ch) in text[..last].char_indices() {
            let (para, row) = layout.locate(offset).unwrap();
            assert!((row.start..row.end).contains(&offset), "{offset}");
            let at = layout.position(offset);
            assert_eq!(at.y, row.top);
            assert!(at.x >= para.left);
            // A click just right of a character's left edge lands before it.
            let click = at + point(px(1.), HEIGHT / 2.);
            assert_eq!(layout.offset_at(click, &text), offset, "{ch} at {offset}");
        }
        assert_eq!(layout.locate(text.len()).unwrap().1.end, text.len());
    }

    #[test]
    fn the_first_break_belongs_to_the_row_after_it() {
        let text = "x".repeat(60);
        let (layout, _) = lay_out(&text, CELL * 20.);
        assert_eq!(layout.position(20), point(LEFT + CODE_HANG, HEIGHT));
        // Past the end of the first row, a click stays on that row.
        let past = point(px(500.), px(1.));
        assert_eq!(layout.offset_at(past, &text), 19);
    }

    #[test]
    fn a_click_past_a_wrapped_row_never_splits_a_character() {
        // The accent is a character of its own that belongs to the "e".
        let text = format!("{}e\u{301}{}", "x".repeat(18), "y".repeat(40));
        let (layout, _) = lay_out(&text, CELL * 20.);
        assert_eq!(layout.rows().next().unwrap().1.end, 21);
        let past = point(px(500.), px(1.));
        assert_eq!(layout.offset_at(past, &text), 18);
    }

    #[test]
    fn searching_a_line_finds_what_scanning_it_does() {
        let line = |runs: &[&[usize]]| LineLayout {
            width: px(1000.),
            runs: runs
                .iter()
                .map(|glyphs| gpui::ShapedRun {
                    font_id: gpui::FontId(1),
                    glyphs: glyphs
                        .iter()
                        .map(|&index| gpui::ShapedGlyph {
                            id: gpui::GlyphId(1),
                            position: point(px(index as f32 * 7. + 1.), px(0.)),
                            index,
                            is_emoji: false,
                        })
                        .collect(),
                })
                .collect(),
            ..LineLayout::default()
        };
        // Ligatures skip offsets, combining marks repeat them, and text running
        // right to left goes back.
        let cases: [(&[&[usize]], bool); 6] = [
            (&[], true),
            (&[&[0, 1, 2, 5, 5, 6], &[7], &[9, 12]], true),
            (&[&[0, 1], &[], &[2, 3]], false),
            (&[&[0, 1, 8, 6, 4], &[10]], false),
            (&[&[6, 7], &[0, 2]], false),
            (&[&[3]], true),
        ];
        for (runs, in_order) in cases {
            let line = line(runs);
            assert_eq!(glyphs_in_order(&line), in_order, "{runs:?}");
            for index in 0..15 {
                assert_eq!(
                    x_for_index(&line, in_order, index),
                    line.x_for_index(index),
                    "{index} in {runs:?}"
                );
            }
        }
    }

    #[test]
    fn a_range_finds_just_the_rows_it_reaches() {
        let text = "one two three four five six seven ".repeat(4);
        let (layout, _) = lay_out(&text, CELL * 12.);
        for start in 0..text.len() {
            for end in [start + 1, start + 9, start + 40] {
                let found: Vec<_> = layout
                    .rows_in(start..end)
                    .map(|(_, row)| (row.start, row.end))
                    .collect();
                let reached: Vec<_> = layout
                    .rows()
                    .filter(|(_, row)| row.start.max(start) < row.end.min(end))
                    .map(|(_, row)| (row.start, row.end))
                    .collect();
                assert_eq!(found, reached, "{start}..{end}");
            }
        }
    }
    #[test]
    fn rows_that_go_back_in_the_text_are_all_considered() {
        let (mut layout, _) = lay_out(&"x".repeat(117), CELL * 200.);
        // How a left-to-right line with a right-to-left stretch wraps.
        let para = &mut layout.paras[0];
        para.in_order = false;
        para.rows = [(0, 114), (114, 82), (82, 48), (48, 117)]
            .into_iter()
            .map(|(start, end)| Row {
                start,
                end,
                x0: px(0.),
                top: px(start as f32),
            })
            .collect();
        for offset in 0..=117 {
            let rows = &layout.paras[0].rows;
            let scanned = rows.iter().find(|row| offset < row.end);
            let scanned = scanned.or(rows.last()).unwrap();
            assert_eq!(layout.locate(offset).unwrap().1.start, scanned.start);
            let found = layout.rows_in(offset..offset + 5).map(|(_, row)| row.start);
            let reached = rows
                .iter()
                .filter(|row| row.start.max(offset) < row.end.min(offset + 5))
                .map(|row| row.start);
            assert!(found.eq(reached), "{offset}");
        }
    }
}

/// Editors drawn in a window, over a text system that gives each font its own
/// id and every character the same width.
#[cfg(test)]
mod window_tests {
    use std::borrow::Cow;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use gpui::{
        FontMetrics, FontRun, GlyphId, HeadlessAppContext, NoopTextSystem, PlatformTextSystem,
        RenderGlyphParams, TextRenderingMode, WindowHandle, rems,
    };

    use super::*;
    use crate::markdown::render;

    #[derive(Default)]
    struct Fonts {
        fonts: std::sync::Mutex<Vec<Font>>,
        /// How many times fonts were loaded.
        loads: AtomicUsize,
    }

    impl PlatformTextSystem for Fonts {
        fn add_fonts(&self, _: Vec<Cow<'static, [u8]>>) -> gpui::Result<()> {
            self.loads.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }

        fn all_font_names(&self) -> Vec<String> {
            Vec::new()
        }

        fn font_id(&self, font: &Font) -> gpui::Result<FontId> {
            let mut fonts = self.fonts.lock().unwrap();
            let ix = fonts.iter().position(|known| known == font);
            let ix = ix.unwrap_or_else(|| {
                fonts.push(font.clone());
                fonts.len() - 1
            });
            Ok(FontId(ix + 1 + 1000 * self.loads.load(Ordering::Relaxed)))
        }

        fn font_metrics(&self, font: FontId) -> FontMetrics {
            NoopTextSystem.font_metrics(font)
        }

        fn typographic_bounds(&self, font: FontId, glyph: GlyphId) -> gpui::Result<Bounds<f32>> {
            NoopTextSystem.typographic_bounds(font, glyph)
        }

        fn advance(&self, font: FontId, glyph: GlyphId) -> gpui::Result<Size<f32>> {
            NoopTextSystem.advance(font, glyph)
        }

        fn glyph_for_char(&self, font: FontId, ch: char) -> Option<GlyphId> {
            NoopTextSystem.glyph_for_char(font, ch)
        }

        fn glyph_raster_bounds(
            &self,
            params: &RenderGlyphParams,
        ) -> gpui::Result<Bounds<gpui::DevicePixels>> {
            NoopTextSystem.glyph_raster_bounds(params)
        }

        fn rasterize_glyph(
            &self,
            params: &RenderGlyphParams,
            bounds: Bounds<gpui::DevicePixels>,
        ) -> gpui::Result<(Size<gpui::DevicePixels>, Vec<u8>)> {
            NoopTextSystem.rasterize_glyph(params, bounds)
        }

        fn layout_line(&self, text: &str, size: Pixels, runs: &[FontRun]) -> LineLayout {
            let mut line = NoopTextSystem.layout_line(text, size, runs);
            for (run, font) in line.runs.iter_mut().zip(runs) {
                run.font_id = font.font_id;
            }
            line
        }

        fn recommended_rendering_mode(&self, font: FontId, size: Pixels) -> TextRenderingMode {
            NoopTextSystem.recommended_rendering_mode(font, size)
        }
    }

    struct Host {
        editor: Entity<Editor>,
        width: Pixels,
        text_size: gpui::AbsoluteLength,
        line_height: Pixels,
        color: Hsla,
        family: &'static str,
    }

    impl Render for Host {
        // The tests set sizes the type scale doesn't have.
        #[allow(clippy::disallowed_methods)]
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(self.width)
                .text_size(self.text_size)
                .line_height(self.line_height)
                .text_color(self.color)
                .font_family(self.family)
                .child(self.editor.clone())
        }
    }

    struct Stage {
        cx: HeadlessAppContext,
        window: WindowHandle<Host>,
    }

    impl Stage {
        fn new(build: impl FnOnce(Editor, &mut Context<Editor>) -> Editor) -> Self {
            let mut cx = HeadlessAppContext::new(Arc::new(Fonts::default()));
            cx.update(|cx| cx.set_global(Theme::dark()));
            let window = cx
                .open_window(size(px(900.), px(700.)), |window, cx| {
                    let editor = cx.new(|cx| {
                        let editor = Editor::new(Mode::Multi, "Say something here", window, cx);
                        build(editor, cx)
                    });
                    cx.new(|_| Host {
                        editor,
                        width: px(300.),
                        text_size: rems(0.8).into(),
                        line_height: px(20.),
                        color: gpui::white(),
                        family: "Body",
                    })
                })
                .unwrap();
            let mut stage = Self { cx, window };
            stage.draw();
            stage
        }

        fn shown(source: &str) -> Self {
            Self::new(|editor, cx| {
                let mut editor = editor.read_only().paragraph_gap(px(8.));
                editor.set_rendered(render(source), cx);
                editor
            })
        }

        fn host<R>(
            &mut self,
            f: impl FnOnce(&mut Host, &mut Window, &mut Context<Host>) -> R,
        ) -> R {
            self.window.update(&mut self.cx, f).unwrap()
        }

        fn editor<R>(
            &mut self,
            f: impl FnOnce(&mut Editor, &mut Window, &mut Context<Editor>) -> R,
        ) -> R {
            self.host(|host, window, cx| host.editor.update(cx, |editor, cx| f(editor, window, cx)))
        }

        fn draw(&mut self) {
            self.host(|_, _, cx| cx.notify());
        }

        fn layout(&mut self) -> Rc<TextLayout> {
            self.draw();
            self.editor(|editor, _, _| editor.layout.clone().unwrap())
        }

        /// The layout with every glyph, style and place in it.
        fn dump(&mut self) -> String {
            let layout = self.layout();
            let mut dump = format!("{:?} {:?}", layout.height, layout.width);
            for para in &layout.paras {
                dump += &format!("\n{:?} {:?} {:?}", para.left, para.top, para.line);
            }
            for (para, row) in layout.rows() {
                dump += &format!("\n{:?} {} {} {:?}", para.left, row.start, row.end, row.top);
            }
            for (bounds, _) in &layout.backdrops {
                dump += &format!("\n{bounds:?}");
            }
            dump
        }
    }

    const SOURCE: &str = "# Head\n\nSome **bold** `code` in a paragraph that goes on for a \
        few rows.\n\n- one\n- two\n\n> said\n\n```\nlet a = 1;\n```\n\n| a | b |\n| - | - |\n| c | d |\n";

    /// Draws after `change`, checking that it shows and that a layout made from
    /// nothing comes out the same.
    fn changes(stage: &mut Stage, what: &str, change: impl FnOnce(&mut Stage)) {
        let before = stage.dump();
        change(stage);
        let after = stage.dump();
        assert_ne!(after, before, "{what} left the layout as it was");
        stage.editor(|editor, _, _| editor.laid_out = None);
        assert_eq!(after, stage.dump(), "{what} left something behind");
    }

    #[test]
    fn a_shown_text_keeps_its_layout_until_something_in_it_changes() {
        let mut stage = Stage::shown(SOURCE);
        let first = stage.layout();
        stage.editor(|editor, _, cx| editor.select_all_text(cx));
        assert!(Rc::ptr_eq(&first, &stage.layout()));

        type Change = fn(&mut Editor);
        let contents: [(&str, Change); 11] = [
            ("text", |editor| {
                editor.content = editor.content.replace("two", "TWO")
            }),
            ("style", |editor| {
                let bold = editor.spans.iter_mut().find(|span| span.style.bold);
                bold.unwrap().style.italic = true;
            }),
            ("link", |editor| {
                let code = editor.spans.iter_mut().find(|span| span.style.code);
                code.unwrap().style.link = Some("https://a.test".into());
            }),
            ("composed text", |editor| editor.marked = Some(2..4)),
            ("tints", |editor| {
                editor.tinted = editor.content.clone();
                editor.tints = vec![Tint {
                    range: 0..3,
                    color: gpui::red(),
                    background: gpui::blue(),
                }];
            }),
            ("tight lines", |editor| editor.tight.clear()),
            ("quotes", |editor| editor.quotes.clear()),
            ("lists", |editor| editor.lists.clear()),
            ("blocks", |editor| editor.blocks.clear()),
            ("paragraph gap", |editor| {
                editor.paragraph_gap = Some(px(3.))
            }),
            ("wrapping", |editor| editor.mode = Mode::Single),
        ];
        for (what, change) in contents {
            changes(&mut stage, what, |stage| {
                stage.editor(|editor, _, _| change(editor));
            });
        }
    }

    #[test]
    fn a_shown_text_keeps_its_layout_until_what_is_around_it_changes() {
        let mut stage = Stage::shown(SOURCE);
        let first = stage.layout();
        assert!(Rc::ptr_eq(&first, &stage.layout()));

        type Change = fn(&mut Stage);
        let around: [(&str, Change); 8] = [
            ("width", |stage| {
                stage.host(|host, _, _| host.width = px(220.))
            }),
            ("text size", |stage| {
                stage.host(|host, _, _| host.text_size = rems(1.).into())
            }),
            ("root text size", |stage| {
                stage.host(|_, window, _| window.set_rem_size(px(19.)))
            }),
            ("line height", |stage| {
                stage.host(|host, _, _| host.line_height = px(27.))
            }),
            ("color", |stage| {
                stage.host(|host, _, _| host.color = gpui::red())
            }),
            ("font", |stage| {
                stage.host(|host, _, _| host.family = "Other")
            }),
            ("theme", |stage| {
                stage.cx.update(|cx| cx.set_global(Theme::light()))
            }),
            ("loaded fonts", |stage| {
                stage
                    .cx
                    .update(|cx| cx.text_system().add_fonts(Vec::new()).unwrap())
            }),
        ];
        for (what, change) in around {
            changes(&mut stage, what, change);
        }
    }

    #[test]
    fn setting_text_replaces_what_an_editor_shows() {
        let mut stage = Stage::shown(SOURCE);
        changes(&mut stage, "markdown", |stage| {
            stage.editor(|editor, _, cx| editor.set_rendered(render("*new* words"), cx));
        });
        changes(&mut stage, "same words, other style", |stage| {
            stage.editor(|editor, _, cx| editor.set_rendered(render("**new** words"), cx));
        });
        changes(&mut stage, "plain text", |stage| {
            stage.editor(|editor, _, cx| editor.set_text("new words", cx));
        });
        changes(&mut stage, "no text", |stage| {
            stage.editor(|editor, _, cx| editor.set_text("", cx));
        });
        changes(&mut stage, "placeholder tints", |stage| {
            let tint = Tint {
                range: 4..9,
                color: gpui::red(),
                background: gpui::red(),
            };
            stage.editor(|editor, _, cx| editor.set_placeholder_tints(vec![tint], cx));
        });
        changes(&mut stage, "placeholder", |stage| {
            stage.editor(|editor, _, _| editor.placeholder = "Something else".into());
        });
    }

    #[test]
    fn a_text_laid_out_at_two_widths_in_turn_keeps_both() {
        let mut stage = Stage::shown(SOURCE);
        let wide = stage.layout();
        stage.host(|host, _, _| host.width = px(200.));
        let narrow = stage.layout();
        assert!(narrow.height > wide.height);
        stage.host(|host, _, _| host.width = px(300.));
        assert!(Rc::ptr_eq(&wide, &stage.layout()));
        for width in 100..120 {
            stage.host(|host, _, _| host.width = px(width as f32));
            stage.draw();
        }
        let kept = stage.editor(|editor, _, _| editor.laid_out.as_ref().unwrap().layouts.len());
        assert_eq!(kept, KEPT_LAYOUTS);
    }

    #[test]
    fn typing_shows_at_once_and_an_edited_text_keeps_no_layout_between_frames() {
        let mut stage = Stage::new(|mut editor, cx| {
            editor.set_text("first line\nsecond line", cx);
            editor
        });
        for typed in ["a", "\n", "é", "🎉 and more words than fit on a row"] {
            changes(&mut stage, typed, |stage| {
                stage.editor(|editor, window, cx| {
                    editor.replace_text_in_range(None, typed, window, cx);
                });
            });
            assert!(stage.editor(|editor, _, _| editor.laid_out.is_none()));
        }
        changes(&mut stage, "composing", |stage| {
            stage.editor(|editor, window, cx| {
                editor.replace_and_mark_text_in_range(None, "に", None, window, cx);
            });
        });
        changes(&mut stage, "undo", |stage| {
            stage.editor(|editor, window, cx| {
                editor.unmark_text(window, cx);
                editor.undo(&Undo, window, cx);
            });
        });
    }

    #[test]
    fn clicks_follow_a_text_that_changed_under_them() {
        let mut stage = Stage::shown("aaaa bbbb");
        let at = |stage: &mut Stage, x: f32, y: f32| {
            stage.draw();
            stage.editor(|editor, _, _| editor.index_for_position(point(px(x), px(y))))
        };
        assert_eq!(at(&mut stage, 1., 30.), 0);
        stage.editor(|editor, _, cx| editor.set_rendered(render("aaaa\n\nbbbb"), cx));
        // The second paragraph starts a gap below the first.
        assert_eq!(at(&mut stage, 1., 30.), 5);
        stage.host(|host, _, _| host.line_height = px(60.));
        assert_eq!(at(&mut stage, 1., 30.), 0);
    }
    #[test]
    fn a_caret_blinks_only_where_text_can_be_edited() {
        // How often half a caret's cycle passed in a while.
        let blinks = |stage: &mut Stage| {
            let mut blinks = 0;
            let mut on = stage.editor(|editor, _, _| editor.caret_on);
            for _ in 0..6 {
                stage.cx.advance_clock(Duration::from_millis(530));
                stage.cx.run_until_parked();
                let now = stage.editor(|editor, _, _| editor.caret_on);
                blinks += usize::from(std::mem::replace(&mut on, now) != now);
            }
            blinks
        };
        let focus = |stage: &mut Stage| {
            stage.editor(|editor, window, cx| {
                window.activate_window();
                window.focus(&editor.focus, cx);
            });
            stage.draw();
            stage.cx.run_until_parked();
            assert!(stage.editor(|editor, _, _| editor.focused));
        };

        let mut stage = Stage::shown(SOURCE);
        focus(&mut stage);
        stage.editor(|editor, window, cx| editor.move_to(3, window, cx));
        assert_eq!(blinks(&mut stage), 0);

        let mut stage = Stage::new(|editor, _| editor);
        assert_eq!(blinks(&mut stage), 0);
        focus(&mut stage);
        assert_eq!(blinks(&mut stage), 6);
        stage.editor(|editor, _, cx| editor.set_read_only(true, cx));
        assert_eq!(blinks(&mut stage), 0);
        stage.editor(|editor, _, cx| editor.set_read_only(false, cx));
        assert_eq!(blinks(&mut stage), 6);
        stage.editor(|_, window, cx| window.blur(cx));
        stage.draw();
        stage.cx.run_until_parked();
        assert_eq!(blinks(&mut stage), 0);
        stage.editor(|editor, _, cx| {
            editor.set_read_only(true, cx);
            editor.set_read_only(false, cx);
        });
        assert_eq!(blinks(&mut stage), 0);
    }
    #[test]
    fn markdown_is_read_again_only_when_it_or_the_text_changed() {
        let mut stage = Stage::new(|editor, _| editor.read_only());
        let mut show = |source: &str, before: fn(&mut Editor, &mut Context<Editor>)| {
            stage.editor(|editor, _, cx| {
                before(editor, cx);
                editor.show_markdown(source, cx);
                (
                    editor.content.clone(),
                    editor.spans.len(),
                    editor.selected.clone(),
                )
            })
        };
        let shown = |text: &str, spans, selected| (text.to_string(), spans, selected);
        assert_eq!(show("a **b**", |_, _| {}), shown("a b", 1, 3..3));
        // Unread, so the missing style goes unnoticed.
        let unstyle = show("a **b**", |editor, _| editor.spans.clear());
        assert_eq!(unstyle, shown("a b", 0, 3..3));
        assert_eq!(show("a __b__", |_, _| {}), shown("a b", 1, 3..3));
        // Other Markdown for what shows already leaves the selection.
        let select = show("a **b**", |editor, cx| editor.select_all_text(cx));
        assert_eq!(select, shown("a b", 1, 0..3));
        let empty = show("a **b**", |editor, cx| editor.set_text("", cx));
        assert_eq!(empty, shown("a b", 1, 3..3));
        assert_eq!(show("a **c**", |_, _| {}), shown("a c", 1, 3..3));
        assert_eq!(show("", |_, _| {}), shown("", 0, 0..0));
    }
}
