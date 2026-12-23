use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::query::TaskListItem;
use crate::queue::unix_seconds;
use crate::tui::text::truncate_width;
use crate::tui::theme::Theme;

/// Icon and short label for each priority.
///
/// Low, medium, and high share an ascending three-bar silhouette with one, two,
/// or three bars filled, so the level reads at a glance. Urgent uses a filled
/// exclamation box rather than a fourth bar. The bar and box glyphs are Nerd
/// Font Material Design icons and occupy one cell.
fn priority_parts(priority: &str) -> (&'static str, &'static str) {
    match priority {
        // md-alert_box
        "urgent" => ("\u{f0027}", "urgent"),
        // md-signal_cellular_3
        "high" => ("\u{f08be}", "high"),
        // md-signal_cellular_2
        "medium" => ("\u{f08bd}", "med"),
        // md-signal_cellular_1
        "low" => ("\u{f08bc}", "low"),
        _ => ("─", "none"),
    }
}

pub(crate) fn priority_icon(priority: &str) -> &'static str {
    priority_parts(priority).0
}

pub(crate) fn priority_short(priority: &str) -> String {
    let (icon, label) = priority_parts(priority);
    format!("{icon} {label}")
}

/// Style for a priority icon drawn in `style`.
///
/// Icons never render bold. Terminals often map bold to a separate face, such
/// as a Nerd Font Mono variant that shrinks icons to fit one cell, while the
/// regular face draws them at full size.
pub(crate) fn priority_icon_style(style: Style) -> Style {
    style.remove_modifier(Modifier::BOLD)
}

/// Icon and short label spans, with the label drawn in `style`.
pub(crate) fn priority_short_spans(priority: &str, style: Style) -> [Span<'static>; 2] {
    let (icon, label) = priority_parts(priority);
    [
        Span::styled(icon, priority_icon_style(style)),
        Span::styled(format!(" {label}"), style),
    ]
}

/// Icon and label for each status.
///
/// The icon is the compact rendering of the status and must stay distinct for
/// every status so an icon-only column remains unambiguous.
fn status_parts(status: &str) -> Option<(&'static str, &'static str)> {
    match status {
        "active" => Some(("●", "active")),
        "todo" => Some(("□", "todo")),
        "inbox" => Some(("▣", "inbox")),
        "backlog" => Some(("◌", "back")),
        "done" => Some(("✓", "done")),
        "canceled" => Some(("×", "cancel")),
        _ => None,
    }
}

pub(crate) fn status_chip(theme: &Theme, status: &str) -> Line<'static> {
    Line::from(status_span(theme, status))
}

/// Single-glyph status cell used by the compact status column.
///
/// The glyph is the same one the textual status cell starts with, so compact
/// and textual renderings stay recognizable as the same status.
pub(crate) fn status_icon_cell(theme: &Theme, status: &str) -> Line<'static> {
    Line::from(status_icon_span(theme, status))
}

pub(crate) fn status_icon_span(theme: &Theme, status: &str) -> Span<'static> {
    status_span_inner(theme, status, true)
}

pub(crate) fn status_span(theme: &Theme, status: &str) -> Span<'static> {
    status_span_inner(theme, status, false)
}

/// Text of `status_span`, for sizing without styling.
pub(crate) fn status_text(status: &str) -> String {
    status_label(status, false)
}

fn status_label(status: &str, icons_only: bool) -> String {
    match status_parts(status) {
        Some((icon, _)) if icons_only => icon.to_string(),
        Some((icon, text)) => format!("{icon} {text}"),
        None => status.to_string(),
    }
}

fn status_span_inner(theme: &Theme, status: &str, icons_only: bool) -> Span<'static> {
    let label = status_label(status, icons_only);
    Span::styled(label, theme.status(status).add_modifier(Modifier::BOLD))
}

pub(crate) fn age_style(theme: &Theme, created_at: &str, now_seconds: i64) -> Style {
    let days = unix_seconds(created_at)
        .map(|created| {
            now_seconds
                .saturating_sub(created)
                .max(0)
                .saturating_div(86_400)
        })
        .unwrap_or(0);
    let color = if days < 1 {
        theme.success
    } else if days < 4 {
        theme.fg_muted
    } else if days < 8 {
        theme.fg
    } else if days < 15 {
        theme.warning
    } else {
        theme.danger
    };
    Style::new().fg(color)
}

pub(crate) fn title_cell(theme: &Theme, item: &TaskListItem, max_width: usize) -> Line<'static> {
    let mut marker = String::new();
    if item.has_conflict {
        marker.push_str("⚡ ");
    }
    if item.recurrence.is_some() {
        marker.push_str("↻ ");
    }
    let content_width = max_width.saturating_sub(1);
    let title_style = if item.task.deleted {
        theme.muted().add_modifier(Modifier::CROSSED_OUT)
    } else {
        Style::new().fg(theme.fg)
    };
    let marker_width = marker.width();
    let title_width = content_width.saturating_sub(marker_width);
    let title_text = if let Some(group) = item.recurrence_group.as_ref() {
        format!(
            "{} · {} {} ✓{} ↷{} ×{}",
            item.task.title,
            group.series_ref,
            group.counts.latest_slot_on.as_deref().unwrap_or(""),
            group.counts.completed,
            group.counts.skipped,
            group.counts.missed
        )
    } else if let Some(recurrence) = item.recurrence.as_ref() {
        format!("{} · {}", item.task.title, recurrence.slot_on)
    } else {
        item.task.title.clone()
    };
    let title = truncate_width(&title_text, title_width);
    Line::from(vec![
        Span::styled(marker, Style::new().fg(theme.warning)),
        Span::styled(title, title_style),
    ])
}

pub(crate) fn label_cell(theme: &Theme, labels: &[String], max_width: usize) -> Line<'static> {
    let text = label_summary_text(labels, max_width);
    if text.is_empty() {
        return Line::from("");
    }
    let text_width = text.width();
    let trailing_gap = usize::from(text_width < max_width);
    let padding = max_width.saturating_sub(text_width + trailing_gap);
    let mut spans = vec![
        Span::raw(" ".repeat(padding)),
        Span::styled(text, theme.dim()),
    ];
    if trailing_gap > 0 {
        spans.push(Span::raw(" "));
    }
    Line::from(spans)
}

/// The most leading whole labels that fit `max_width` cells, then `+N` for the rest.
/// Empty when not even `+N` fits.
pub(crate) fn label_summary_text(labels: &[String], max_width: usize) -> String {
    (0..=labels.len())
        .rev()
        .map(|shown| {
            let text = labels[..shown].join(" ");
            match (shown, labels.len() - shown) {
                (_, 0) => text,
                (0, more) => format!("+{more}"),
                (_, more) => format!("{text} +{more}"),
            }
        })
        .find(|text| text.width() <= max_width)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::test_support::task_list_item;

    const THEME: &Theme = &Theme::dark();

    #[test]
    fn status_icons_cover_every_status_distinctly() {
        let mut icons = std::collections::BTreeSet::new();

        for status in crate::choices::STATUSES {
            let icon = status_icon_span(THEME, status).content.to_string();

            assert_eq!(icon.chars().count(), 1, "{status}");
            assert!(icons.insert(icon.clone()), "{status} reuses {icon}");
            assert!(
                status_span(THEME, status).content.starts_with(&icon),
                "{status} text does not start with {icon}"
            );
        }

        assert_eq!(icons.len(), crate::choices::STATUSES.len());
    }

    #[test]
    fn priority_icons_use_signal_bars_and_urgent_box() {
        assert_eq!(priority_icon("none"), "─");
        assert_eq!(priority_icon("low"), "\u{f08bc}");
        assert_eq!(priority_icon("medium"), "\u{f08bd}");
        assert_eq!(priority_icon("high"), "\u{f08be}");
        assert_eq!(priority_icon("urgent"), "\u{f0027}");

        let mut icons = std::collections::BTreeSet::new();
        for priority in crate::choices::PRIORITIES {
            let icon = priority_icon(priority);
            assert_eq!(icon.width(), 1, "{priority}");
            assert!(icons.insert(icon), "{priority} reuses {icon}");
            assert!(
                status_parts_icons().all(|status_icon| status_icon != icon),
                "{priority} reuses a status icon"
            );
            assert_eq!(
                priority_short(priority),
                format!(
                    "{icon} {}",
                    if *priority == "medium" {
                        "med"
                    } else {
                        priority
                    }
                )
            );
        }
    }

    #[test]
    fn priority_icons_stay_regular_weight_inside_bold_rows() {
        let bold = THEME.priority("high").add_modifier(Modifier::BOLD);
        let [icon, label] = priority_short_spans("high", bold);

        assert_eq!(icon.content, priority_icon("high"));
        assert_eq!(icon.style.fg, bold.fg);
        assert_eq!(label.content, " high");
        assert_eq!(label.style, bold);

        let selected_row = THEME.selected();
        assert!(selected_row.add_modifier.contains(Modifier::BOLD));
        let patched = selected_row.patch(icon.style);
        assert!(!patched.add_modifier.contains(Modifier::BOLD));
        assert!(
            selected_row
                .patch(label.style)
                .add_modifier
                .contains(Modifier::BOLD)
        );
    }

    fn status_parts_icons() -> impl Iterator<Item = &'static str> {
        crate::choices::STATUSES
            .iter()
            .filter_map(|status| status_parts(status).map(|(icon, _)| icon))
    }

    #[test]
    fn status_icon_cell_uses_status_style() {
        let cell = status_icon_cell(THEME, "done");

        assert_eq!(cell.to_string(), "✓");
        assert_eq!(cell.spans[0].style.fg, THEME.status("done").fg);
        assert!(cell.spans[0].style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn label_cell_right_aligns_summary_when_space_allows() {
        let mut item = task_list_item("Short title");
        item.labels = vec!["search".to_string(), "ux".to_string()];

        let rendered = label_cell(THEME, &item.labels, 11).to_string();

        assert_eq!(rendered, " search ux ");
        assert_eq!(rendered.chars().count(), 11);
    }

    #[test]
    fn label_cell_uses_dim_text() {
        let mut item = task_list_item("Short title");
        item.labels = vec!["search".to_string()];

        let line = label_cell(THEME, &item.labels, 6);
        let rendered = line.to_string();

        assert_eq!(rendered, "search");
        let label = line
            .spans
            .iter()
            .find(|span| span.content == "search")
            .unwrap();
        assert_eq!(label.style.fg, Some(THEME.fg_dim));
        assert_eq!(label.style.bg, None);
        assert!(!label.style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn label_cell_counts_labels_when_space_is_tight() {
        let mut item = task_list_item("Short title");
        item.labels = vec!["search".to_string()];

        let rendered = label_cell(THEME, &item.labels, 5).to_string();

        assert_eq!(rendered, "  +1 ");
        assert_eq!(label_cell(THEME, &item.labels, 1).to_string(), "");
    }

    #[test]
    fn label_cell_shows_whole_leading_labels_then_remaining_count() {
        let ascii = ["accessibility", "backend", "needs-review"];
        let wide = ["한글", "입력", "라벨"];
        for (labels, width, expected) in [
            (ascii, 34, "accessibility backend needs-review"),
            (ascii, 24, "accessibility backend +1"),
            (ascii, 15, "            +3 "),
            (["ab", "accessibility", "ux"], 8, "  ab +2 "),
            (wide, 14, "한글 입력 라벨"),
            (wide, 12, "한글 입력 +1"),
        ] {
            let labels = labels.map(str::to_string);
            let line = label_cell(THEME, &labels, width);

            assert_eq!(line.to_string(), expected, "width {width}");
            assert_eq!(line.width(), width);
        }
    }

    #[test]
    fn title_cell_truncates_title_when_labels_are_hidden() {
        let mut item = task_list_item("A very long task title");
        item.labels = vec!["search".to_string()];

        let rendered = title_cell(THEME, &item, 12).to_string();

        assert_eq!(rendered, "A very lon…");
    }

    #[test]
    fn title_cell_truncates_wide_titles_by_cells() {
        let item = task_list_item("한글입력");
        let line = title_cell(THEME, &item, 6);

        assert_eq!(line.to_string(), "한글…");
        assert!(line.width() <= 6);
    }

    #[test]
    fn label_cell_sizes_wide_labels_by_cells() {
        let labels = vec!["한글".to_string()];
        let line = label_cell(THEME, &labels, 4);

        assert_eq!(line.to_string(), "한글");
        assert_eq!(line.width(), 4);
    }
}
