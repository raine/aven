use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect, Size};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Paragraph, ScrollbarState};

use super::ViewState;
use super::dialog::Dialog;
use super::input::input_line;
use super::scroll::{clamp_scroll_start, render_vertical_scrollbar};
use crate::config::CustomTuiCommandTarget;
use crate::tui::app::{DetailSection, DetailTargetId};
use crate::tui::event::{
    Action, BulkSupport, CatalogCommand, CommandCatalog, CommandContext, RoutingDomain,
};
use crate::tui::theme::Theme;

/// A help row for keys the detail screen handles, written with default keys.
struct HelpTopic {
    keys: &'static str,
    description: &'static str,
    section: &'static str,
}

const DETAIL_HELP_TOPICS: &[HelpTopic] = &[
    HelpTopic {
        keys: "Esc",
        description: "back one level",
        section: "General",
    },
    HelpTopic {
        keys: "Enter",
        description: "open focused relationship or attachment",
        section: "General",
    },
    HelpTopic {
        keys: "q",
        description: "close detail",
        section: "General",
    },
    HelpTopic {
        keys: "?",
        description: "toggle task detail help",
        section: "General",
    },
    HelpTopic {
        keys: "Tab/Shift+Tab",
        description: "focus relationships and attachments",
        section: "Task detail",
    },
    HelpTopic {
        keys: "s / t d",
        description: "set focused related task status / done",
        section: "Task detail",
    },
    HelpTopic {
        keys: "t U / t c r",
        description: "unlink focused relationship",
        section: "Task detail",
    },
    HelpTopic {
        keys: "y r / y i / t D",
        description: "copy focused related ref / id or delete task",
        section: "Task detail",
    },
    HelpTopic {
        keys: "C-d C-u",
        description: "scroll one page",
        section: "Task detail",
    },
    HelpTopic {
        keys: "j/k Up/Down",
        description: "scroll one line",
        section: "Task detail",
    },
    HelpTopic {
        keys: "[/]",
        description: "select previous or next task",
        section: "Task detail",
    },
];

const ATTACHMENT_DETAIL_HELP_TOPICS: &[HelpTopic] = &[
    HelpTopic {
        keys: "Esc",
        description: "clear attachment focus",
        section: "General",
    },
    HelpTopic {
        keys: "Enter / o",
        description: "open focused attachment",
        section: "Attachment",
    },
    HelpTopic {
        keys: "s",
        description: "save focused attachment",
        section: "Attachment",
    },
    HelpTopic {
        keys: "D",
        description: "delete focused attachment",
        section: "Attachment",
    },
    HelpTopic {
        keys: "Tab/Shift+Tab",
        description: "focus next or previous detail row",
        section: "Attachment",
    },
];

const NOTE_DETAIL_HELP_TOPICS: &[HelpTopic] = &[
    HelpTopic {
        keys: "Esc",
        description: "clear note focus",
        section: "General",
    },
    HelpTopic {
        keys: "e",
        description: "edit focused note",
        section: "Note",
    },
    HelpTopic {
        keys: "D",
        description: "delete focused note",
        section: "Note",
    },
    HelpTopic {
        keys: "Tab/Shift+Tab",
        description: "focus next or previous detail row",
        section: "Note",
    },
];

const DISCLOSURE_DETAIL_HELP_TOPICS: &[HelpTopic] = &[
    HelpTopic {
        keys: "Esc",
        description: "clear disclosure focus",
        section: "General",
    },
    HelpTopic {
        keys: "Enter",
        description: "expand relationship rows",
        section: "Relationship",
    },
    HelpTopic {
        keys: "Tab/Shift+Tab",
        description: "focus next or previous detail row",
        section: "Relationship",
    },
];

const CHILD_DETAIL_HELP_TOPICS: &[HelpTopic] = &[
    HelpTopic {
        keys: "Esc",
        description: "clear child focus",
        section: "General",
    },
    HelpTopic {
        keys: "Enter",
        description: "open focused child",
        section: "General",
    },
    HelpTopic {
        keys: "?",
        description: "toggle child task help",
        section: "General",
    },
    HelpTopic {
        keys: "q",
        description: "close detail",
        section: "General",
    },
    HelpTopic {
        keys: "Tab/Shift+Tab",
        description: "focus next or previous detail row",
        section: "Child task",
    },
    HelpTopic {
        keys: "j/k Up/Down",
        description: "focus next or previous child",
        section: "Child task",
    },
    HelpTopic {
        keys: "s / d / x",
        description: "choose status / mark done / cancel",
        section: "Child task",
    },
    HelpTopic {
        keys: "y t / y r / y i",
        description: "copy title / display ref / durable ID",
        section: "Child task",
    },
    HelpTopic {
        keys: "t c r",
        description: "unlink from epic after confirmation",
        section: "Child task",
    },
    HelpTopic {
        keys: "t D",
        description: "delete task after confirmation",
        section: "Child task",
    },
    HelpTopic {
        keys: "u",
        description: "undo last TUI mutation",
        section: "Child task",
    },
];

const HELP_DIALOG_MAX_WIDTH: u16 = 112;
const HELP_DIALOG_MAX_HEIGHT: u16 = 28;
#[cfg(test)]
const DEFAULT_UNDO_DESCRIPTION: &str = "undo last TUI mutation";

fn help_dialog_height(frame_height: u16) -> u16 {
    frame_height.saturating_sub(4).min(HELP_DIALOG_MAX_HEIGHT)
}

fn help_dialog_size(area: Rect) -> (u16, u16) {
    (
        area.width.saturating_sub(6).min(HELP_DIALOG_MAX_WIDTH),
        help_dialog_height(area.height),
    )
}

#[derive(Clone)]
struct HelpLayout {
    area: Rect,
    content: Rect,
    columns: Vec<(Rect, Vec<Line<'static>>)>,
}

impl HelpLayout {
    fn rows(&self) -> usize {
        self.columns
            .iter()
            .map(|(_, lines)| lines.len())
            .max()
            .unwrap_or(0)
    }

    fn cap(&self) -> u16 {
        self.rows()
            .saturating_sub(self.content.height as usize)
            .min(u16::MAX as usize) as u16
    }

    fn render(self, frame: &mut Frame, theme: &Theme, title: &str, scroll: u16) {
        let rows = self.rows();
        let scroll = scroll.min(self.cap());
        let mut dialog = Dialog::new(theme, title, self.area.width, self.area.height);
        if let Some(position) = detail_help_scroll_title(scroll, self.content.height, rows) {
            dialog = dialog.right_title(Line::from(Span::styled(position, theme.muted())));
        }
        dialog.render_block_at(frame, self.area);
        for (area, lines) in self.columns {
            let visible = lines
                .into_iter()
                .skip(scroll as usize)
                .take(area.height as usize)
                .collect::<Vec<_>>();
            frame.render_widget(
                Paragraph::new(Text::from(visible))
                    .style(Style::new().fg(theme.fg).bg(theme.bg_raised)),
                area,
            );
        }
        render_vertical_scrollbar(
            frame,
            &crate::tui::theme::Theme::dark(),
            self.content,
            rows,
            scroll,
        );
    }
}

fn help_geometry(size: Size) -> (Rect, Rect, Rect) {
    let screen = Rect::from((ratatui::layout::Position::ORIGIN, size));
    let (width, height) = help_dialog_size(screen);
    let area = crate::tui::overlay::dialog_area(screen, width, height);
    let content = Dialog::content_area(area);
    // Leave one blank cell between descriptions and the scrollbar.
    let text = Rect {
        width: content.width.saturating_sub(2),
        ..content
    };
    (area, content, text)
}

fn wrap_help_lines(lines: Vec<Line<'static>>, width: usize) -> Vec<Line<'static>> {
    let mut wrapped = Vec::new();
    for line in lines {
        if line.spans.len() != 2 {
            wrapped.push(line);
            continue;
        }
        let keys = &line.spans[0];
        let description = &line.spans[1];
        let indent = keys.width();
        let description_width = width.saturating_sub(indent);
        if description_width == 0 {
            // Below the supported TUI size, preserve text in stacked rows.
            for span in &line.spans {
                for range in crate::tui::text::title_line_ranges(span.content.trim_end(), width) {
                    wrapped.push(Line::from(Span::styled(
                        span.content.trim_end()[range].to_string(),
                        span.style,
                    )));
                }
            }
            continue;
        }
        for (index, range) in
            crate::tui::text::title_line_ranges(&description.content, description_width)
                .into_iter()
                .enumerate()
        {
            wrapped.push(Line::from(vec![
                Span::styled(
                    if index == 0 {
                        keys.content.to_string()
                    } else {
                        " ".repeat(indent)
                    },
                    keys.style,
                ),
                Span::styled(description.content[range].to_string(), description.style),
            ]));
        }
    }
    wrapped
}

fn help_layout(
    theme: &Theme,
    catalog: &CommandCatalog,
    size: Size,
    undo_description: &str,
) -> HelpLayout {
    let (area, content, text) = help_geometry(size);
    let [left, _, right] = Layout::horizontal([
        Constraint::Ratio(1, 2),
        Constraint::Length(4),
        Constraint::Ratio(1, 2),
    ])
    .areas(text);
    let columns = if left.width.min(right.width).saturating_sub(14) >= 30 {
        help_columns_for_widths(theme, catalog, (left.width, right.width), undo_description)
            .into_iter()
            .zip([left, right])
            .map(|(sections, area)| {
                (
                    area,
                    wrap_help_lines(
                        help_column_lines(theme, catalog, &sections, undo_description),
                        area.width as usize,
                    ),
                )
            })
            .collect::<Vec<_>>()
    } else {
        vec![(
            text,
            wrap_help_lines(
                help_column_lines(
                    theme,
                    catalog,
                    CommandContext::Normal.sections(),
                    undo_description,
                ),
                text.width as usize,
            ),
        )]
    };
    HelpLayout {
        area,
        content,
        columns,
    }
}

fn detail_help_layout(
    theme: &Theme,
    catalog: &CommandCatalog,
    size: Size,
    focused_target: Option<&DetailTargetId>,
    undo_description: &str,
) -> HelpLayout {
    let (area, content, text) = help_geometry(size);
    let lines = wrap_help_lines(
        detail_help_lines_for(theme, catalog, focused_target, undo_description),
        text.width as usize,
    );
    HelpLayout {
        area,
        content,
        columns: vec![(text, lines)],
    }
}

pub(super) fn render_help(
    frame: &mut Frame,
    theme: &Theme,
    catalog: &CommandCatalog,
    scroll: u16,
    undo_description: &str,
) {
    help_layout(theme, catalog, frame.area().as_size(), undo_description).render(
        frame,
        theme,
        "Shortcuts",
        scroll,
    );
}

#[cfg(test)]
fn help_columns() -> [Vec<&'static str>; 2] {
    let theme = Theme::dark();
    let catalog = &CommandCatalog::default();
    let layout = help_layout(
        &theme,
        catalog,
        Size::new(270, 30),
        DEFAULT_UNDO_DESCRIPTION,
    );
    help_columns_for_widths(
        &theme,
        catalog,
        (layout.columns[0].0.width, layout.columns[1].0.width),
        DEFAULT_UNDO_DESCRIPTION,
    )
}

fn help_columns_for_widths(
    theme: &Theme,
    catalog: &CommandCatalog,
    widths: (u16, u16),
    undo_description: &str,
) -> [Vec<&'static str>; 2] {
    let section_count = CommandContext::Normal.sections().len();
    let section_rows = |width: u16| {
        CommandContext::Normal
            .sections()
            .iter()
            .map(|section| {
                let lines = help_column_lines(theme, catalog, &[*section], undo_description);
                wrap_help_lines(lines, width as usize).len()
            })
            .collect::<Vec<_>>()
    };
    let left_section_rows = section_rows(widths.0);
    let right_section_rows = section_rows(widths.1);
    let mut best_mask = 1;
    let mut best_score = (usize::MAX, usize::MAX, usize::MAX);

    for mask in 1usize..(1usize << section_count) - 1 {
        if mask & 1 == 0 {
            continue;
        }
        let left_count = mask.count_ones() as usize;
        let right_count = section_count - left_count;
        let left_rows = left_section_rows
            .iter()
            .enumerate()
            .filter(|(index, _)| mask & (1usize << index) != 0)
            .map(|(_, rows)| *rows)
            .sum::<usize>()
            + left_count.saturating_sub(1);
        let right_rows = right_section_rows
            .iter()
            .enumerate()
            .filter(|(index, _)| mask & (1usize << index) == 0)
            .map(|(_, rows)| *rows)
            .sum::<usize>()
            + right_count.saturating_sub(1);
        let tail_left = (section_count.saturating_sub(3)..section_count)
            .filter(|index| mask & (1usize << index) != 0)
            .count();
        let tail_right = 3 - tail_left;
        let score = (
            left_rows.abs_diff(right_rows),
            tail_left.abs_diff(tail_right),
            left_count.abs_diff(right_count),
        );
        if score < best_score {
            best_mask = mask;
            best_score = score;
        }
    }

    let mut left = Vec::new();
    let mut right = Vec::new();
    for (index, section) in CommandContext::Normal.sections().iter().enumerate() {
        if best_mask & (1usize << index) != 0 {
            left.push(*section);
        } else {
            right.push(*section);
        }
    }

    [left, right]
}

fn render_scrollable_help_lines(
    frame: &mut Frame,
    theme: &Theme,
    area: Rect,
    lines: Vec<Line<'static>>,
    scroll: u16,
) {
    let content_height = lines.len();
    let visible_rows = area.height as usize;
    let start = clamp_scroll_start(scroll, content_height, visible_rows);
    let visible = lines
        .into_iter()
        .skip(start)
        .take(visible_rows)
        .collect::<Vec<_>>();
    frame.render_widget(
        Paragraph::new(Text::from(visible)).style(Style::new().fg(theme.fg).bg(theme.bg_raised)),
        area,
    );
    render_vertical_scrollbar(
        frame,
        &crate::tui::theme::Theme::dark(),
        area,
        content_height,
        scroll,
    );
}

fn focused_epic_child(target: Option<&DetailTargetId>) -> bool {
    matches!(
        target,
        Some(DetailTargetId::Task {
            section: DetailSection::EpicChildren,
            ..
        })
    )
}

pub(super) fn render_detail_help(
    frame: &mut Frame,
    theme: &Theme,
    catalog: &CommandCatalog,
    scroll: u16,
    focused_target: Option<&DetailTargetId>,
    undo_description: &str,
) {
    let child_help = focused_epic_child(focused_target);
    let title = if child_help {
        "Child task shortcuts"
    } else {
        "Task detail shortcuts"
    };
    detail_help_layout(
        theme,
        catalog,
        frame.area().as_size(),
        focused_target,
        undo_description,
    )
    .render(frame, theme, title, scroll);
}

fn detail_help_lines_for(
    theme: &Theme,
    catalog: &CommandCatalog,
    focused_target: Option<&DetailTargetId>,
    undo_description: &str,
) -> Vec<Line<'static>> {
    let domain = focused_target.map_or(RoutingDomain::DetailParent, DetailTargetId::routing_domain);
    if focused_epic_child(focused_target) {
        return focused_help_lines(
            theme,
            catalog,
            domain,
            CHILD_DETAIL_HELP_TOPICS,
            undo_description,
        );
    }
    if matches!(focused_target, Some(DetailTargetId::Attachment { .. })) {
        return focused_help_lines(
            theme,
            catalog,
            domain,
            ATTACHMENT_DETAIL_HELP_TOPICS,
            undo_description,
        );
    }
    if matches!(focused_target, Some(DetailTargetId::Note { .. })) {
        return focused_help_lines(
            theme,
            catalog,
            domain,
            NOTE_DETAIL_HELP_TOPICS,
            undo_description,
        );
    }
    if matches!(focused_target, Some(DetailTargetId::Expand { .. })) {
        return focused_help_lines(
            theme,
            catalog,
            domain,
            DISCLOSURE_DETAIL_HELP_TOPICS,
            undo_description,
        );
    }
    detail_help_lines(theme, catalog, undo_description)
}

fn focused_help_lines(
    theme: &Theme,
    catalog: &CommandCatalog,
    domain: RoutingDomain,
    topics: &[HelpTopic],
    undo_description: &str,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut sections = Vec::new();
    for section in topics.iter().map(|topic| topic.section) {
        if sections.contains(&section) {
            continue;
        }
        sections.push(section);
        let rows = topics
            .iter()
            .filter(|topic| topic.section == section)
            .filter_map(|topic| detail_help_line(theme, catalog, domain, topic, undo_description))
            .collect::<Vec<_>>();
        push_help_section(theme, &mut lines, section, rows);
    }
    lines
}

fn push_help_section(
    theme: &Theme,
    lines: &mut Vec<Line<'static>>,
    section: &'static str,
    rows: Vec<Line<'static>>,
) {
    if rows.is_empty() {
        return;
    }
    if !lines.is_empty() {
        lines.push(Line::from(""));
    }
    lines.push(Line::from(Span::styled(
        section,
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
    )));
    lines.extend(rows);
}

fn detail_help_lines(
    theme: &Theme,
    catalog: &CommandCatalog,
    undo_description: &str,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for section in CommandContext::Detail.sections() {
        let mut rows = DETAIL_HELP_TOPICS
            .iter()
            .filter(|topic| topic.section == *section)
            .filter_map(|topic| {
                let domain = RoutingDomain::DetailParent;
                detail_help_line(theme, catalog, domain, topic, undo_description)
            })
            .collect::<Vec<_>>();
        rows.extend(
            help_commands(catalog, CommandContext::Detail, section)
                .into_iter()
                .map(|command| {
                    help_command_line(theme, command, CommandContext::Detail, undo_description)
                }),
        );
        push_help_section(theme, &mut lines, section, rows);
    }
    lines
}

/// Built-in commands of a help section that have a key.
fn help_commands<'a>(
    catalog: &'a CommandCatalog,
    context: CommandContext,
    section: &str,
) -> Vec<CatalogCommand<'a>> {
    catalog
        .commands(context)
        .into_iter()
        .filter(|command| {
            !command.is_custom()
                && command.section() == section
                && !command.keys(context).is_empty()
        })
        .collect()
}

/// The key column of a help row, with a space before the description even when
/// the keys are wider than the column.
fn help_key_span(theme: &Theme, keys: &str, width: usize) -> Span<'static> {
    let width = width.max(unicode_width::UnicodeWidthStr::width(keys) + 1);
    Span::styled(format!("{keys:<width$}"), theme.muted())
}

fn detail_help_line(
    theme: &Theme,
    catalog: &CommandCatalog,
    domain: RoutingDomain,
    topic: &HelpTopic,
    undo_description: &str,
) -> Option<Line<'static>> {
    let (keys, description) = catalog.full_hint(domain, topic.keys, topic.description)?;
    Some(Line::from(vec![
        help_key_span(theme, &keys, 18),
        Span::styled(
            if topic.keys == "u" {
                undo_description.to_string()
            } else {
                description
            },
            theme.dim(),
        ),
    ]))
}

fn detail_help_scroll_title(scroll: u16, visible_rows: u16, max_rows: usize) -> Option<String> {
    let visible_rows = visible_rows as usize;
    if max_rows <= visible_rows {
        return None;
    }
    let total = max_rows.saturating_sub(visible_rows).saturating_add(1);
    let current = (scroll as usize).saturating_add(1).min(total);
    Some(format!(" {current}/{total} "))
}

fn help_column_lines(
    theme: &Theme,
    catalog: &CommandCatalog,
    sections: &[&'static str],
    undo_description: &str,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for section in sections {
        let commands = help_commands(catalog, CommandContext::Normal, section);
        if commands.is_empty() {
            continue;
        }
        if !lines.is_empty() {
            lines.push(Line::from(""));
        }
        lines.push(Line::from(Span::styled(
            *section,
            Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
        )));
        for command in commands {
            lines.push(help_command_line(
                theme,
                command,
                CommandContext::Normal,
                undo_description,
            ));
        }
    }
    lines
}

pub(crate) fn help_scroll_cap(
    theme: &Theme,
    catalog: &CommandCatalog,
    size: Size,
    undo_description: &str,
) -> u16 {
    help_layout(theme, catalog, size, undo_description).cap()
}

pub(crate) fn detail_help_scroll_cap(
    theme: &Theme,
    catalog: &CommandCatalog,
    size: Size,
    focused_target: Option<&DetailTargetId>,
    undo_description: &str,
) -> u16 {
    detail_help_layout(theme, catalog, size, focused_target, undo_description).cap()
}

fn command_name_style(theme: &Theme) -> Style {
    Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)
}

fn catalog_command_hint_line(
    theme: &Theme,
    leading: Span<'static>,
    command: CatalogCommand<'_>,
    command_name_width: usize,
) -> Line<'static> {
    let name_style = if command.is_custom() {
        Style::new().fg(theme.custom_command_name)
    } else {
        command_name_style(theme)
    };
    let mut spans = vec![
        leading,
        Span::styled(
            format!("{:<command_name_width$}", command_label(command.name())),
            name_style,
        ),
    ];
    if command.is_custom() {
        spans.push(Span::styled(
            " custom ",
            Style::new().fg(theme.custom_command_tag),
        ));
    }
    spans.push(Span::styled(command.description().to_string(), theme.dim()));
    Line::from(spans)
}

fn command_label(name: &str) -> String {
    format!(":{name}")
}

fn command_name_width<S: AsRef<str>>(names: impl IntoIterator<Item = S>) -> usize {
    names
        .into_iter()
        .map(|name| unicode_width::UnicodeWidthStr::width(command_label(name.as_ref()).as_str()))
        .max()
        .unwrap_or(19)
        .max(19)
        .saturating_add(2)
}

fn help_command_line(
    theme: &Theme,
    command: CatalogCommand<'_>,
    context: CommandContext,
    undo_description: &str,
) -> Line<'static> {
    let keys = command
        .keys(context)
        .iter()
        .map(|key| key.label.as_str())
        .collect::<Vec<_>>()
        .join("/");
    let key_width = match context {
        CommandContext::Normal => 14,
        CommandContext::Detail => 18,
    };
    let mut spans = vec![help_key_span(theme, &keys, key_width)];
    spans.push(Span::styled(
        if command
            .built_in()
            .is_some_and(|spec| spec.action == Action::Undo)
        {
            undo_description.to_string()
        } else {
            command.description().to_string()
        },
        theme.dim(),
    ));
    Line::from(spans)
}

struct CommandPaletteOptions<'a> {
    highlighted: bool,
    annotation: Option<String>,
    unavailable_reason: Option<&'a str>,
    description_override: Option<&'a str>,
    name: &'a str,
}

fn command_palette_line(
    theme: &Theme,
    command: CatalogCommand<'_>,
    context: CommandContext,
    command_name_width: usize,
    line_width: usize,
    options: CommandPaletteOptions<'_>,
) -> Line<'static> {
    let CommandPaletteOptions {
        highlighted,
        annotation,
        unavailable_reason,
        description_override,
        name,
    } = options;
    let keys = command.preferred_key(context).unwrap_or("");
    let mut spans = vec![
        Span::styled(format!("{keys:<9} "), theme.muted()),
        Span::styled(
            format!("{:<command_name_width$}", command_label(name)),
            if command.is_custom() {
                Style::new()
                    .fg(theme.custom_command_name)
                    .add_modifier(Modifier::BOLD)
            } else {
                command_name_style(theme)
            },
        ),
    ];
    if let Some(annotation) = annotation {
        spans.push(Span::styled(annotation, theme.muted()));
    }
    if let Some(reason) = unavailable_reason {
        spans.push(Span::styled(format!("disabled: {reason} · "), theme.dim()));
    }
    let used_width = spans
        .iter()
        .map(|span| unicode_width::UnicodeWidthStr::width(span.content.as_ref()))
        .sum::<usize>();
    let origin_tag = command.is_custom().then_some("custom");
    let origin_right_padding = usize::from(origin_tag.is_some()) * 2;
    let origin_width = origin_tag.map_or(0, |tag| {
        unicode_width::UnicodeWidthStr::width(tag)
            .saturating_add(2)
            .saturating_add(origin_right_padding)
    });
    let description = crate::tui::text::truncate_width(
        description_override.unwrap_or_else(|| command.description()),
        line_width.saturating_sub(used_width.saturating_add(origin_width)),
    );
    spans.push(Span::styled(description, theme.dim()));
    if let Some(tag) = origin_tag {
        let used_width = spans
            .iter()
            .map(|span| unicode_width::UnicodeWidthStr::width(span.content.as_ref()))
            .sum::<usize>();
        let tag_width = unicode_width::UnicodeWidthStr::width(tag);
        spans.push(Span::raw(
            " ".repeat(
                line_width.saturating_sub(
                    used_width
                        .saturating_add(tag_width)
                        .saturating_add(origin_right_padding),
                ),
            ),
        ));
        spans.push(Span::styled(tag, Style::new().fg(theme.custom_command_tag)));
        spans.push(Span::raw(" ".repeat(origin_right_padding)));
    }
    if unavailable_reason.is_some() {
        for span in &mut spans {
            span.style = span.style.patch(theme.dim());
        }
    }
    let mut line = Line::from(spans);
    if highlighted {
        line.style = line.style.patch(theme.highlight());
        for span in &mut line.spans {
            span.style = span.style.patch(theme.highlight());
        }
        line.spans
            .push(Span::styled(" ".repeat(80), theme.highlight()));
    }
    line
}

pub(super) struct CommandRenderContext<'a> {
    pub(super) theme: &'a Theme,
    pub(super) session: &'a crate::tui::event::CommandSessionSnapshot,
    pub(super) catalog: &'a CommandCatalog,
    pub(super) candidates: &'a [crate::tui::event::CommandCandidate],
    pub(super) undo_description: &'a str,
}

pub(super) fn render_command(
    frame: &mut Frame,
    input: &str,
    cursor: usize,
    highlighted: Option<usize>,
    render_context: CommandRenderContext<'_>,
) {
    let CommandRenderContext {
        theme,
        session,
        catalog,
        candidates,
        undo_description,
    } = render_context;
    let captured_marked_task_count = session.marked_task_ids().len();
    let marked_task_count = if matches!(
        session.surface,
        crate::tui::event::CommandSurfaceSnapshot::Detail { .. }
    ) {
        0
    } else {
        captured_marked_task_count
    };
    let has_primary_task = session.primary_task_id().is_some();
    let command_context = session.routing_domain().command_context();
    let match_count = candidates.len();
    let selected = highlighted.unwrap_or(0).min(match_count.saturating_sub(1));
    let layout =
        crate::tui::overlay::command_layout(frame.area().as_size(), match_count, highlighted);
    let offset = layout.visible.start;
    let visible_end = layout.visible.end;
    let command_name_width = command_name_width(
        candidates[offset..visible_end]
            .iter()
            .map(|candidate| candidate.input(catalog)),
    );
    let title = if marked_task_count == 0 {
        "Command".to_string()
    } else {
        format!("Command · {}", marked_task_label(marked_task_count))
    };
    let mut dialog = Dialog::new(theme, &title, 0, 0);
    if match_count > 0 {
        let position = highlighted.map_or_else(
            || format!("{match_count} commands"),
            |_| format!("{}/{match_count}", selected + 1),
        );
        dialog = dialog.right_title(Line::from(Span::styled(position, theme.muted())));
    }
    dialog.render_block_at(frame, layout.area);
    let content = layout.inner;
    let line_width =
        (content.width as usize).saturating_sub(usize::from(match_count > layout.visible.len()));

    let mut lines = vec![input_line(theme, ":", input, cursor)];
    for (row, candidate) in candidates
        .iter()
        .enumerate()
        .skip(offset)
        .take(layout.visible.len())
    {
        let Some(command) = catalog.command(candidate.index) else {
            lines.push(Line::default());
            continue;
        };
        let unavailable_reason = candidate.availability.reason();
        let marked_annotation = |count| {
            let noun = if count == 1 { "task" } else { "tasks" };
            format!("{count} {noun} · ")
        };
        let annotation = match command.custom_target() {
            Some(CustomTuiCommandTarget::Marked | CustomTuiCommandTarget::MarkedOrFocused)
                if captured_marked_task_count > 0 =>
            {
                Some(marked_annotation(captured_marked_task_count))
            }
            Some(CustomTuiCommandTarget::MarkedOrFocused) if has_primary_task => {
                Some("focused task · ".to_string())
            }
            Some(CustomTuiCommandTarget::Focused) if has_primary_task => {
                Some("focused task · ".to_string())
            }
            _ => match command.bulk_support() {
                BulkSupport::Batch if marked_task_count > 0 => {
                    Some(marked_annotation(marked_task_count))
                }
                BulkSupport::Focused if has_primary_task => Some("focused task · ".to_string()),
                _ => None,
            },
        };
        let name = candidate.input(catalog);
        let choice = candidate
            .choice
            .and_then(|index| command.built_in()?.choices.get(index));
        let description_override = choice.map(|choice| choice.description).or_else(|| {
            command
                .built_in()
                .is_some_and(|built_in| built_in.action == Action::Undo)
                .then_some(undo_description)
        });
        lines.push(command_palette_line(
            theme,
            command,
            command_context,
            command_name_width,
            line_width,
            CommandPaletteOptions {
                highlighted: highlighted == Some(row),
                annotation,
                unavailable_reason,
                description_override,
                name: &name,
            },
        ));
    }
    if match_count > 0 {
        lines.push(Line::from(Span::styled(
            "  ↑/↓ browse · Enter run · Tab complete",
            theme.muted(),
        )));
    }

    frame.render_widget(
        Paragraph::new(Text::from(lines)).style(Style::new().fg(theme.fg).bg(theme.bg_raised)),
        content,
    );
    render_command_scrollbar(frame, theme, &layout, match_count);
}

fn render_command_scrollbar(
    frame: &mut Frame,
    theme: &Theme,
    layout: &crate::tui::overlay::CommandLayout,
    match_count: usize,
) {
    let visible = layout.visible.len();
    if match_count <= visible || visible == 0 {
        return;
    }
    let position =
        super::scroll::scrollbar_thumb_position(layout.visible.start, match_count, visible);
    let scrollbar = crate::tui::ui::scroll::list_scrollbar(
        theme.accent,
        theme.scrollbar_track,
        theme.bg_raised,
    );
    let mut state = ScrollbarState::new(match_count)
        .position(position)
        .viewport_content_length(visible);
    frame.render_stateful_widget(scrollbar, layout.list, &mut state);
}

fn marked_task_label(count: usize) -> String {
    let noun = if count == 1 { "task" } else { "tasks" };
    format!("{count} marked {noun}")
}

#[derive(Clone, Copy)]
struct PrefixHintAvailability {
    copy_description: bool,
    copy_notes: bool,
    marked_task_count: usize,
    custom_command_marked_task_count: usize,
    has_primary_task: bool,
}

#[cfg(test)]
fn prefix_hint_lines(context: CommandContext, pending: &[String]) -> Vec<Line<'static>> {
    prefix_hint_lines_with_availability(context, pending, true, true, 0)
}

#[cfg(test)]
fn prefix_hint_lines_with_availability(
    context: CommandContext,
    pending: &[String],
    copy_description_available: bool,
    copy_notes_available: bool,
    marked_task_count: usize,
) -> Vec<Line<'static>> {
    prefix_hint_lines_for_catalog(
        &CommandCatalog::default(),
        context,
        pending,
        PrefixHintAvailability {
            copy_description: copy_description_available,
            copy_notes: copy_notes_available,
            marked_task_count,
            custom_command_marked_task_count: marked_task_count,
            has_primary_task: true,
        },
    )
}

#[cfg(test)]
fn prefix_hint_lines_for_catalog(
    catalog: &CommandCatalog,
    context: CommandContext,
    pending: &[String],
    availability: PrefixHintAvailability,
) -> Vec<Line<'static>> {
    let domain = match context {
        CommandContext::Normal => crate::tui::event::RoutingDomain::Normal,
        CommandContext::Detail => crate::tui::event::RoutingDomain::DetailParent,
    };
    prefix_hint_lines_for_catalog_in_domain(&Theme::dark(), catalog, domain, pending, availability)
}

fn prefix_hint_lines_for_catalog_in_domain(
    theme: &Theme,
    catalog: &CommandCatalog,
    domain: crate::tui::event::RoutingDomain,
    pending: &[String],
    availability: PrefixHintAvailability,
) -> Vec<Line<'static>> {
    let context = domain.command_context();
    let PrefixHintAvailability {
        copy_description: copy_description_available,
        copy_notes: copy_notes_available,
        marked_task_count,
        custom_command_marked_task_count,
        has_primary_task,
    } = availability;
    let matches = catalog.prefix_hints_in_domain(domain, pending);
    let command_name_width = command_name_width(matches.iter().map(|(command, _)| command.name()));
    matches
        .into_iter()
        .map(|(command, key_hint)| {
            let target_marked_task_count = if command.is_custom() {
                custom_command_marked_task_count
            } else {
                marked_task_count
            };
            let support = command.bulk_support();
            let built_in_action = command.built_in().map(|command| command.action);
            let copy_mark_limit = built_in_action
                .is_some_and(|action| action.copy_requires_single_task())
                && marked_task_count > 0
                && context == CommandContext::Normal;
            let unavailable = matches!(
                built_in_action,
                Some(crate::tui::event::Action::CopyTaskDescription)
            ) && !copy_description_available
                || matches!(
                    built_in_action,
                    Some(crate::tui::event::Action::CopyTaskNotes)
                ) && !copy_notes_available
                || copy_mark_limit
                || matches!(support, BulkSupport::SingleOnly(_)) && target_marked_task_count > 1
                || command
                    .unavailable_reason(has_primary_task, target_marked_task_count)
                    .is_some();
            let mut line = catalog_command_hint_line(
                theme,
                Span::styled(
                    format!(" {:<6} ", key_hint),
                    theme.muted().bg(theme.bg_panel),
                ),
                command,
                command_name_width,
            );
            if copy_mark_limit {
                line.spans.push(Span::styled(" · 1 task only", theme.dim()));
            } else if matches!(
                command.custom_target(),
                Some(CustomTuiCommandTarget::Marked | CustomTuiCommandTarget::MarkedOrFocused)
            ) && target_marked_task_count > 0
            {
                line.spans.push(Span::styled(
                    format!(" · {}", marked_task_label(target_marked_task_count)),
                    theme.muted(),
                ));
            } else if command.custom_target() == Some(CustomTuiCommandTarget::MarkedOrFocused)
                && has_primary_task
            {
                line.spans
                    .push(Span::styled(" · focused task", theme.muted()));
            } else {
                match support {
                    BulkSupport::SingleOnly(_) if target_marked_task_count > 1 => {
                        line.spans.push(Span::styled(" · 1 task only", theme.dim()))
                    }
                    BulkSupport::Batch if target_marked_task_count > 0 => {
                        line.spans.push(Span::styled(
                            format!(" · {}", marked_task_label(target_marked_task_count)),
                            theme.muted(),
                        ));
                    }
                    BulkSupport::Focused if target_marked_task_count > 0 => line
                        .spans
                        .push(Span::styled(" · focused task", theme.muted())),
                    BulkSupport::Batch
                    | BulkSupport::SingleOnly(_)
                    | BulkSupport::Focused
                    | BulkSupport::BulkControl
                    | BulkSupport::NotTaskScoped => {}
                }
            }
            if unavailable {
                for span in &mut line.spans {
                    span.style = span.style.patch(theme.dim());
                }
            }
            line
        })
        .collect()
}

pub(super) fn render_prefix_hints(frame: &mut Frame, theme: &Theme, view: &ViewState) {
    let lines = prefix_hint_lines_for_catalog_in_domain(
        theme,
        &view.command_catalog,
        view.routing_domain,
        &view.pending_shortcut,
        PrefixHintAvailability {
            copy_description: view.copy_description_available,
            copy_notes: view.copy_notes_available,
            marked_task_count: view.visible_marked_task_count,
            custom_command_marked_task_count: view.custom_command_marked_task_count,
            has_primary_task: view.has_primary_task,
        },
    );
    if lines.is_empty() {
        return;
    }
    let visible_rows = prefix_hint_visible_rows(frame.area().height, lines.len());
    let title = if view.pending_shortcut == ["e"] && view.visible_marked_task_count > 0 {
        let noun = if view.visible_marked_task_count == 1 {
            "task"
        } else {
            "tasks"
        };
        format!("Edit · {} marked {noun}", view.visible_marked_task_count)
    } else {
        format!("{} …", view.pending_shortcut.join(" "))
    };
    let content =
        Dialog::new(theme, &title, 72, visible_rows.saturating_add(2)).render_block(frame);
    render_scrollable_help_lines(frame, theme, content, lines, view.pending_shortcut_scroll);
}

pub(crate) fn prefix_hint_scroll_cap(
    theme: &Theme,
    catalog: &CommandCatalog,
    frame_height: u16,
    domain: crate::tui::event::RoutingDomain,
    pending: &[String],
) -> u16 {
    let line_count = prefix_hint_lines_for_catalog_in_domain(
        theme,
        catalog,
        domain,
        pending,
        PrefixHintAvailability {
            copy_description: true,
            copy_notes: true,
            marked_task_count: 0,
            custom_command_marked_task_count: 0,
            has_primary_task: true,
        },
    )
    .len();
    let visible_rows = prefix_hint_visible_rows(frame_height, line_count) as usize;
    line_count.saturating_sub(visible_rows) as u16
}

fn prefix_hint_visible_rows(frame_height: u16, line_count: usize) -> u16 {
    let available_rows = frame_height.saturating_sub(4).max(1);
    (line_count as u16).min(available_rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        CustomTuiCommandConfig, CustomTuiCommandExecution, CustomTuiCommandSuccess,
        CustomTuiCommandTarget,
    };
    use crate::tui::event::{COMMANDS, CommandContext, CommandQuery, key_label};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn normalized(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn display_row(buffer: &ratatui::buffer::Buffer, area: Rect, y: u16) -> String {
        use unicode_width::UnicodeWidthStr;
        let mut text = String::new();
        let mut x = area.x;
        while x < area.right() {
            let symbol = buffer[(x, y)].symbol();
            text.push_str(symbol);
            x += symbol.width().max(1) as u16;
        }
        text
    }

    fn assert_help_layout(layout: &HelpLayout) {
        let mut terminal = Terminal::new(TestBackend::new(
            layout.area.right() + 3,
            layout.area.bottom() + 2,
        ))
        .unwrap();
        let mut snapshots = Vec::new();
        for scroll in 0..=layout.cap() {
            let copy = layout.clone();
            terminal
                .draw(|frame| copy.render(frame, &Theme::dark(), "Shortcuts", scroll))
                .unwrap();
            snapshots.push(terminal.backend().buffer().clone());
        }
        for (area, lines) in &layout.columns {
            for (row, line) in lines.iter().enumerate() {
                assert!(
                    line.width() <= area.width as usize,
                    "{} > {}: {}",
                    line.width(),
                    area.width,
                    line
                );
                let scroll = row.min(layout.cap() as usize);
                let y = area.y + (row - scroll) as u16;
                let actual = display_row(&snapshots[scroll], *area, y);
                assert_eq!(actual.trim_end(), line.to_string().trim_end());
            }
        }
        assert_eq!(
            layout.cap() as usize,
            layout.rows().saturating_sub(layout.content.height as usize)
        );
    }

    #[test]
    fn help_wraps_complete_descriptions_and_reserves_scrollbar_space() {
        let undo = "undo a very long change on a task with 漢字 and literal `backticks`";
        for width in [70, 80, 100, 111, 112, 113, 120, 270] {
            let layout = help_layout(
                &Theme::dark(),
                &CommandCatalog::default(),
                Size::new(width, 24),
                undo,
            );
            let descriptions = layout
                .columns
                .iter()
                .flat_map(|(_, lines)| lines)
                .filter_map(|line| line.spans.get(1))
                .map(|span| span.content.as_ref())
                .collect::<Vec<_>>()
                .join(" ");
            for command in CommandContext::Normal
                .commands()
                .filter(|command| !command.default_keys(CommandContext::Normal).is_empty())
            {
                let expected = if command.action == Action::Undo {
                    undo
                } else {
                    command.description
                };
                assert!(
                    normalized(&descriptions).contains(&normalized(expected)),
                    "width {width}: {expected}"
                );
            }
            assert_help_layout(&layout);
            assert_eq!(
                help_scroll_cap(
                    &Theme::dark(),
                    &CommandCatalog::default(),
                    Size::new(width, 24),
                    undo
                ),
                layout.cap()
            );
        }
    }

    #[test]
    fn help_uses_one_column_when_narrow_and_balances_wrapped_sections_when_wide() {
        let narrow = help_layout(
            &Theme::dark(),
            &CommandCatalog::default(),
            Size::new(80, 24),
            DEFAULT_UNDO_DESCRIPTION,
        );
        assert_eq!(narrow.columns.len(), 1);
        let headings = narrow.columns[0]
            .1
            .iter()
            .filter(|line| line.spans.len() == 1 && !line.to_string().is_empty())
            .map(|line| line.to_string())
            .collect::<Vec<_>>();
        assert_eq!(headings, CommandContext::Normal.sections());
        let wide = help_layout(
            &Theme::dark(),
            &CommandCatalog::default(),
            Size::new(270, 30),
            DEFAULT_UNDO_DESCRIPTION,
        );
        assert_eq!(wide.columns.len(), 2);
        assert!(wide.columns[0].1.len().abs_diff(wide.columns[1].1.len()) <= 3);
        let columns = help_columns();
        let tail_right = ["Order", "Conflicts", "Config"]
            .into_iter()
            .filter(|section| columns[1].contains(section))
            .count();
        assert!(tail_right < 3);
    }

    #[test]
    fn help_continuations_align_and_preserve_unicode_and_long_tokens() {
        let description = "漢字 e\u{301} 😀 literal `code` abcdefghijklmnopqrstuvwxyz";
        let input = vec![Line::from(vec![
            Span::raw("u             "),
            Span::raw(description),
        ])];
        let lines = wrap_help_lines(input, 24);
        assert!(lines.len() > 1);
        assert_eq!(lines[0].spans[0].content, "u             ");
        assert!(
            lines[1..]
                .iter()
                .all(|line| line.spans[0].content == "              ")
        );
        assert!(lines.iter().all(|line| line.width() <= 24));
        let reconstructed = lines
            .iter()
            .map(|line| line.spans[1].content.as_ref())
            .collect::<String>();
        assert_eq!(
            reconstructed.split_whitespace().collect::<String>(),
            description.split_whitespace().collect::<String>()
        );
        for width in [0, 1, 10, 20] {
            let _ = help_layout(
                &Theme::dark(),
                &CommandCatalog::default(),
                Size::new(width, 5),
                description,
            );
            let _ = detail_help_layout(
                &Theme::dark(),
                &CommandCatalog::default(),
                Size::new(width, 5),
                None,
                description,
            );
        }
    }

    #[test]
    fn detail_help_wraps_every_focus_variant_and_live_undo_text() {
        let targets = [
            None,
            Some(DetailTargetId::Task {
                section: DetailSection::EpicChildren,
                task_id: crate::test_support::task_id("help-child"),
            }),
            Some(DetailTargetId::Note {
                note_id: "help-note".to_string(),
            }),
            Some(DetailTargetId::Attachment {
                attachment_id: "help-attachment".to_string(),
            }),
            Some(DetailTargetId::Expand {
                section: DetailSection::DependsOn,
            }),
        ];
        let undo =
            "undo a change with a long description that must wrap across several physical rows";
        for target in &targets {
            for width in [70, 80, 100, 270] {
                let layout = detail_help_layout(
                    &Theme::dark(),
                    &CommandCatalog::default(),
                    Size::new(width, 18),
                    target.as_ref(),
                    undo,
                );
                let actual = layout.columns[0]
                    .1
                    .iter()
                    .filter_map(|line| line.spans.get(1))
                    .map(|span| span.content.as_ref())
                    .collect::<Vec<_>>()
                    .join(" ");
                for line in detail_help_lines_for(
                    &Theme::dark(),
                    &CommandCatalog::default(),
                    target.as_ref(),
                    undo,
                ) {
                    if let Some(description) = line.spans.get(1) {
                        assert!(normalized(&actual).contains(&normalized(&description.content)));
                    }
                }
                assert_help_layout(&layout);
                assert_eq!(
                    detail_help_scroll_cap(
                        &Theme::dark(),
                        &CommandCatalog::default(),
                        Size::new(width, 18),
                        target.as_ref(),
                        undo
                    ),
                    layout.cap()
                );
            }
        }
        assert!(
            help_scroll_cap(
                &Theme::dark(),
                &CommandCatalog::default(),
                Size::new(80, 18),
                &"undo ".repeat(100)
            ) > help_scroll_cap(
                &Theme::dark(),
                &CommandCatalog::default(),
                Size::new(80, 18),
                DEFAULT_UNDO_DESCRIPTION
            )
        );
    }

    #[test]
    fn help_resize_clamps_shared_viewport_and_position_title() {
        let narrow = help_layout(
            &Theme::dark(),
            &CommandCatalog::default(),
            Size::new(70, 18),
            DEFAULT_UNDO_DESCRIPTION,
        );
        let wide = help_layout(
            &Theme::dark(),
            &CommandCatalog::default(),
            Size::new(270, 40),
            DEFAULT_UNDO_DESCRIPTION,
        );
        assert!(narrow.cap() > wide.cap());
        let cap = wide.cap();
        let mut terminal = Terminal::new(TestBackend::new(270, 40)).unwrap();
        terminal
            .draw(|frame| wide.render(frame, &Theme::dark(), "Shortcuts", narrow.cap()))
            .unwrap();
        assert!(buffer_text(terminal.backend()).contains(&format!(" {}/{0} ", cap + 1)));
        let layout = help_layout(
            &Theme::dark(),
            &CommandCatalog::default(),
            Size::new(270, 40),
            DEFAULT_UNDO_DESCRIPTION,
        );
        for (area, lines) in layout.columns {
            let expected = lines.last().unwrap().to_string();
            let row = area.y + (lines.len() - 1 - cap as usize) as u16;
            let actual = (area.x..area.right())
                .map(|x| terminal.backend().buffer()[(x, row)].symbol())
                .collect::<String>();
            assert_eq!(actual.trim_end(), expected.trim_end());
        }
    }

    fn custom_command_catalog() -> CommandCatalog {
        CommandCatalog::new(
            &Default::default(),
            vec![CustomTuiCommandConfig {
                name: "dispatch".to_string(),
                aliases: vec![],
                description: "Open the selected task in tmux".to_string(),
                program: "/bin/true".into(),
                cwd: None,
                env: Default::default(),
                timeout_seconds: None,
                args: vec![],
                keys: vec!["z d".to_string()],
                detail_keys: None,
                target: CustomTuiCommandTarget::Focused,
                execution: CustomTuiCommandExecution::Wait,
                on_success: CustomTuiCommandSuccess::Stay,
            }],
        )
    }

    fn buffer_text(backend: &TestBackend) -> String {
        backend
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    fn render_help_overlay(scroll: u16) -> String {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_help(
                    frame,
                    &Theme::dark(),
                    &CommandCatalog::default(),
                    scroll,
                    DEFAULT_UNDO_DESCRIPTION,
                )
            })
            .unwrap();
        buffer_text(terminal.backend())
    }

    fn buffer_row(buffer: &ratatui::buffer::Buffer, row: u16) -> String {
        (0..buffer.area.width)
            .map(|column| buffer[(column, row)].symbol())
            .collect()
    }

    fn dialog_corners(buffer: &ratatui::buffer::Buffer) -> Vec<(u16, u16, String)> {
        let mut corners = Vec::new();
        for row in 0..buffer.area.height {
            for column in 0..buffer.area.width {
                let symbol = buffer[(column, row)].symbol();
                if matches!(symbol, "╭" | "╮" | "╰" | "╯") {
                    corners.push((column, row, symbol.to_string()));
                }
            }
        }
        corners
    }

    fn render_help_buffer(scroll: u16) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_help(
                    frame,
                    &Theme::dark(),
                    &CommandCatalog::default(),
                    scroll,
                    DEFAULT_UNDO_DESCRIPTION,
                )
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn render_detail_help_buffer(scroll: u16) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_detail_help(
                    frame,
                    &Theme::dark(),
                    &CommandCatalog::default(),
                    scroll,
                    None,
                    DEFAULT_UNDO_DESCRIPTION,
                )
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn render_detail_help_overlay(scroll: u16) -> String {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_detail_help(
                    frame,
                    &Theme::dark(),
                    &CommandCatalog::default(),
                    scroll,
                    None,
                    DEFAULT_UNDO_DESCRIPTION,
                )
            })
            .unwrap();
        buffer_text(terminal.backend())
    }

    fn command_snapshot(
        marked: usize,
        has_primary_task: bool,
        context: CommandContext,
        recurrence_series_id: Option<aven_core::recurrence::RecurrenceSeriesId>,
    ) -> crate::tui::event::CommandSessionSnapshot {
        let workspace = crate::workspaces::Workspace::default();
        let primary = has_primary_task.then(|| crate::test_support::task_id("command-primary"));
        let marks = (0..marked)
            .map(|index| crate::test_support::task_id(&format!("command-mark-{index}")))
            .collect::<Vec<_>>();
        let surface = if context == CommandContext::Detail {
            let parent = primary.unwrap_or_else(|| crate::test_support::task_id("command-detail"));
            crate::tui::event::CommandSurfaceSnapshot::Detail {
                parent_task_id: parent.clone(),
                marked_task_ids: marks,
                focus: None,
                scroll: 0,
            }
        } else {
            crate::tui::event::CommandSurfaceSnapshot::List {
                primary_task_id: primary.clone(),
                marked_task_ids: marks.clone(),
                visible_task_ids: marks,
                focused_sidebar: None,
                is_empty: false,
                empty_preferred_action: None,
            }
        };
        crate::tui::event::CommandSessionSnapshot {
            workspace: crate::tui::event::CommandWorkspaceSnapshot {
                id: workspace.id,
                key: workspace.key,
                name: workspace.name,
            },
            surface,
            recurrence_series_id,
        }
    }

    fn render_command_overlay(input: &str, cursor: usize) -> String {
        render_command_overlay_with_marks(input, cursor, 0)
    }

    fn render_command_overlay_with_marks(input: &str, cursor: usize, marked: usize) -> String {
        let catalog = CommandCatalog::default();
        let session = command_snapshot(marked, true, CommandContext::Normal, None);
        let candidates = catalog.query(CommandQuery {
            input,
            snapshot: &session,
            unavailable: &[],
        });
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_command(
                    frame,
                    input,
                    cursor,
                    None,
                    CommandRenderContext {
                        theme: &Theme::dark(),
                        session: &session,
                        catalog: &catalog,
                        candidates: &candidates,
                        undo_description: DEFAULT_UNDO_DESCRIPTION,
                    },
                )
            })
            .unwrap();
        buffer_text(terminal.backend())
    }

    fn render_custom_command_overlay(
        target: CustomTuiCommandTarget,
        marked: usize,
        has_primary_task: bool,
        context: CommandContext,
    ) -> String {
        let mut command = custom_command_catalog().custom(0).unwrap().clone();
        command.target = target;
        let catalog = CommandCatalog::new(&Default::default(), vec![command]);
        let session = command_snapshot(marked, has_primary_task, context, None);
        let candidates = catalog.query(CommandQuery {
            input: "dispatch",
            snapshot: &session,
            unavailable: &[],
        });
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_command(
                    frame,
                    "dispatch",
                    "dispatch".len(),
                    None,
                    CommandRenderContext {
                        theme: &Theme::dark(),
                        session: &session,
                        catalog: &catalog,
                        candidates: &candidates,
                        undo_description: DEFAULT_UNDO_DESCRIPTION,
                    },
                )
            })
            .unwrap();
        buffer_text(terminal.backend())
    }

    fn render_command_buffer(
        input: &str,
        cursor: usize,
        cycle_input: Option<&str>,
        highlighted: Option<&str>,
    ) -> ratatui::buffer::Buffer {
        render_command_buffer_at_width(input, cursor, cycle_input, highlighted, 100)
    }

    fn render_command_buffer_at_width(
        input: &str,
        cursor: usize,
        cycle_input: Option<&str>,
        highlighted: Option<&str>,
        width: u16,
    ) -> ratatui::buffer::Buffer {
        let catalog = CommandCatalog::default();
        let session = command_snapshot(0, true, CommandContext::Normal, None);
        let candidates = catalog.query(CommandQuery {
            input: cycle_input.unwrap_or(input),
            snapshot: &session,
            unavailable: &[],
        });
        let highlighted = highlighted.and_then(|name| {
            candidates.iter().position(|candidate| {
                catalog
                    .command(candidate.index)
                    .is_some_and(|command| command.name() == name)
            })
        });
        let backend = TestBackend::new(width, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_command(
                    frame,
                    input,
                    cursor,
                    highlighted,
                    CommandRenderContext {
                        theme: &Theme::dark(),
                        session: &session,
                        catalog: &catalog,
                        candidates: &candidates,
                        undo_description: DEFAULT_UNDO_DESCRIPTION,
                    },
                )
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn buffer_text_from_rows(buffer: &ratatui::buffer::Buffer) -> String {
        (0..buffer.area.height)
            .map(|row| buffer_row(buffer, row))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn count_marker(rendered: &str, marker: &str) -> usize {
        rendered.matches(marker).count()
    }

    #[test]
    fn detail_prefix_hint_lines_align_command_descriptions() {
        let lines = prefix_hint_lines(CommandContext::Detail, &["t".to_string()]);
        let rendered = lines
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");

        let title = rendered
            .lines()
            .find(|line| line.contains(":edit-title"))
            .unwrap();
        let description = rendered
            .lines()
            .find(|line| line.contains(":edit-description"))
            .unwrap();
        assert_eq!(
            title
                .find("edit selected task title")
                .expect("title description"),
            description
                .find("edit selected task description")
                .expect("edit-description description")
        );
    }

    #[test]
    fn unavailable_description_and_note_copy_hints_are_dimmed() {
        let lines = prefix_hint_lines_with_availability(
            CommandContext::Normal,
            &["y".to_string()],
            false,
            false,
            0,
        );

        for command_name in [":copy-description", ":copy-notes"] {
            let line = lines
                .iter()
                .find(|line| line.to_string().contains(command_name))
                .unwrap();
            assert!(
                line.spans
                    .iter()
                    .all(|span| span.style.fg == Some(Theme::dark().fg_dim))
            );
        }

        let title = lines
            .iter()
            .find(|line| line.to_string().contains(":copy-title"))
            .unwrap();
        assert!(
            title
                .spans
                .iter()
                .any(|span| span.style.fg != Some(Theme::dark().fg_dim))
        );
    }

    #[test]
    fn available_description_and_note_copy_hints_keep_normal_styles() {
        let lines = prefix_hint_lines_with_availability(
            CommandContext::Detail,
            &["y".to_string()],
            true,
            true,
            0,
        );

        for command_name in [":copy-description", ":copy-notes"] {
            let line = lines
                .iter()
                .find(|line| line.to_string().contains(command_name))
                .unwrap();
            assert!(
                line.spans
                    .iter()
                    .any(|span| span.style.fg != Some(Theme::dark().fg_dim))
            );
        }
    }

    #[test]
    fn marked_copy_hints_keep_bulk_actions_and_dim_single_task_actions() {
        let lines = prefix_hint_lines_with_availability(
            CommandContext::Normal,
            &["y".to_string()],
            true,
            true,
            2,
        );

        for command_name in [
            ":copy-description",
            ":copy-text",
            ":copy-notes",
            ":copy-markdown",
        ] {
            let line = lines
                .iter()
                .find(|line| line.to_string().contains(command_name))
                .unwrap();
            assert!(line.to_string().contains("1 task only"));
            assert!(
                line.spans
                    .iter()
                    .all(|span| span.style.fg == Some(Theme::dark().fg_dim))
            );
        }

        for command_name in [":copy-ref", ":copy-id", ":copy-title"] {
            let line = lines
                .iter()
                .find(|line| line.to_string().contains(command_name))
                .unwrap();
            assert!(
                line.spans
                    .iter()
                    .any(|span| span.style.fg != Some(Theme::dark().fg_dim))
            );
        }
    }

    #[test]
    fn marked_edit_hints_show_scope_and_single_task_limits() {
        let rendered = prefix_hint_lines_with_availability(
            CommandContext::Normal,
            &["e".to_string()],
            true,
            true,
            3,
        )
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");

        for (command, scope) in [
            (":edit-title", "1 task only"),
            (":edit-project", "3 marked tasks"),
        ] {
            let row = rendered.lines().find(|row| row.contains(command)).unwrap();
            assert!(row.contains(scope), "{row}");
        }
    }

    #[test]
    fn prefix_hint_visible_rows_uses_available_terminal_height() {
        assert_eq!(prefix_hint_visible_rows(30, 20), 20);
        assert_eq!(prefix_hint_visible_rows(10, 20), 6);
        assert_eq!(prefix_hint_visible_rows(2, 20), 1);
    }

    #[test]
    fn command_rendered_rows_select_identical_catalog_candidates() {
        use crate::tui::overlay::{
            CommandState, OverlayMouseContext, OverlayMouseOutcome, OverlayState, command_layout,
            dispatch_overlay_mouse,
        };
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

        for (width, height) in [(72, 30), (120, 30), (40, 7)] {
            for input in ["", "stat", "theme ", "theme l", "no-such-command-xyz"] {
                let mut state = CommandState::test_with_input(input);
                state.highlighted = state.candidates.len().checked_sub(1);
                let size = ratatui::layout::Size::new(width, height);
                let layout = command_layout(size, state.candidates.len(), state.highlighted);
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal
                    .draw(|frame| {
                        render_command(
                            frame,
                            input,
                            input.len(),
                            state.highlighted,
                            CommandRenderContext {
                                theme: &Theme::dark(),
                                session: &state.session,
                                catalog: &state.catalog,
                                candidates: &state.candidates,
                                undo_description: DEFAULT_UNDO_DESCRIPTION,
                            },
                        )
                    })
                    .unwrap();
                for (offset, position) in layout.visible.clone().enumerate() {
                    let row = layout.list.y + offset as u16;
                    let candidate = &state.candidates[position];
                    let name = candidate.input(&state.catalog);
                    assert!(buffer_row(terminal.backend().buffer(), row).contains(&name));
                    let outcome = dispatch_overlay_mouse(
                        OverlayState::Command {
                            state: state.clone(),
                        },
                        MouseEvent {
                            kind: MouseEventKind::Down(MouseButton::Left),
                            column: layout.list.x,
                            row,
                            modifiers: KeyModifiers::NONE,
                        },
                        size,
                        OverlayMouseContext {
                            add_task_only: false,
                            help_scroll_cap: 0,
                        },
                    );
                    let OverlayMouseOutcome::Retained(OverlayState::Command { state: clicked }) =
                        outcome
                    else {
                        panic!("expected retained command panel");
                    };
                    assert_eq!(clicked.highlighted, Some(position));
                    assert_eq!(clicked.candidates[position], *candidate);
                    assert_eq!(clicked.session, state.session);
                }
                assert_eq!(
                    layout.candidate_at(layout.list.x, layout.area.bottom() - 1),
                    None
                );
                assert_eq!(layout.candidate_at(0, 0), None);
            }
        }
    }

    #[test]
    fn undo_description_is_shared_by_help_and_command_panel() {
        let description = "undo priority change";
        let help_backend = TestBackend::new(100, 30);
        let mut help_terminal = Terminal::new(help_backend).unwrap();
        help_terminal
            .draw(|frame| {
                render_help(
                    frame,
                    &Theme::dark(),
                    &CommandCatalog::default(),
                    0,
                    description,
                )
            })
            .unwrap();
        let help = buffer_text(help_terminal.backend());

        let catalog = CommandCatalog::default();
        let session = command_snapshot(0, true, CommandContext::Normal, None);
        let candidates = catalog.query(CommandQuery {
            input: "undo",
            snapshot: &session,
            unavailable: &[],
        });
        let command_backend = TestBackend::new(100, 30);
        let mut command_terminal = Terminal::new(command_backend).unwrap();
        command_terminal
            .draw(|frame| {
                render_command(
                    frame,
                    "undo",
                    4,
                    None,
                    CommandRenderContext {
                        theme: &Theme::dark(),
                        session: &session,
                        catalog: &catalog,
                        candidates: &candidates,
                        undo_description: description,
                    },
                )
            })
            .unwrap();
        let command = buffer_text(command_terminal.backend());

        assert!(help.contains(description));
        assert!(command.contains(description));
    }

    #[test]
    fn overlay_render_includes_command_title_and_input() {
        let rendered = render_command_overlay("ref", 3);
        assert!(rendered.contains("Command"));
        assert!(rendered.contains(":ref"));
    }

    #[test]
    fn bulk_command_overlay_shows_target_scope() {
        let rendered = render_command_overlay_with_marks("edit-project", 12, 3);

        assert!(rendered.contains("Command · 3 marked tasks"));
        assert!(rendered.contains("e j       :edit-project"));
        assert!(!rendered.contains("/t e j"));
        assert!(rendered.contains("3 tasks · edit selected task project"));
        assert!(!rendered.contains(" · 3 tasks"));
    }

    #[test]
    fn bulk_command_overlay_discloses_navigation_and_hidden_commands() {
        let rendered = render_command_overlay_with_marks("", 0, 3);

        assert!(rendered.contains("↑/↓ browse"));
        assert!(rendered.contains("Enter run"));
        assert!(rendered.contains("Tab complete"));
        assert!(rendered.contains("commands"));
        assert!(rendered.contains("│"));
    }

    #[test]
    fn bulk_command_overlay_identifies_focused_commands() {
        let rendered = render_command_overlay_with_marks("create-gist", 11, 3);

        assert!(rendered.contains("focused task"));
    }

    #[test]
    fn command_overlay_keeps_arrow_selection_visible() {
        let buffer = render_command_buffer("", 0, None, Some("search"));
        let rendered = buffer_text_from_rows(&buffer);

        assert!(rendered.contains(":search"));
        let catalog = CommandCatalog::default();
        let session = command_snapshot(0, true, CommandContext::Normal, None);
        let candidates = catalog.query(CommandQuery {
            input: "",
            snapshot: &session,
            unavailable: &[],
        });
        let position = candidates
            .iter()
            .position(|candidate| {
                catalog
                    .command(candidate.index)
                    .is_some_and(|command| command.name() == "search")
            })
            .unwrap()
            + 1;
        assert!(rendered.contains(&format!("{position}/{}", candidates.len())));
        assert!(rendered.contains(crate::tui::ui::scroll::LIST_SCROLLBAR_THUMB));
        assert!((0..buffer.area.height).any(|row| {
            buffer_row(&buffer, row).contains(":search")
                && (0..buffer.area.width).any(|column| {
                    buffer[(column, row)].style().bg == Some(Theme::dark().bg_selected)
                })
        }));
    }

    #[test]
    fn command_overlay_sizes_name_column_for_visible_commands() {
        let buffer = render_command_buffer("", 0, None, Some("conflict-manual-merge"));
        let rendered = buffer_text_from_rows(&buffer);

        assert!(
            rendered.contains(":conflict-manual-merge  focused task · resolve with manual value"),
            "{rendered}"
        );
        assert!(!rendered.contains("mergeresolve"));
    }

    #[test]
    fn command_overlay_shows_one_compact_shortcut() {
        let buffer = render_command_buffer("", 0, None, Some("return-to-change"));
        let rendered = buffer_text_from_rows(&buffer);

        assert!(rendered.contains("Tab       :focus"));
        assert!(!rendered.contains("Tab/S-Tab"));
    }

    #[test]
    fn command_overlay_uses_available_width_up_to_its_maximum() {
        use crate::tui::overlay::COMMAND_DIALOG_MAX_WIDTH;
        let buffer = render_command_buffer_at_width("", 0, None, None, 120);
        let corners = dialog_corners(&buffer);
        let left = corners.iter().map(|(column, _, _)| *column).min().unwrap();
        let right = corners.iter().map(|(column, _, _)| *column).max().unwrap();

        assert_eq!(right - left + 1, COMMAND_DIALOG_MAX_WIDTH);
    }

    #[test]
    fn command_overlay_truncates_descriptions_with_an_ellipsis() {
        let buffer = render_command_buffer_at_width("", 0, None, Some("task-child-remove"), 72);
        let rendered = buffer_text_from_rows(&buffer);

        let row = rendered
            .lines()
            .find(|row| row.contains(":task-child-remove"))
            .unwrap();
        assert!(row.contains('…'), "{row}");
    }

    #[test]
    fn command_overlay_highlights_cycled_command_row() {
        let buffer = render_command_buffer("status-todo", 11, Some(":stat"), Some("status-todo"));
        assert!((0..buffer.area.height).any(|row| {
            buffer_row(&buffer, row).contains(":status-todo")
                && (0..buffer.area.width).any(|column| {
                    let cell = &buffer[(column, row)];
                    cell.symbol() == " " && cell.style().bg == Some(Theme::dark().bg_selected)
                })
        }));
    }

    #[test]
    fn command_overlay_does_not_highlight_without_cycle() {
        let buffer = render_command_buffer("stat", 4, None, None);
        let row = (0..buffer.area.height)
            .find(|&row| buffer_row(&buffer, row).contains(":status-todo"))
            .expect("status-todo row");
        assert!(
            (0..buffer.area.width).all(|column| {
                buffer[(column, row)].style().bg != Some(Theme::dark().bg_selected)
            })
        );
    }

    #[test]
    fn help_overlays_use_matching_bounds() {
        assert_eq!(
            dialog_corners(&render_help_buffer(0)),
            dialog_corners(&render_detail_help_buffer(0))
        );
    }

    #[test]
    fn help_overlays_render_title_edge_lines() {
        for (buffer, title) in [
            (render_help_buffer(0), "Shortcuts"),
            (render_detail_help_buffer(0), "Task detail shortcuts"),
        ] {
            let title_row = (0..buffer.area.height)
                .map(|row| buffer_row(&buffer, row))
                .find(|row| row.contains(title))
                .unwrap();

            assert!(title_row.contains(&format!("╭─ {title} ")), "{title_row}");
            assert!(title_row.contains("─╮"), "{title_row}");
        }
    }

    fn focused_attachment_help(entries: &[(&str, &str)]) -> Vec<String> {
        let mut keys = crate::config::KeysConfig::default();
        for (key, command) in entries {
            keys.entries.push(crate::config::KeyEntry {
                key: key.to_string(),
                command: command.to_string(),
            });
        }
        let target = DetailTargetId::Attachment {
            attachment_id: "a".to_string(),
        };
        detail_help_lines_for(
            &Theme::dark(),
            &CommandCatalog::new(&keys, Vec::new()),
            Some(&target),
            DEFAULT_UNDO_DESCRIPTION,
        )
        .iter()
        .map(|line| line.to_string())
        .collect()
    }

    #[test]
    fn detail_help_shows_every_key_and_no_empty_section() {
        let help = focused_attachment_help(&[
            ("x", "attachment-save"),
            ("X", "attachment-save"),
            ("z", "attachment-open"),
        ]);
        let row = |text: &str| help.iter().find(|line| line.contains(text)).unwrap();
        assert!(row("save focused").contains("s/x/X"), "{help:?}");
        assert!(row("open focused").contains("Enter / o / z"), "{help:?}");

        let help = focused_attachment_help(&[
            ("o", "none"),
            ("Enter", "none"),
            ("s", "none"),
            ("D", "none"),
            ("Tab", "none"),
            ("Shift+Tab", "none"),
        ]);
        assert!(!help.iter().any(|line| line == "Attachment"), "{help:?}");
    }

    #[test]
    fn default_keys_leave_every_help_topic_as_written() {
        let catalog = CommandCatalog::default();
        for (domain, topics) in [
            (RoutingDomain::DetailParent, DETAIL_HELP_TOPICS),
            (RoutingDomain::DetailRelated, CHILD_DETAIL_HELP_TOPICS),
            (
                RoutingDomain::DetailAttachment,
                ATTACHMENT_DETAIL_HELP_TOPICS,
            ),
            (RoutingDomain::DetailPassive, NOTE_DETAIL_HELP_TOPICS),
            (RoutingDomain::DetailPassive, DISCLOSURE_DETAIL_HELP_TOPICS),
        ] {
            for topic in topics {
                assert_eq!(
                    catalog.hint(domain, topic.keys, topic.description),
                    Some((topic.keys.to_string(), topic.description.to_string()))
                );
            }
        }
    }

    #[test]
    fn shortcut_help_only_lists_commands_with_hotkeys_for_its_context() {
        for context in [CommandContext::Normal, CommandContext::Detail] {
            let lines = match context {
                CommandContext::Normal => help_column_lines(
                    &Theme::dark(),
                    &CommandCatalog::default(),
                    context.sections(),
                    DEFAULT_UNDO_DESCRIPTION,
                ),
                CommandContext::Detail => detail_help_lines(
                    &Theme::dark(),
                    &CommandCatalog::default(),
                    DEFAULT_UNDO_DESCRIPTION,
                ),
            };
            for command in context.commands() {
                let expected = if command.action == Action::Undo {
                    DEFAULT_UNDO_DESCRIPTION
                } else {
                    command.description
                };
                let listed = lines.iter().any(|line| {
                    line.spans
                        .get(1)
                        .is_some_and(|span| span.content == expected)
                });
                assert_eq!(
                    listed,
                    !command.default_keys(context).is_empty(),
                    "{} in {context:?}",
                    command.name
                );
            }
            assert!(
                lines
                    .iter()
                    .filter(|line| line.spans.len() == 2)
                    .all(|line| !line.spans[0].content.trim().is_empty())
            );
        }
    }

    #[test]
    fn commands_without_hotkeys_remain_in_command_palette() {
        for name in ["update", "changelog", "add-device"] {
            let rendered = render_command_overlay(name, name.len());
            assert!(rendered.contains(&format!(":{name}")), "{rendered}");
        }
    }

    #[test]
    fn detail_help_overlay_shows_detail_shortcuts() {
        let rendered = render_detail_help_overlay(0);
        assert!(rendered.contains("Task detail shortcuts"));
        assert!(rendered.contains("back one level"));
        assert!(rendered.contains("open focused relationship or attachment"));
        assert!(rendered.contains("close detail"));
        assert!(rendered.contains("focus relationships and attachments"));
        assert!(!rendered.contains("view updated"));
    }

    #[test]
    fn focused_child_help_only_lists_child_actions() {
        let target = DetailTargetId::Task {
            section: DetailSection::EpicChildren,
            task_id: crate::test_support::task_id("focused-child-help"),
        };
        let rendered = detail_help_lines_for(
            &Theme::dark(),
            &CommandCatalog::default(),
            Some(&target),
            DEFAULT_UNDO_DESCRIPTION,
        )
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");

        assert!(rendered.contains("open focused child"));
        assert!(rendered.contains("choose status / mark done / cancel"));
        assert!(rendered.contains("copy title / display ref / durable ID"));
        assert!(rendered.contains("unlink from epic after confirmation"));
        assert!(rendered.contains("delete task after confirmation"));
        assert!(!rendered.contains("edit selected task title"));
        assert!(!rendered.contains("add a child to the selected epic"));
        assert!(!rendered.contains("select previous or next task"));
    }

    #[test]
    fn focused_note_and_disclosure_help_exclude_task_mutations() {
        let note = DetailTargetId::Note {
            note_id: "note-help".to_string(),
        };
        let note_text = detail_help_lines_for(
            &Theme::dark(),
            &CommandCatalog::default(),
            Some(&note),
            DEFAULT_UNDO_DESCRIPTION,
        )
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
        assert!(note_text.contains("edit focused note"));
        assert!(!note_text.contains("set selected task status"));

        let disclosure = DetailTargetId::Expand {
            section: DetailSection::DependsOn,
        };
        let disclosure_text = detail_help_lines_for(
            &Theme::dark(),
            &CommandCatalog::default(),
            Some(&disclosure),
            DEFAULT_UNDO_DESCRIPTION,
        )
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
        assert!(disclosure_text.contains("expand relationship rows"));
        assert!(!disclosure_text.contains("set selected task status"));
    }

    #[test]
    fn detail_help_includes_fixed_overlay_rows_and_catalog_commands() {
        let rendered = detail_help_lines(
            &Theme::dark(),
            &CommandCatalog::default(),
            DEFAULT_UNDO_DESCRIPTION,
        )
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");

        assert!(rendered.contains("back one level"));
        assert!(rendered.contains("open focused relationship or attachment"));
        assert!(rendered.contains("close detail"));
        assert!(rendered.contains("set focused related task status / done"));
        assert!(rendered.contains("scroll one page"));
        assert!(rendered.contains("select previous or next task"));
        assert!(rendered.contains("copy selected task title"));
        assert!(rendered.contains("copy selected task description"));
        assert!(rendered.contains("copy selected task title and description"));
        assert!(rendered.contains("copy selected task notes"));

        for command in CommandContext::Detail
            .commands()
            .filter(|command| !command.default_keys(CommandContext::Detail).is_empty())
        {
            let keys = command
                .default_keys(CommandContext::Detail)
                .iter()
                .map(|key| key.label)
                .collect::<Vec<_>>()
                .join("/");
            assert!(
                rendered.lines().any(|row| {
                    row.trim_start().starts_with(&format!("{keys} "))
                        && row.contains(command.description)
                }),
                ":{} missing row with keys {keys} and description",
                command.name
            );
        }
    }

    #[test]
    fn detail_help_aligns_description_columns() {
        let key_widths = detail_help_lines(
            &Theme::dark(),
            &CommandCatalog::default(),
            DEFAULT_UNDO_DESCRIPTION,
        )
        .iter()
        .filter(|line| line.spans.len() > 1)
        .map(|line| line.spans[0].content.chars().count())
        .collect::<Vec<_>>();

        assert!(!key_widths.is_empty());
        assert!(key_widths.iter().all(|width| *width == key_widths[0]));
    }

    #[test]
    fn detail_help_scroll_cap_uses_detail_rows() {
        assert!(
            detail_help_scroll_cap(
                &Theme::dark(),
                &CommandCatalog::default(),
                (100, 10).into(),
                None,
                DEFAULT_UNDO_DESCRIPTION
            ) > 0
        );
    }

    #[test]
    fn help_overlays_draw_scrollbars_when_content_overflows() {
        let help = buffer_text_from_rows(&render_help_buffer(0));
        let detail = buffer_text_from_rows(&render_detail_help_buffer(0));

        for (rendered, title) in [(help, "Shortcuts"), (detail, "Task detail shortcuts")] {
            assert_eq!(count_marker(&rendered, "▲"), 1, "{title} scrollbar begin");
            assert_eq!(count_marker(&rendered, "▼"), 1, "{title} scrollbar end");
        }
    }

    fn scrollbar_thumb_rows(buffer: &ratatui::buffer::Buffer) -> Vec<u16> {
        let column = (0..buffer.area.width)
            .find(|&x| (0..buffer.area.height).any(|y| buffer[(x, y)].symbol() == "▲"))
            .expect("scrollbar begin");
        let rows = (0..buffer.area.height)
            .filter(|&y| buffer[(column, y)].symbol() == "█")
            .collect::<Vec<_>>();
        assert!(!rows.is_empty(), "scrollbar thumb missing");
        rows
    }

    #[test]
    fn help_overlay_scrollbar_moves_with_scroll_offset() {
        for render in [render_help_buffer, render_detail_help_buffer] {
            let top = scrollbar_thumb_rows(&render(0));
            let bottom = scrollbar_thumb_rows(&render(u16::MAX));
            assert!(bottom.first().unwrap() > top.first().unwrap());
            assert!(bottom.last().unwrap() > top.last().unwrap());
        }
    }

    #[test]
    fn help_overlay_omits_command_names() {
        let rendered = render_help_overlay(0);
        assert!(rendered.contains("quit the TUI"));
        assert!(!rendered.contains(":quit"));
    }

    #[test]
    fn help_overlay_shows_scroll_position() {
        let rendered = render_help_overlay(1);
        assert!(rendered.contains("2/"));
    }

    #[test]
    fn custom_command_palette_rows_right_align_origin_tag() {
        let catalog = custom_command_catalog();
        let session = command_snapshot(0, true, CommandContext::Normal, None);
        let candidate = catalog
            .query(CommandQuery {
                input: "dispatch",
                snapshot: &session,
                unavailable: &[],
            })
            .into_iter()
            .next()
            .unwrap();
        let command = catalog.command(candidate.index).unwrap();
        let line = command_palette_line(
            &Theme::dark(),
            command,
            CommandContext::Normal,
            20,
            80,
            CommandPaletteOptions {
                highlighted: false,
                annotation: None,
                unavailable_reason: None,
                description_override: None,
                name: command.name(),
            },
        );
        let name = line
            .spans
            .iter()
            .find(|span| span.content.starts_with(":dispatch"))
            .unwrap();
        let tag = line
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "custom")
            .unwrap();
        let rendered = line.to_string();

        assert!(rendered.contains(":dispatch"));
        assert!(rendered.contains("z d"));
        assert!(rendered.ends_with("custom  "));
        assert_eq!(name.style.fg, Some(Theme::dark().custom_command_name));
        assert_eq!(tag.style.fg, Some(Theme::dark().custom_command_tag));
        assert_eq!(unicode_width::UnicodeWidthStr::width(rendered.as_str()), 80);
    }

    #[test]
    fn custom_command_keybinding_uses_prefix_hint_pipeline() {
        let lines = prefix_hint_lines_for_catalog(
            &custom_command_catalog(),
            CommandContext::Normal,
            &["z".to_string()],
            PrefixHintAvailability {
                copy_description: true,
                copy_notes: true,
                marked_task_count: 0,
                custom_command_marked_task_count: 0,
                has_primary_task: true,
            },
        );
        let rendered = lines
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");

        assert!(rendered.contains(":dispatch"));
        assert!(rendered.contains(" custom "));
        assert!(rendered.contains(" d "));
    }

    #[test]
    fn custom_target_palette_annotations_match_availability_in_list_and_detail() {
        let mark_only = render_custom_command_overlay(
            CustomTuiCommandTarget::Marked,
            0,
            true,
            CommandContext::Normal,
        );
        assert!(mark_only.contains("disabled: requires one or more marked tasks"));

        let marked = render_custom_command_overlay(
            CustomTuiCommandTarget::Marked,
            2,
            true,
            CommandContext::Detail,
        );
        assert!(marked.contains("2 tasks"));
        assert!(!marked.contains("disabled:"));

        let fallback = render_custom_command_overlay(
            CustomTuiCommandTarget::MarkedOrFocused,
            0,
            true,
            CommandContext::Detail,
        );
        assert!(fallback.contains("focused task"));

        let preferred = render_custom_command_overlay(
            CustomTuiCommandTarget::MarkedOrFocused,
            1,
            true,
            CommandContext::Normal,
        );
        assert!(preferred.contains("1 task"));
        assert!(!preferred.contains("focused task"));
    }

    #[test]
    fn recurrence_palette_renders_disabled_reason() {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let unavailable = [crate::tui::overlay::CommandAvailabilityOverride {
            action: crate::tui::event::Action::PauseRecurrence,
            reason: "series is already paused",
        }];
        let catalog = CommandCatalog::default();
        let session = command_snapshot(
            0,
            true,
            CommandContext::Normal,
            Some(aven_core::recurrence::RecurrenceSeriesId::new()),
        );
        let unavailable_pairs = unavailable
            .iter()
            .map(|override_| (override_.action, override_.reason))
            .collect::<Vec<_>>();
        let candidates = catalog.query(CommandQuery {
            input: "recurrence-pause",
            snapshot: &session,
            unavailable: &unavailable_pairs,
        });
        terminal
            .draw(|frame| {
                render_command(
                    frame,
                    "recurrence-pause",
                    "recurrence-pause".len(),
                    None,
                    CommandRenderContext {
                        theme: &Theme::dark(),
                        session: &session,
                        catalog: &catalog,
                        candidates: &candidates,
                        undo_description: DEFAULT_UNDO_DESCRIPTION,
                    },
                )
            })
            .unwrap();
        let rendered = buffer_text(terminal.backend());

        assert!(rendered.contains("disabled"));
        assert!(rendered.contains("series is already paused"));
    }

    #[test]
    fn help_columns_cover_every_command_section() {
        let sections = help_columns()
            .iter()
            .flat_map(|column| column.iter().copied())
            .collect::<Vec<_>>();
        for command in COMMANDS {
            assert!(
                sections.contains(&command.section)
                    || CommandContext::Detail.sections().contains(&command.section),
                ":{} section {} is not rendered by help",
                command.name,
                command.section
            );
        }
    }

    fn assert_prefix_hints_cover_context(context: CommandContext) {
        let mut prefixes: Vec<Vec<String>> = Vec::new();

        for command in context.commands() {
            for key in command.default_keys(context) {
                for len in 1..key.codes.len() {
                    let prefix = key.codes[..len]
                        .iter()
                        .map(|code| key_label(*code))
                        .collect::<Vec<_>>();
                    if !prefixes.contains(&prefix) {
                        prefixes.push(prefix);
                    }
                }
            }
        }

        for prefix in prefixes {
            let rendered = prefix_hint_lines(context, &prefix)
                .iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
                .join("\n");

            for command in context.commands() {
                for key in command.default_keys(context) {
                    let labels = key
                        .codes
                        .iter()
                        .map(|code| key_label(*code))
                        .collect::<Vec<_>>();
                    if labels.len() > prefix.len() && labels.starts_with(&prefix) {
                        let remaining = labels[prefix.len()..].join(" ");
                        let name = format!(":{}", command.name);
                        let keys = format!(" {:<6} ", remaining);
                        assert!(
                            rendered.lines().any(|row| {
                                row.starts_with(&keys)
                                    && row.split_whitespace().any(|word| word == name)
                                    && row.contains(command.description)
                            }),
                            "{context:?} prefix {} missing row for {name} with keys {remaining} and description",
                            prefix.join(" "),
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn prefix_hint_lines_include_every_catalog_continuation() {
        assert_prefix_hints_cover_context(CommandContext::Normal);
        assert_prefix_hints_cover_context(CommandContext::Detail);
    }
}
