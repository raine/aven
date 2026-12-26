use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Padding, Paragraph};

use super::super::task_display::labels_display;
use super::super::timestamps::local_timestamp_display;
use crate::query::TaskListItem;
use crate::tui::event::RoutingDomain;
use crate::tui::text::truncate_width;
use crate::tui::theme::Theme;
use crate::tui::widgets::{priority_short_spans, status_chip};

use super::DetailCopyHit;
use super::document::{detail_body_area, detail_content_layout};
use super::relationships::{DetailEpicChild, epic_child_counts};
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DetailMetadataTarget {
    Project,
    Status,
    Priority,
    Labels,
    Availability,
    Due,
}

#[derive(Debug)]
struct DetailMetadataRows {
    availability: std::ops::Range<u16>,
    due: std::ops::Range<u16>,
    reference: u16,
    created: u16,
    updated: u16,
}
pub(super) fn render_detail_metadata(
    frame: &mut Frame,
    theme: &Theme,
    catalog: &crate::tui::event::CommandCatalog,
    item: &TaskListItem,
    epic_children: &[DetailEpicChild],
    area: Rect,
) {
    let block = Block::new()
        .borders(Borders::LEFT)
        .border_style(Style::new().fg(theme.border))
        .padding(Padding::horizontal(1))
        .style(Style::new().bg(theme.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    frame.render_widget(
        Paragraph::new(Text::from(detail_metadata_lines_with_children(
            theme,
            catalog,
            item,
            epic_children,
            inner.width as usize,
        )))
        .style(Style::new().fg(theme.fg).bg(theme.bg)),
        inner,
    );
}

pub(super) fn detail_metadata_lines_with_children(
    theme: &Theme,
    catalog: &crate::tui::event::CommandCatalog,
    item: &TaskListItem,
    epic_children: &[DetailEpicChild],
    width: usize,
) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::from(Span::styled(
            if item.task.is_epic {
                " EPIC "
            } else {
                " TASK "
            },
            theme.badge(theme.badge_bg).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        metadata_label(theme, "PROJECT"),
        Line::from(vec![
            Span::styled("● ", Style::new().fg(theme.project(&item.task.project_key))),
            Span::styled(
                item.task.project_key.clone(),
                Style::new().fg(theme.fg).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(""),
        metadata_label(theme, "STATUS"),
        status_chip(theme, item.task.status.as_str()),
        Line::from(""),
        metadata_label(theme, "PRIORITY"),
        Line::from(Vec::from(priority_short_spans(
            item.task.priority.as_str(),
            theme
                .priority(item.task.priority.as_str())
                .add_modifier(Modifier::BOLD),
        ))),
        Line::from(""),
        metadata_label(theme, "LABELS"),
        Line::from(labels_display(&item.labels, ", ")),
    ];
    let now_seconds = crate::queue::now_seconds();
    let availability = crate::tui::time::availability_summary_lines(
        item.task.available_at.as_deref().unwrap_or(""),
        item.queue.band == crate::queue::QueueBand::Available,
        now_seconds,
    );
    let availability_style = if availability.is_some() {
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)
    } else {
        theme.muted()
    };
    lines.extend([Line::from(""), metadata_label(theme, "AVAILABILITY")]);
    for value in availability
        .map(Vec::from)
        .unwrap_or_else(|| vec!["none".to_string()])
    {
        lines.push(Line::from(Span::styled(
            truncate_width(&value, width),
            availability_style,
        )));
    }
    let due =
        crate::tui::time::due_summary_lines(item.task.due_on.as_deref().unwrap_or(""), now_seconds);
    let due_color = if item.task.due_on.is_none() || !item.task.status.is_open() {
        theme.fg_muted
    } else {
        match crate::tui::time::due_state_at(item.task.due_on.as_deref().unwrap_or(""), now_seconds)
        {
            crate::due::DueState::Overdue(_) => theme.danger,
            crate::due::DueState::Today => theme.warning,
            crate::due::DueState::Future(_) => theme.accent,
            crate::due::DueState::None => theme.fg_muted,
        }
    };
    let due_style = Style::new().fg(due_color).add_modifier(Modifier::BOLD);
    lines.extend([Line::from(""), metadata_label(theme, "DUE")]);
    for value in due
        .map(Vec::from)
        .unwrap_or_else(|| vec!["none".to_string()])
    {
        lines.push(Line::from(Span::styled(
            truncate_width(&value, width),
            due_style,
        )));
    }
    lines.extend([
        Line::from(""),
        metadata_label(theme, "REF"),
        Line::from(Span::styled(
            item.display_ref.clone(),
            Style::new().fg(theme.fg).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        metadata_label(theme, "CREATED"),
        Line::from(Span::styled(
            local_timestamp_display(&item.task.created_at),
            theme.muted(),
        )),
        Line::from(""),
        metadata_label(theme, "UPDATED"),
        Line::from(Span::styled(
            local_timestamp_display(&item.task.updated_at),
            theme.muted(),
        )),
    ]);
    if let Some(recurrence) = item.recurrence.as_ref() {
        let outcome = recurrence
            .outcome
            .map(|value| value.as_str())
            .unwrap_or("open");
        lines.extend([
            Line::from(""),
            metadata_label(theme, "RECURRENCE"),
            Line::from(Span::styled(
                format!("↻ {}", recurrence.series_ref),
                Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
            )),
            Line::from(format!("schedule {}", recurrence.rule_label)),
            Line::from(format!("slot {}", recurrence.slot_on)),
            Line::from(format!("zone {}", recurrence.timezone)),
            Line::from(format!("lifecycle {}", recurrence.lifecycle.as_str())),
            Line::from(format!("outcome {outcome}")),
            Line::from(format!(
                "projection {}",
                recurrence.projection_state.as_str()
            )),
        ]);
        if let Some(key) = catalog.key_hint(RoutingDomain::DetailParent, "t r h") {
            lines.push(Line::from(Span::styled(
                format!("history {key}"),
                theme.muted(),
            )));
        }
    }
    if let Some(group) = item.recurrence_group.as_ref() {
        lines.extend([
            Line::from(""),
            metadata_label(theme, "SERIES HISTORY"),
            Line::from(format!("completed {}", group.counts.completed)),
            Line::from(format!("skipped {}", group.counts.skipped)),
            Line::from(format!("missed {}", group.counts.missed)),
        ]);
    }
    lines.extend(detail_epic_metadata_lines(theme, item, epic_children));
    if item.has_conflict {
        lines.extend([Line::from(""), metadata_label(theme, "CONFLICTS")]);
        let resolve = catalog.hint_text(
            RoutingDomain::DetailParent,
            &[("c a", "current"), ("c r", "incoming"), ("c m", "manual")],
        );
        if item.conflicts.is_empty() {
            let details = catalog.hint_text(RoutingDomain::DetailParent, &[("c s", "details")]);
            lines.push(Line::from(Span::styled(
                ["open", &details, &resolve]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · "),
                Style::new().fg(theme.warning).add_modifier(Modifier::BOLD),
            )));
        } else {
            for conflict in &item.conflicts {
                lines.push(Line::from(Span::styled(
                    conflict.field.clone(),
                    Style::new().fg(theme.warning).add_modifier(Modifier::BOLD),
                )));
                lines.push(Line::from(format!(
                    "current  {}",
                    crate::tui::time::conflict_value_display(
                        &conflict.field,
                        &conflict.local_value
                    )
                )));
                lines.push(Line::from(format!(
                    "incoming {}",
                    crate::tui::time::conflict_value_display(
                        &conflict.field,
                        &conflict.remote_value
                    )
                )));
                if !resolve.is_empty() {
                    lines.push(Line::from(Span::styled(resolve.clone(), theme.muted())));
                }
            }
        }
    }
    if item.task.deleted {
        lines.extend([
            Line::from(""),
            metadata_label(theme, "DELETED"),
            Line::from(Span::styled(
                "yes",
                Style::new().fg(theme.danger).add_modifier(Modifier::BOLD),
            )),
        ]);
    }
    lines
}

fn detail_epic_metadata_lines(
    theme: &Theme,
    item: &TaskListItem,
    children: &[DetailEpicChild],
) -> Vec<Line<'static>> {
    if !item.task.is_epic {
        return Vec::new();
    }

    let counts = epic_child_counts(children);
    let progress = item.epic_rollup.as_ref().map_or_else(
        || format!("open={} total={}", counts.open, counts.total),
        |rollup| {
            format!(
                "{} open · {} done · {} canceled",
                rollup.open, rollup.done, rollup.canceled
            )
        },
    );
    let mut lines = vec![
        Line::from(""),
        metadata_label(theme, "CHILDREN"),
        Line::from(Span::styled(progress, theme.dim())),
    ];
    if let Some(rollup) = item.epic_rollup.as_ref()
        && rollup.total > 0
    {
        lines.push(Line::from(Span::styled(
            format!(
                "{} overdue · {} blocked · {} ready",
                rollup.overdue, rollup.blocked, rollup.ready
            ),
            theme.dim(),
        )));
    }

    if children.is_empty() {
        return lines
            .into_iter()
            .chain(std::iter::once(Line::from(Span::styled(
                "none",
                theme.muted(),
            ))))
            .collect();
    }

    lines
}

pub(super) fn metadata_label(theme: &Theme, label: &'static str) -> Line<'static> {
    Line::from(Span::styled(
        label,
        theme.dim().add_modifier(Modifier::BOLD),
    ))
}

pub(crate) fn detail_copy_target_at(
    item: &TaskListItem,
    terminal_width: u16,
    terminal_height: u16,
    column: u16,
    row: u16,
) -> Option<DetailCopyHit> {
    let layout = detail_content_layout(Rect::new(0, 0, terminal_width, terminal_height));
    let header_ref_row = layout.content_area.y.saturating_add(2);
    if row == header_ref_row
        && column >= layout.content_area.x
        && column
            < layout
                .content_area
                .x
                .saturating_add(UnicodeWidthStr::width(item.display_ref.as_str()) as u16)
    {
        return Some(DetailCopyHit {
            value: item.display_ref.clone(),
        });
    }

    if layout.metadata_area.width == 0 {
        return None;
    }
    let body = detail_body_area(Rect::new(0, 0, terminal_width, terminal_height));
    let line = metadata_content_row(layout.metadata_area, body, column, row)?;
    let rows = detail_metadata_rows(item);
    let value = match line {
        value if value == rows.reference => item.display_ref.clone(),
        value if value == rows.created => local_timestamp_display(&item.task.created_at),
        value if value == rows.updated => local_timestamp_display(&item.task.updated_at),
        _ => return None,
    };
    let value_start = layout.metadata_area.x.saturating_add(2);
    let value_end = value_start.saturating_add(UnicodeWidthStr::width(value.as_str()) as u16);
    (column >= value_start && column < value_end).then_some(DetailCopyHit { value })
}

pub(crate) fn detail_metadata_target_at(
    item: &TaskListItem,
    terminal_width: u16,
    terminal_height: u16,
    column: u16,
    row: u16,
) -> Option<(DetailMetadataTarget, u16, u16)> {
    let layout = detail_content_layout(Rect::new(0, 0, terminal_width, terminal_height));
    if layout.metadata_area.width == 0 {
        return None;
    }
    let body = detail_body_area(Rect::new(0, 0, terminal_width, terminal_height));
    let line = metadata_content_row(layout.metadata_area, body, column, row)?;
    let rows = detail_metadata_rows(item);
    let target = match line {
        3 => DetailMetadataTarget::Project,
        6 => DetailMetadataTarget::Status,
        9 => DetailMetadataTarget::Priority,
        12 => DetailMetadataTarget::Labels,
        value if rows.availability.contains(&value) => DetailMetadataTarget::Availability,
        value if rows.due.contains(&value) => DetailMetadataTarget::Due,
        _ => return None,
    };
    Some((target, column, row))
}

fn detail_metadata_rows(item: &TaskListItem) -> DetailMetadataRows {
    let now_seconds = crate::queue::now_seconds();
    let availability_len = u16::from(
        crate::tui::time::availability_summary_lines(
            item.task.available_at.as_deref().unwrap_or(""),
            item.queue.band == crate::queue::QueueBand::Available,
            now_seconds,
        )
        .is_some(),
    ) + 1;
    let due_len = u16::from(
        crate::tui::time::due_summary_lines(item.task.due_on.as_deref().unwrap_or(""), now_seconds)
            .is_some(),
    ) + 1;
    let availability_start = 15;
    let due_start = availability_start + availability_len + 2;
    let reference = due_start + due_len + 2;

    DetailMetadataRows {
        availability: availability_start..availability_start + availability_len,
        due: due_start..due_start + due_len,
        reference,
        created: reference + 3,
        updated: reference + 6,
    }
}

pub(super) fn metadata_content_row(
    metadata_area: Rect,
    body: Rect,
    column: u16,
    row: u16,
) -> Option<u16> {
    if column <= metadata_area.x
        || column >= metadata_area.x.saturating_add(metadata_area.width)
        || row < body.y
        || row >= body.y.saturating_add(body.height)
    {
        return None;
    }
    Some(row.saturating_sub(body.y))
}
