use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState};
use unicode_width::UnicodeWidthStr;

use crate::tui::app::Focus;
use crate::tui::list_surface::ListSurface;
use crate::tui::store::{
    SidebarEntry, SidebarEntryTarget, TaskQuery, TaskScope, TaskScopeTarget, TuiStore,
};
use crate::tui::text::truncate_width;
use crate::tui::theme::Theme;

const QUEUE_MARKER: &str = "\u{f03a}";
const READY_MARKER: &str = "\u{f04b}";
const BLOCKED_MARKER: &str = "\u{f05e}";
const OVERDUE_MARKER: &str = "\u{f273}";
const COLUMNS_MARKER: &str = "\u{f0db}";
const INBOX_MARKER: &str = "\u{f01c}";
const TODO_MARKER: &str = "\u{f0ae}";
const ACTIVE_MARKER: &str = "\u{f111}";
const BACKLOG_MARKER: &str = "\u{f187}";
const DONE_MARKER: &str = "\u{f00c}";
const UPCOMING_MARKER: &str = "\u{f017}";
const CONFLICT_MARKER: &str = "\u{f071}";
const SEARCH_MARKER: &str = "\u{f002}";
const RECENT_MARKER: &str = "\u{f1da}";
const EPIC_MARKER: &str = "\u{f005}";
const RECURRING_MARKER: &str = "\u{f021}";
const OPEN_MARKER: &str = "\u{f07c}";
const WORKSPACE_MARKER: &str = "\u{f0e8}";
const PROJECT_MARKER: &str = "\u{f07b}";
const SIDEBAR_ICON_WIDTH: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SidebarClick {
    pub(crate) target: SidebarEntryTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SidebarLayout {
    pub(crate) sidebar: Rect,
    pub(crate) content: Rect,
    pub(crate) overlay: bool,
}

#[cfg(test)]
pub(crate) fn sidebar_layout(terminal: Rect, focus: Focus) -> Option<SidebarLayout> {
    sidebar_layout_for(terminal, focus, true)
}

#[cfg(test)]
pub(crate) fn sidebar_layout_for(
    terminal: Rect,
    focus: Focus,
    sidebar_visible: bool,
) -> Option<SidebarLayout> {
    sidebar_layout_for_body(
        terminal,
        crate::tui::ui::main_body_area(terminal, 0),
        focus,
        sidebar_visible,
    )
}

pub(crate) fn sidebar_layout_for_body(
    terminal: Rect,
    body: Rect,
    focus: Focus,
    sidebar_visible: bool,
) -> Option<SidebarLayout> {
    if !sidebar_visible || terminal.width < 70 || terminal.height < 18 {
        return None;
    }

    let overlay = body.width < 100;
    if overlay && focus != Focus::Sidebar {
        return None;
    }

    let sidebar = if overlay {
        sidebar_overlay_area(body)
    } else {
        Rect {
            x: body.x,
            y: body.y,
            width: body.width.min(26),
            height: body.height,
        }
    };

    Some(SidebarLayout {
        sidebar,
        content: sidebar_content_area(sidebar, overlay),
        overlay,
    })
}

pub(crate) fn sidebar_overlay_area(area: Rect) -> Rect {
    Rect {
        x: area.x + 2,
        y: area.y + 1,
        width: area.width.saturating_sub(4).min(34),
        height: area.height.saturating_sub(2).min(24),
    }
}

pub(crate) fn sidebar_content_area(sidebar: Rect, overlay: bool) -> Rect {
    if overlay {
        Rect {
            x: sidebar.x + 1,
            y: sidebar.y + 1,
            width: sidebar.width.saturating_sub(2),
            height: sidebar.height.saturating_sub(2),
        }
    } else {
        Rect {
            x: sidebar.x,
            y: sidebar.y,
            width: sidebar.width.saturating_sub(1),
            height: sidebar.height,
        }
    }
}

#[cfg(test)]
pub(crate) fn sidebar_click_at_for(
    entries: &[SidebarEntry],
    state: &ListState,
    focus: Focus,
    sidebar_visible: bool,
    terminal: Rect,
    column: u16,
    row: u16,
) -> Option<SidebarClick> {
    let layout = sidebar_layout_for(terminal, focus, sidebar_visible);
    sidebar_click_in_layout(entries, state, layout, column, row)
}

pub(crate) fn sidebar_click_in_layout(
    entries: &[SidebarEntry],
    state: &ListState,
    layout: Option<SidebarLayout>,
    column: u16,
    row: u16,
) -> Option<SidebarClick> {
    let layout = layout?;
    if column < layout.content.x
        || column >= layout.content.x.saturating_add(layout.content.width)
        || row < layout.content.y
        || row >= layout.content.y.saturating_add(layout.content.height)
    {
        return None;
    }

    let entry_index = usize::from(row - layout.content.y).saturating_add(state.offset());
    entries
        .get(entry_index)
        .and_then(|entry| entry.target.clone().map(|target| SidebarClick { target }))
}

pub(super) fn render_sidebar_overlay(
    frame: &mut Frame,
    theme: &Theme,
    store: &TuiStore,
    list: &mut ListSurface,
    focus: Focus,
    area: Rect,
) {
    let area = sidebar_overlay_area(area);
    frame.render_widget(Clear, area);
    render_sidebar(frame, theme, store, list, focus, area, true);
}

pub(super) fn render_sidebar(
    frame: &mut Frame,
    theme: &Theme,
    store: &TuiStore,
    list: &mut ListSurface,
    focus: Focus,
    area: Rect,
    overlay: bool,
) {
    list.sync_sidebar(&store.sidebar_entries);
    let content_width = area.width.saturating_sub(if overlay { 2 } else { 1 }) as usize;
    let items: Vec<ListItem> = list
        .sidebar_entries()
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            if entry.section {
                if entry.label.is_empty() || entry.label == "Smart Views" {
                    return ListItem::new(Line::from(""));
                }
                let collapsed = matches!(entry.target,
                    Some(SidebarEntryTarget::Section(section)) if list.section_collapsed(section));
                return ListItem::new(sidebar_section_line(
                    theme,
                    &entry.label,
                    collapsed,
                    content_width,
                ));
            }
            let marker = sidebar_icon(entry);
            let mut label = sidebar_label(entry);
            let workspace_current = matches!(&entry.target, Some(SidebarEntryTarget::Workspace(key)) if *key == store.active_workspace.key);
            let workspace_inactive = matches!(&entry.target, Some(SidebarEntryTarget::Workspace(_))) && !workspace_current;
            if workspace_current && store.view_state.scope != TaskScope::Workspace {
                let suffix = " · current";
                let available = content_width.saturating_sub(SIDEBAR_ICON_WIDTH + 2 + entry.count.to_string().width() + suffix.width());
                label = format!("{}{suffix}", truncate_width(&label, available));
            }
            let selected = index == list.selected_sidebar().unwrap_or(usize::MAX);
            let is_active_view = sidebar_entry_active(entry, store);
            let color = match &entry.target {
                Some(SidebarEntryTarget::Scope(TaskScopeTarget::Project(project))) => {
                    theme.project(project)
                }
                Some(SidebarEntryTarget::View(TaskQuery::Active)) => theme.fg_muted,
                Some(SidebarEntryTarget::View(TaskQuery::Todo)) => theme.fg_dim,
                Some(SidebarEntryTarget::View(TaskQuery::Epics)) => theme.attention,
                Some(SidebarEntryTarget::Workspace(_)) if workspace_inactive => theme.fg_dim,
                _ => theme.fg,
            };
            let label_style = if is_active_view {
                Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)
            } else if workspace_inactive {
                theme.dim()
            } else if selected {
                Style::new().fg(theme.fg).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(theme.fg)
            };
            let line = sidebar_entry_line(
                theme,
                entry,
                marker,
                &label,
                label_style,
                color,
                is_active_view,
                content_width,
            );
            ListItem::new(line)
        })
        .collect();

    let highlight_style = if focus == Focus::Sidebar {
        theme.highlight()
    } else {
        theme.selected_inactive()
    };
    let borders = if overlay {
        Borders::ALL
    } else {
        Borders::RIGHT
    };
    let sidebar = List::new(items)
        .block(
            Block::new()
                .borders(borders)
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(theme.border))
                .style(Style::new().bg(theme.bg)),
        )
        .highlight_style(highlight_style);
    frame.render_stateful_widget(sidebar, area, list.sidebar_state_mut());
}

fn sidebar_section_line(
    theme: &Theme,
    label: &str,
    collapsed: bool,
    width: usize,
) -> Line<'static> {
    let indicator = if collapsed { "▸" } else { "▾" };
    let text = if width < 3 {
        format!("{indicator} ").chars().take(width).collect()
    } else {
        let label = truncate_width(&label.to_uppercase(), width.saturating_sub(4));
        let spacer = " ".repeat(width - label.width() - 3);
        format!(" {label}{spacer}{indicator} ")
    };
    Line::from(text).style(theme.section_title())
}

fn sidebar_entry_active(entry: &SidebarEntry, store: &TuiStore) -> bool {
    match &entry.target {
        Some(SidebarEntryTarget::Workspace(key)) => {
            *key == store.active_workspace.key && store.view_state.scope == TaskScope::Workspace
        }
        Some(SidebarEntryTarget::View(view)) => *view == store.view_state.query,
        Some(SidebarEntryTarget::Scope(TaskScopeTarget::Workspace)) => {
            store.view_state.scope == TaskScope::Workspace
        }
        Some(SidebarEntryTarget::Scope(TaskScopeTarget::Project(project))) => {
            store.scope_project() == Some(project.as_str())
        }
        Some(SidebarEntryTarget::Section(_)) | None => false,
    }
}

fn sidebar_icon(entry: &SidebarEntry) -> &'static str {
    match entry.target {
        Some(SidebarEntryTarget::View(TaskQuery::Queue)) => QUEUE_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::Ready)) => READY_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::Blocked)) => BLOCKED_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::Overdue)) => OVERDUE_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::All)) => COLUMNS_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::Inbox)) => INBOX_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::Todo)) => TODO_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::Active)) => ACTIVE_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::Backlog)) => BACKLOG_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::Done)) => DONE_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::Upcoming)) => UPCOMING_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::Conflicts)) => CONFLICT_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::Search)) => SEARCH_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::RecentActions)) => RECENT_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::Epics)) => EPIC_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::Recurring)) => RECURRING_MARKER,
        Some(SidebarEntryTarget::View(TaskQuery::Open)) => OPEN_MARKER,
        Some(SidebarEntryTarget::Workspace(_))
        | Some(SidebarEntryTarget::Scope(TaskScopeTarget::Workspace)) => WORKSPACE_MARKER,
        Some(SidebarEntryTarget::Scope(TaskScopeTarget::Project(_))) => PROJECT_MARKER,
        Some(SidebarEntryTarget::Section(_)) | None => " ",
    }
}

fn sidebar_label(entry: &SidebarEntry) -> String {
    match entry.target {
        Some(SidebarEntryTarget::View(TaskQuery::Queue)) => "Queue".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::Ready)) => "Ready".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::Blocked)) => "Blocked".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::Overdue)) => "Overdue".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::All)) => "All".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::Inbox)) => "Inbox".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::Active)) => "All active".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::Backlog)) => "Backlog".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::Todo)) => "All todo".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::Done)) => "Done".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::Upcoming)) => "Upcoming".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::Conflicts)) => "Conflicts".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::Search)) => "Search".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::RecentActions)) => "Recent actions".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::Epics)) => "Epics".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::Recurring)) => "Recurring Tasks".to_string(),
        Some(SidebarEntryTarget::View(TaskQuery::Open)) => "Open".to_string(),
        Some(SidebarEntryTarget::Scope(TaskScopeTarget::Workspace)) => "Workspace".to_string(),
        Some(SidebarEntryTarget::Scope(TaskScopeTarget::Project(_))) => entry
            .label
            .split_once(' ')
            .map(|(_, name)| name)
            .unwrap_or(&entry.label)
            .trim_end_matches('*')
            .to_string(),
        Some(SidebarEntryTarget::Section(section)) => section.label().to_string(),
        Some(SidebarEntryTarget::Workspace(_)) | None => entry.label.clone(),
    }
}

fn sidebar_icon_cell(marker: &str) -> String {
    let marker_width = marker.width();
    let padding = SIDEBAR_ICON_WIDTH.saturating_sub(marker_width) + 1;
    format!("{marker}{}", " ".repeat(padding))
}

#[allow(clippy::too_many_arguments)]
fn sidebar_entry_line(
    theme: &Theme,
    entry: &SidebarEntry,
    marker: &str,
    label: &str,
    label_style: Style,
    marker_color: Color,
    active: bool,
    width: usize,
) -> Line<'static> {
    let marker_cell = sidebar_icon_cell(marker);
    let count = entry.count.to_string();
    let reserved_width = marker_cell.width() + count.width() + 1;
    let label_width = width.saturating_sub(reserved_width);
    let label = truncate_width(label, label_width);
    let used_width = marker_cell.width() + label.width() + count.width();
    let spacer_width = width.saturating_sub(used_width).max(1);
    let count_style = if active {
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)
    } else {
        theme.muted().add_modifier(Modifier::BOLD)
    };
    Line::from(vec![
        Span::styled(marker_cell, Style::new().fg(marker_color)),
        Span::styled(label, label_style),
        Span::raw(" ".repeat(spacer_width)),
        Span::styled(count, count_style),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEME: &Theme = &Theme::dark();

    #[test]
    fn sidebar_section_indicators_are_right_aligned_without_overflow() {
        for label in ["Views", "Workspaces", "Projects"] {
            for collapsed in [false, true] {
                for width in 0..=34 {
                    let line = sidebar_section_line(THEME, label, collapsed, width);
                    let text = line.to_string();
                    assert_eq!(line.width(), width);
                    assert_eq!(line.style.fg, Some(THEME.fg_dim));
                    assert_eq!(line.style.bg, Some(THEME.bg_raised));
                    assert!(line.style.add_modifier.contains(Modifier::BOLD));
                    if width > 0 {
                        let indicator_column = width.saturating_sub(2);
                        assert_eq!(
                            text.chars().nth(indicator_column),
                            Some(if collapsed { '▸' } else { '▾' })
                        );
                    }
                    if width >= label.len() + 4 {
                        assert!(text.starts_with(&format!(" {} ", label.to_uppercase())));
                    }
                }
            }
        }
    }

    #[test]
    fn sidebar_icon_cell_uses_fixed_display_width() {
        assert_eq!(sidebar_icon_cell("○").width(), 3);
        assert_eq!(sidebar_icon_cell(QUEUE_MARKER).width(), 3);
        assert_eq!(sidebar_icon_cell(EPIC_MARKER).width(), 3);
    }

    #[test]
    fn counted_workspace_and_epic_rows_use_shared_icons() {
        for (target, marker) in [
            (
                SidebarEntryTarget::Workspace("personal".into()),
                WORKSPACE_MARKER,
            ),
            (
                SidebarEntryTarget::Scope(TaskScopeTarget::Workspace),
                WORKSPACE_MARKER,
            ),
            (SidebarEntryTarget::View(TaskQuery::Epics), EPIC_MARKER),
        ] {
            let entry = SidebarEntry {
                label: "Example".into(),
                count: 123,
                section: false,
                target: Some(target),
            };
            assert_eq!(sidebar_icon(&entry), marker);
            let line = sidebar_entry_line(
                THEME,
                &entry,
                sidebar_icon(&entry),
                "Example",
                THEME.muted(),
                THEME.fg,
                false,
                25,
            );
            assert_eq!(line.width(), 25);
            assert!(
                line.to_string()
                    .starts_with(&format!("{}Example", sidebar_icon_cell(marker)))
            );
            assert!(line.to_string().ends_with("123"));
        }
    }

    #[test]
    fn sidebar_row_icons_are_distinct_nerd_font_glyphs() {
        let markers = [
            QUEUE_MARKER,
            READY_MARKER,
            BLOCKED_MARKER,
            OVERDUE_MARKER,
            COLUMNS_MARKER,
            INBOX_MARKER,
            TODO_MARKER,
            ACTIVE_MARKER,
            BACKLOG_MARKER,
            DONE_MARKER,
            UPCOMING_MARKER,
            CONFLICT_MARKER,
            SEARCH_MARKER,
            RECENT_MARKER,
            EPIC_MARKER,
            RECURRING_MARKER,
            OPEN_MARKER,
            WORKSPACE_MARKER,
            PROJECT_MARKER,
        ];
        let unique: std::collections::HashSet<_> = markers.into_iter().collect();
        assert_eq!(unique.len(), markers.len());
        for marker in markers {
            assert_eq!(marker.chars().count(), 1);
            assert!(('\u{e000}'..='\u{f8ff}').contains(&marker.chars().next().unwrap()));
            assert_eq!(sidebar_icon_cell(marker).width(), 3);
        }
    }

    #[test]
    fn sidebar_entry_line_truncates_label_and_preserves_count() {
        let entry = SidebarEntry {
            label: "APP very-long-project-name".to_string(),
            count: 12,
            section: false,
            target: Some(SidebarEntryTarget::Scope(TaskScopeTarget::Project(
                "very-long-project-name".to_string(),
            ))),
        };

        let rendered = sidebar_entry_line(
            THEME,
            &entry,
            "●",
            "very-long-project-name",
            Style::new().fg(THEME.fg),
            THEME.fg,
            false,
            14,
        )
        .to_string();

        assert!(rendered.contains("…"));
        assert!(rendered.ends_with("12"));
    }
}
