use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use super::super::dialog::Dialog;
use super::super::input::{cursor_cell, input_line};
use super::super::task_display::labels_display;
use super::super::task_list::EPIC_MARKER;
use super::super::truncate::truncate_spans_width;
use crate::query::SearchMatchedField;
use crate::queue::{now_seconds, unix_seconds};
use crate::tui::overlay::{SearchKind, SearchResultItem};
use crate::tui::text::truncate_width;
use crate::tui::theme::Theme;
use crate::tui::widgets::{priority_icon, priority_icon_style, status_span};

const RESULT_ROWS: usize = 8;

#[derive(Clone, Copy)]
pub(in crate::tui::ui) struct SearchRenderStatus {
    pub(in crate::tui::ui) stale: bool,
    pub(in crate::tui::ui) no_matches_cached: bool,
}

pub(in crate::tui::ui) struct SearchRenderView<'a> {
    pub(in crate::tui::ui) input: &'a str,
    pub(in crate::tui::ui) cursor: usize,
    pub(in crate::tui::ui) results: &'a [SearchResultItem],
    pub(in crate::tui::ui) selected: usize,
    pub(in crate::tui::ui) total_matches: usize,
    pub(in crate::tui::ui) status: SearchRenderStatus,
    pub(in crate::tui::ui) intent: &'a SearchKind,
    pub(in crate::tui::ui) project: Option<&'a str>,
    pub(in crate::tui::ui) original_project: Option<&'a str>,
    pub(in crate::tui::ui) other_project_matches: Option<usize>,
}

pub(in crate::tui::ui) fn render_search(
    frame: &mut Frame,
    theme: &Theme,
    view: SearchRenderView<'_>,
) {
    let SearchRenderView {
        input,
        cursor,
        results,
        selected,
        total_matches,
        status,
        intent,
        project,
        original_project,
        other_project_matches,
    } = view;
    let width = frame.area().width.saturating_sub(8).clamp(72, 110);
    let result_rows = results.len().min(RESULT_ROWS) as u16;
    let height = if results.is_empty() {
        5
    } else {
        (result_rows * 2 + 6).min(frame.area().height.saturating_sub(2))
    };
    let title = intent.title();
    let chip_style = if project.is_some() {
        Style::new()
            .fg(theme.bg_raised)
            .bg(theme.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        theme.dim()
    };
    let chip = Span::styled(
        format!(
            " {} ",
            truncate_width(project.unwrap_or("all projects"), 32)
        ),
        chip_style,
    );
    let mut dialog = Dialog::new(theme, &title, width, height).title_chip(chip);
    if let Some(summary) = search_summary_line(
        theme,
        input,
        results.len(),
        total_matches,
        status.stale,
        status.no_matches_cached,
    ) {
        dialog = dialog.right_title(summary);
    }
    let area = dialog.render_block_at(frame, search_dialog_area(frame.area(), width, height));

    if results.is_empty() {
        let [input_area, input_spacer_area, hint_area] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);
        frame.render_widget(
            Paragraph::new(search_input_line(theme, input, cursor, intent)),
            input_area,
        );
        let message = if !status.stale
            && let (Some(project), Some(count)) = (project, other_project_matches)
        {
            format!("No matches in {project} · {count} in other projects (^S search all projects)")
        } else {
            String::new()
        };
        frame.render_widget(
            Paragraph::new(message).style(theme.dim()),
            input_spacer_area,
        );
        frame.render_widget(
            Paragraph::new(search_hint_line(
                theme,
                intent,
                None,
                project,
                original_project,
                area.width,
            )),
            hint_area,
        );
        return;
    }

    let [
        input_area,
        input_spacer_area,
        body_area,
        hint_spacer_area,
        hint_area,
    ] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    frame.render_widget(
        Paragraph::new(search_input_line(theme, input, cursor, intent)),
        input_area,
    );
    frame.render_widget(Paragraph::new(""), input_spacer_area);

    render_result_list(
        frame,
        theme,
        body_area,
        input,
        results,
        selected,
        status.stale,
    );

    frame.render_widget(Paragraph::new(""), hint_spacer_area);
    frame.render_widget(
        Paragraph::new(search_hint_line(
            theme,
            intent,
            results.get(selected),
            project,
            original_project,
            area.width,
        )),
        hint_area,
    );
}

fn search_summary_line(
    theme: &Theme,
    input: &str,
    shown: usize,
    total: usize,
    stale: bool,
    no_matches_cached: bool,
) -> Option<Line<'static>> {
    if input.trim().is_empty() || (stale && !no_matches_cached) {
        return None;
    }
    let label = if total == 0 {
        "0 matches".to_string()
    } else {
        format!("{} of {}", format_count(shown), format_count(total))
    };
    Some(Line::from(vec![
        Span::styled(" ", theme.dim()),
        Span::styled(label, theme.dim()),
    ]))
}

fn format_count(count: usize) -> String {
    let digits = count.to_string();
    let mut formatted = String::new();
    for (index, ch) in digits.chars().rev().enumerate() {
        if index > 0 && index % 3 == 0 {
            formatted.push(',');
        }
        formatted.push(ch);
    }
    formatted.chars().rev().collect()
}

fn search_dialog_area(frame: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(frame.width);
    let height = height.min(frame.height);
    let x = frame.x + frame.width.saturating_sub(width) / 2;
    let top_anchor = frame.height / 4;
    let y = frame
        .y
        .saturating_add(top_anchor)
        .min(frame.y + frame.height.saturating_sub(height));
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn search_input_line(
    theme: &Theme,
    input: &str,
    cursor: usize,
    intent: &SearchKind,
) -> Line<'static> {
    if input.is_empty() {
        let mut chars = intent.placeholder().chars();
        let first = chars.next().unwrap_or_default().to_string();
        return Line::from(vec![
            cursor_cell(theme, first),
            Span::styled(chars.collect::<String>(), theme.dim()),
        ]);
    }
    input_line(theme, "", input, cursor)
}

fn render_result_list(
    frame: &mut Frame,
    theme: &Theme,
    area: Rect,
    input: &str,
    results: &[SearchResultItem],
    selected: usize,
    stale: bool,
) {
    let ref_width = results
        .iter()
        .take(RESULT_ROWS)
        .map(|result| result.display_ref.width())
        .max()
        .unwrap_or(0)
        .max(10);
    let lines = results
        .iter()
        .enumerate()
        .take(RESULT_ROWS)
        .flat_map(|(index, result)| {
            [
                result_line(
                    theme,
                    result,
                    index == selected,
                    input,
                    ref_width,
                    area.width as usize,
                    stale,
                ),
                result_meta_line(theme, result, index == selected, area.width as usize, stale),
            ]
        })
        .collect::<Vec<_>>();
    frame.render_widget(
        Paragraph::new(Text::from(lines)).style(Style::new().fg(theme.fg).bg(theme.bg)),
        area,
    );
}

fn result_line(
    theme: &Theme,
    result: &SearchResultItem,
    selected: bool,
    input: &str,
    ref_width: usize,
    width: usize,
    stale: bool,
) -> Line<'static> {
    let style = row_style(theme, selected, stale);
    let marker = if selected { "▸" } else { " " };
    if result.create_new {
        let title_width = width.saturating_sub(2).max(8);
        let title = truncate_width(&result.title, title_width);
        let used_width = 2 + title.width();
        let mut spans = vec![Span::styled(format!("{marker} "), style)];
        spans.extend(title_spans(
            theme,
            &title,
            input,
            result.matched_field,
            style,
        ));
        spans.push(Span::styled(
            " ".repeat(width.saturating_sub(used_width)),
            style,
        ));
        return Line::from(spans).style(if theme.is_terminal() {
            style
        } else {
            Style::new()
        });
    }
    let epic_marker_width = usize::from(result.is_epic) * 2;
    let title_width = width
        .saturating_sub(ref_width + 4 + epic_marker_width)
        .max(8);
    let title = truncate_width(&result.title, title_width);
    let used_width = 2 + ref_width + 1 + title.width() + epic_marker_width;
    let mut spans = vec![Span::styled(format!("{marker} "), style)];
    spans.extend(result_ref_spans(theme, result, ref_width, style));
    spans.push(Span::styled(" ", style));
    spans.extend(title_spans(
        theme,
        &title,
        input,
        result.matched_field,
        style,
    ));
    if result.is_epic {
        spans.push(Span::styled(" ", style));
        spans.push(Span::styled(
            EPIC_MARKER,
            style.fg(theme.attention).remove_modifier(Modifier::BOLD),
        ));
    }
    spans.push(Span::styled(
        " ".repeat(width.saturating_sub(used_width)),
        style,
    ));
    Line::from(spans).style(if theme.is_terminal() {
        style
    } else {
        Style::new()
    })
}

fn result_ref_spans(
    theme: &Theme,
    result: &SearchResultItem,
    width: usize,
    style: Style,
) -> Vec<Span<'static>> {
    let display_ref = truncate_width(&result.display_ref, width);
    let bg = style.bg.unwrap_or(theme.bg);
    if let Some((project, suffix)) = display_ref.split_once('-') {
        let used_width = project.width() + 1 + suffix.width();
        return vec![
            Span::styled(
                project.to_string(),
                Style::new()
                    .fg(theme.project(&result.project_key))
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("-", theme.dim().bg(bg)),
            Span::styled(suffix.to_string(), style.patch(theme.muted())),
            Span::styled(" ".repeat(width.saturating_sub(used_width)), style),
        ];
    }
    vec![Span::styled(format!("{display_ref:<width$}"), style)]
}

fn title_spans(
    theme: &Theme,
    title: &str,
    input: &str,
    matched_field: SearchMatchedField,
    style: Style,
) -> Vec<Span<'static>> {
    if matched_field != SearchMatchedField::Title {
        return vec![Span::styled(title.to_string(), style)];
    }
    let Some(ranges) = title_match_ranges(title, input) else {
        return vec![Span::styled(title.to_string(), style)];
    };
    let mut spans = Vec::new();
    let mut cursor = 0;
    for range in ranges {
        if range.start > cursor {
            spans.push(Span::styled(title[cursor..range.start].to_string(), style));
        }
        spans.push(Span::styled(
            title[range.clone()].to_string(),
            style.fg(theme.accent).add_modifier(Modifier::BOLD),
        ));
        cursor = range.end;
    }
    if cursor < title.len() {
        spans.push(Span::styled(title[cursor..].to_string(), style));
    }
    spans
}

fn title_match_ranges(title: &str, input: &str) -> Option<Vec<std::ops::Range<usize>>> {
    let normalized_title = title.to_ascii_lowercase();
    let query = input.trim().to_ascii_lowercase();
    if query.is_empty() {
        return None;
    }
    if let Some(index) = normalized_title.find(&query) {
        return Some(std::iter::once(index..index + query.len()).collect());
    }
    let mut ranges = query
        .split_whitespace()
        .filter_map(|token| {
            normalized_title
                .find(token)
                .map(|index| index..index + token.len())
        })
        .collect::<Vec<_>>();
    if ranges.is_empty() {
        return None;
    }
    ranges.sort_by_key(|range| range.start);
    Some(merge_ranges(ranges))
}

fn merge_ranges(ranges: Vec<std::ops::Range<usize>>) -> Vec<std::ops::Range<usize>> {
    let mut merged = Vec::<std::ops::Range<usize>>::new();
    for range in ranges {
        if let Some(last) = merged.last_mut()
            && range.start <= last.end
        {
            last.end = last.end.max(range.end);
            continue;
        }
        merged.push(range);
    }
    merged
}

fn result_meta_line(
    theme: &Theme,
    result: &SearchResultItem,
    selected: bool,
    width: usize,
    stale: bool,
) -> Line<'static> {
    let bg = row_bg(theme, selected);
    let muted = if stale && !selected {
        theme.dim().bg(bg).add_modifier(Modifier::DIM)
    } else {
        theme.dim().bg(bg)
    };
    if result.create_new {
        return padded_meta_line("  Open task authoring", muted, width);
    }
    if let Some(reason) = &result.unavailable_reason {
        return padded_meta_line(&format!("  {reason}"), muted, width);
    }
    let labels = labels_display(&result.labels, ", ");
    let priority = result.priority.as_str();
    let priority_style = theme.priority(priority).bg(bg).add_modifier(Modifier::BOLD);
    let mut spans = vec![
        Span::styled("  ", muted),
        apply_bg(status_span(theme, &result.status), bg),
        Span::styled(" · ", muted),
        Span::styled(priority_icon(priority), priority_icon_style(priority_style)),
        Span::styled(format!(" {priority}"), priority_style),
        Span::styled(" · ", muted),
        Span::styled(labels, muted),
        Span::styled(format!(" · age={}", task_age(result)), muted),
        Span::styled(format!(" · match={}", result.matched_field.as_str()), muted),
    ];
    if result.deleted {
        spans.push(Span::styled(" deleted", muted));
    }
    let mut spans = truncate_spans_width(spans, width, muted);
    let used_width = spans_width(&spans);
    spans.push(Span::styled(
        " ".repeat(width.saturating_sub(used_width)),
        muted,
    ));
    Line::from(spans)
}

fn padded_meta_line(value: &str, style: Style, width: usize) -> Line<'static> {
    let value = truncate_width(value, width);
    let padding = width.saturating_sub(value.width());
    Line::from(vec![
        Span::styled(value, style),
        Span::styled(" ".repeat(padding), style),
    ])
}

fn apply_bg(mut span: Span<'static>, bg: Color) -> Span<'static> {
    span.style = span.style.bg(bg);
    span
}

fn spans_width(spans: &[Span<'static>]) -> usize {
    spans.iter().map(|span| span.content.as_ref().width()).sum()
}

fn row_style(theme: &Theme, selected: bool, stale: bool) -> Style {
    if selected {
        theme.selected()
    } else if stale {
        theme.dim().bg(theme.bg).add_modifier(Modifier::DIM)
    } else {
        Style::new().fg(theme.fg).bg(theme.bg)
    }
}

fn row_bg(theme: &Theme, selected: bool) -> Color {
    if selected {
        theme.selected().bg.unwrap_or(theme.bg)
    } else {
        theme.bg
    }
}

fn task_age(result: &SearchResultItem) -> String {
    unix_seconds(&result.created_at)
        .map(|created_at| compact_age(now_seconds().saturating_sub(created_at).max(0)))
        .unwrap_or_else(|| "?".to_string())
}

fn compact_age(age_seconds: i64) -> String {
    let minutes = age_seconds / 60;
    if minutes < 60 {
        return format!("{}m", minutes.max(0));
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours}h");
    }
    let days = hours / 24;
    if days < 14 {
        return format!("{days}d");
    }
    let weeks = days / 7;
    if weeks < 13 {
        return format!("{weeks}w");
    }
    format!("{}mo", days / 30)
}

fn search_hint_line(
    theme: &Theme,
    intent: &SearchKind,
    selected: Option<&SearchResultItem>,
    project: Option<&str>,
    original_project: Option<&str>,
    width: u16,
) -> Line<'static> {
    let compact = original_project.is_some() && width < 95;
    let enter_hint = if compact {
        "open"
    } else if selected.is_some_and(|result| result.create_new) {
        "create child"
    } else {
        intent.enter_hint()
    };
    let select_keys = match intent {
        SearchKind::Navigate if compact => "↑/↓",
        SearchKind::Navigate => "↑/↓ ^N/^P",
        SearchKind::AddDependency | SearchKind::AddRelated | SearchKind::AddEpicChild { .. } => {
            "↑/↓ ^N/^P Tab/Shift+Tab"
        }
    };
    let mut spans = vec![
        Span::styled(
            select_keys,
            Style::new().fg(theme.fg).add_modifier(Modifier::BOLD),
        ),
        Span::styled(" select", theme.dim()),
        Span::styled(
            "  Enter",
            Style::new().fg(theme.fg).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!(" {enter_hint}"), theme.dim()),
    ];
    if let Some(tab_hint) = intent.tab_hint() {
        let tab_hint = if compact { "results" } else { tab_hint };
        spans.extend([
            Span::styled(
                "  Tab",
                Style::new().fg(theme.fg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {tab_hint}"), theme.dim()),
        ]);
    }
    if let Some(original) = original_project {
        spans.push(Span::styled(
            "  ^S",
            Style::new().fg(theme.fg).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            if project.is_some() {
                " all projects".to_string()
            } else {
                format!(" only {original}")
            },
            theme.dim(),
        ));
    }
    spans.extend([
        Span::styled(
            "  Esc",
            Style::new().fg(theme.fg).add_modifier(Modifier::BOLD),
        ),
        Span::styled(" close", theme.dim()),
    ]);
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padded_meta_line_fills_cell_width() {
        let line = padded_meta_line("한글", Style::new(), 4);

        assert_eq!(line.width(), 4);
    }

    #[test]
    fn span_truncation_uses_cell_width() {
        let spans = truncate_spans_width(vec![Span::raw("한글")], 3, Style::default());

        assert_eq!(Line::from(spans.clone()).to_string(), "한…");
        assert_eq!(spans_width(&spans), 3);
    }
}

#[cfg(test)]
mod scope_hint_tests {
    use super::*;

    #[test]
    fn narrow_search_keeps_scope_and_close_controls_visible() {
        let line = search_hint_line(
            &Theme::dark(),
            &SearchKind::Navigate,
            None,
            Some("app"),
            Some("app"),
            69,
        );
        let text: String = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert!(text.width() <= 69, "{text}");
        assert!(text.contains("^S all projects"));
        assert!(text.contains("Esc close"));
    }
}
