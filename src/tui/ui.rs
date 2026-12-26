mod columns;
mod config_write_refusal;
mod detail;
mod dialog;
mod empty_state;
pub(crate) use self::empty_state::{
    column_board_empty_state, recent_actions_empty_state, recurrence_empty_state, task_empty_state,
};
mod footer;
mod header;

pub(crate) use self::header::{HeaderTarget, header_target_at};
use self::triage::render_triage;
mod inline_code;
mod input;
pub(super) use input::CARET_MARKER;
mod overlays;
mod recent_actions;
mod recurrence;
mod reminder_hint;
mod scroll;
mod shortcuts;
mod sidebar;
mod splash;
mod sync_status_model;
mod task_display;
mod task_list;
mod timestamps;
mod toast;
mod triage;
mod truncate;

#[cfg(test)]
pub(crate) use self::reminder_hint::REMINDER_HINT_HEADLINE;
use self::reminder_hint::render_reminder_hint;
pub(crate) use self::reminder_hint::{ReminderHintView, reminder_hint_height};
pub(crate) use self::sidebar::{SidebarLayout, sidebar_click_in_layout, sidebar_layout_for_body};
#[cfg(test)]
pub(crate) use self::sidebar::{sidebar_click_at_for, sidebar_layout, sidebar_layout_for};

use self::columns::{ColumnInteraction, render_columns};
pub(crate) use self::columns::{column_lane_at_position, column_lane_body_at_position};
use self::detail::{render_attachment_preview, render_detail_underlay};
pub(crate) use self::footer::bulk_footer_action_at;
use self::footer::{FooterMode, footer_bar};
use self::header::render_header;
pub(crate) use self::overlays::recurrence_history_entry_at;
use self::overlays::{
    SearchRenderStatus, SearchRenderView, render_confirm, render_database_stats,
    render_multiline_input, render_onboarding, render_onboarding_raised, render_pairing,
    render_picker, render_recurrence_history, render_search, render_sync_dialog,
    render_tag_combobox, render_text_input, render_text_panel, render_update,
};
use self::recent_actions::render_recent_actions;
use self::recurrence::{render_recurrence_detail, render_recurrence_series};
use self::shortcuts::{
    CommandRenderContext, render_command, render_detail_help, render_help, render_prefix_hints,
};
use self::sidebar::{render_sidebar, render_sidebar_overlay};
use self::task_list::render_tasks;
pub(crate) use self::task_list::{
    task_index_at_visual_row, task_visual_row, task_visual_row_count,
};
use self::toast::render_toast;

pub(crate) use self::detail::{
    DetailDocument, DetailInlineImageContext, DetailInlineImagePlacement, DetailMetadataTarget,
    DetailRenderContext, attachment_is_locally_openable, attachment_is_locally_previewable,
    detail_copy_target_at, detail_metadata_target_at, detail_scroll_cap_with_images,
    detail_selected_text, detail_target_is_actionable,
};
#[cfg(test)]
pub(crate) use self::detail::{
    detail_attachment_at_position, detail_attachment_scroll_target, detail_child_task_at_position,
    detail_scroll_cap, detail_section_scroll_target,
};
pub(crate) use self::overlays::{
    AddTaskLayout, SyncDialogHit, add_task_field_at, changelog_link_at, composer_help_scroll_cap,
    database_stats_scroll_cap, pairing_area, sync_dialog_hit, sync_dialog_scroll_cap,
    text_panel_scroll_cap, update_action_at, update_dialog_size, update_link_at,
    update_notes_scroll_cap,
};
pub(crate) use self::recent_actions::recent_action_at_position;
pub(crate) use self::recurrence::recurrence_series_at_position;
pub(crate) use self::shortcuts::{detail_help_scroll_cap, help_scroll_cap, prefix_hint_scroll_cap};
pub(crate) use self::splash::{render_dimmed_onboarding_splash, render_onboarding_splash};
pub(crate) use self::task_list::{task_at_position, task_status_at_position};

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::tui::app::{Focus, FooterChoiceMode, WidgetState};
use crate::tui::list_surface::ListSurface;
use crate::tui::overlay::{
    HeaderMenuKind, HeaderMenuView, MultilineInputKind, OrderMenuView, OverlayView, TextInputKind,
    TextInputView,
};
use crate::tui::store::{TaskOrder, TaskQuery, TuiStore};
use crate::tui::theme::Theme;
use crate::tui::toast::Toast;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewSurface {
    Main,
    AddTask,
}

#[derive(Clone)]
pub(crate) struct ViewState<'a> {
    pub(crate) focus: Focus,
    pub(crate) overlay: Option<OverlayView<'a>>,
    pub(crate) onboarding_intro: Option<crate::tui::app_onboarding::OnboardingIntroVisual>,
    pub(crate) detail_underlay: bool,
    pub(crate) detail_underlay_scroll: u16,
    pub(crate) detail_has_parent: bool,
    pub(crate) detail_focus: Option<crate::tui::app::DetailTargetId>,
    pub(crate) detail_hover: Option<crate::tui::app::DetailTargetId>,
    pub(crate) detail_expanded_sections: std::collections::BTreeSet<crate::tui::app::DetailSection>,
    pub(crate) removed_epic_child: Option<crate::tui::app::RemovedEpicChild>,
    pub(crate) detail_text_selection: Option<crate::tui::detail_selection::DetailTextSelection>,
    pub(crate) notification: Option<Toast>,
    pub(crate) pending_shortcut: Vec<String>,
    pub(crate) pending_shortcut_scroll: u16,
    pub(crate) copy_description_available: bool,
    pub(crate) copy_notes_available: bool,
    pub(crate) visible_marked_task_count: usize,
    pub(crate) custom_command_marked_task_count: usize,
    pub(crate) footer_choice_mode: Option<FooterChoiceMode>,
    pub(crate) sidebar_visible: bool,
    pub(crate) update_badge: Option<crate::tui::app_update::UpdateBadgeView>,
    pub(crate) reminder_hint: Option<ReminderHintView>,
    pub(crate) surface: ViewSurface,
    pub(crate) inline_images: Option<DetailInlineImageContext>,
    pub(crate) pending_attachments: Vec<crate::tui::attachment_controller::PendingAttachmentView>,
    pub(crate) command_catalog: std::sync::Arc<crate::tui::event::CommandCatalog>,
    pub(crate) triage: Option<&'a crate::tui::triage::TriageSession>,
    pub(crate) routing_domain: crate::tui::event::RoutingDomain,
    pub(crate) has_primary_task: bool,
    pub(crate) undo_description: String,
}

impl ViewState<'_> {
    fn footer_mode(&self, width: u16) -> FooterMode {
        match self.footer_choice_mode {
            Some(FooterChoiceMode::Status) => return FooterMode::StatusChoice,
            Some(FooterChoiceMode::Priority) => return FooterMode::PriorityChoice,
            None => {}
        }
        if matches!(self.overlay, Some(OverlayView::AttachmentPreview { .. })) {
            FooterMode::AttachmentPreview
        } else if self.detail_underlay
            || matches!(self.overlay, Some(OverlayView::DetailHelp { .. }))
        {
            if matches!(
                self.detail_focus,
                Some(crate::tui::app::DetailTargetId::Note { .. })
            ) {
                FooterMode::DetailNote
            } else if matches!(
                self.detail_focus,
                Some(crate::tui::app::DetailTargetId::Attachment { .. })
            ) {
                FooterMode::DetailAttachment
            } else if matches!(
                self.detail_focus,
                Some(crate::tui::app::DetailTargetId::Task {
                    section: crate::tui::app::DetailSection::EpicChildren,
                    ..
                })
            ) {
                FooterMode::DetailEpicChild
            } else if self.detail_focus.is_some() {
                FooterMode::DetailLinks
            } else if self
                .detail_text_selection
                .as_ref()
                .is_some_and(|selection| selection.terminal_width == width)
            {
                FooterMode::DetailSelection
            } else if self.detail_has_parent {
                FooterMode::DetailNested
            } else {
                FooterMode::Detail
            }
        } else {
            FooterMode::List
        }
    }
}

fn detail_underlay_scroll(view: &ViewState) -> u16 {
    if matches!(view.overlay, Some(OverlayView::DetailHelp { .. })) {
        0
    } else {
        view.detail_underlay_scroll
    }
}

pub(crate) const MIN_TUI_WIDTH: u16 = 70;
pub(crate) const MIN_TUI_HEIGHT: u16 = 18;

pub(crate) fn footer_area(terminal: Rect) -> Rect {
    Rect {
        x: terminal.x,
        y: terminal.y.saturating_add(terminal.height.saturating_sub(2)),
        width: terminal.width,
        height: terminal.height.min(2),
    }
}

pub(crate) fn main_body_area(terminal: Rect, bottom_banner_height: u16) -> Rect {
    Rect {
        x: terminal.x,
        y: terminal.y.saturating_add(2),
        width: terminal.width,
        height: terminal
            .height
            .saturating_sub(4)
            .saturating_sub(bottom_banner_height),
    }
}

pub(crate) fn render(
    frame: &mut Frame,
    theme: &Theme,
    store: &TuiStore,
    widgets: &mut WidgetState,
    list: &mut ListSurface,
    view: &ViewState,
) {
    render_surface(frame, theme, store, widgets, list, view);
    theme.finish_selection(frame.buffer_mut());
    widgets.text_cursor = self::input::finish_input_frame(frame.buffer_mut());
}

fn render_surface(
    frame: &mut Frame,
    theme: &Theme,
    store: &TuiStore,
    widgets: &mut WidgetState,
    list: &mut ListSurface,
    view: &ViewState,
) {
    widgets.inline_image_placements.clear();
    frame.render_widget(Block::new().style(Style::new().bg(theme.bg)), frame.area());

    if view.surface == ViewSurface::AddTask {
        render_add_task_surface(frame, theme, view);
        return;
    }

    if frame.area().width < MIN_TUI_WIDTH || frame.area().height < MIN_TUI_HEIGHT {
        if let Some(OverlayView::ConfigWriteRefusal {
            title,
            message,
            reason,
        }) = &view.overlay
        {
            config_write_refusal::render(frame, theme, title, message, reason);
            return;
        }
        if let Some(OverlayView::Metadata(state)) = &view.overlay {
            self::overlays::metadata::render(frame, theme, state);
            return;
        }
        frame.render_widget(
            Paragraph::new("terminal too small for aven tui")
                .alignment(Alignment::Center)
                .style(Style::new().fg(theme.fg).bg(theme.bg)),
            frame.area(),
        );
        return;
    }

    if matches!(
        view.overlay,
        Some(OverlayView::Onboarding {
            splash_underlay: true
        })
    ) {
        if let Some(intro) = view.onboarding_intro {
            render_onboarding_splash(frame, theme, intro);
            render_onboarding_raised(frame, theme, &view.command_catalog, intro.dialog_reveal);
        } else {
            render_dimmed_onboarding_splash(frame, theme);
            render_onboarding(frame, theme, &view.command_catalog);
        }
        return;
    }

    let inner = frame.area();

    let banner_height = reminder_hint_height(view.reminder_hint.as_ref(), inner.width);
    let [header, body, banner, _] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Fill(1),
        Constraint::Length(banner_height),
        Constraint::Length(2),
    ])
    .areas(inner);
    let footer = footer_area(inner);

    render_header(frame, theme, store, view.update_badge.as_ref(), header);
    let inline_title_editor = inline_title_editor(view, store);
    let inline_detail_title_editor = inline_detail_title_editor(view);
    if body.width < 100 {
        render_main_surface(
            frame,
            theme,
            &view.command_catalog,
            store,
            widgets,
            list,
            view.focus,
            body,
            inline_title_editor,
        );
        if let Some(layout) = sidebar_layout_for_body(inner, body, view.focus, view.sidebar_visible)
            && layout.overlay
        {
            render_sidebar_overlay(frame, theme, store, list, view.focus, body);
        }
    } else {
        if let Some(layout) = sidebar_layout_for_body(inner, body, view.focus, view.sidebar_visible)
        {
            let main = ratatui::layout::Rect {
                x: layout.sidebar.x.saturating_add(layout.sidebar.width),
                y: body.y,
                width: body.width.saturating_sub(layout.sidebar.width),
                height: body.height,
            };
            render_sidebar(
                frame,
                theme,
                store,
                list,
                view.focus,
                layout.sidebar,
                layout.overlay,
            );
            render_main_surface(
                frame,
                theme,
                &view.command_catalog,
                store,
                widgets,
                list,
                view.focus,
                main,
                inline_title_editor,
            );
        } else {
            render_main_surface(
                frame,
                theme,
                &view.command_catalog,
                store,
                widgets,
                list,
                view.focus,
                body,
                inline_title_editor,
            );
        }
    }
    if let Some(hint) = view.reminder_hint.as_ref() {
        render_reminder_hint(frame, theme, hint, banner);
    }

    let footer_mode = match view.footer_mode(footer.width) {
        FooterMode::List if store.view_state.is_columns() => FooterMode::Columns,
        FooterMode::Detail | FooterMode::DetailNested
            if store.view_state.query == TaskQuery::Recurring =>
        {
            match store
                .recurrence_detail
                .as_ref()
                .map(|detail| detail.series.state)
            {
                Some(aven_core::recurrence::RecurrenceSeriesState::Active) => {
                    FooterMode::RecurrenceDetailActive
                }
                Some(aven_core::recurrence::RecurrenceSeriesState::Paused) => {
                    FooterMode::RecurrenceDetailPaused
                }
                Some(aven_core::recurrence::RecurrenceSeriesState::Stopped) => {
                    FooterMode::RecurrenceDetailStopped
                }
                None => FooterMode::Detail,
            }
        }
        mode @ (FooterMode::Detail | FooterMode::DetailNested)
            if store
                .selected_task(list.selected_task())
                .is_some_and(|item| item.task.deleted) =>
        {
            if mode == FooterMode::DetailNested {
                FooterMode::DetailNestedDeleted
            } else {
                FooterMode::DetailDeleted
            }
        }
        mode => mode,
    };
    frame.render_widget(
        footer_bar(
            theme,
            &view.command_catalog,
            footer_mode,
            footer.width,
            view.visible_marked_task_count,
        ),
        footer,
    );

    if view.detail_underlay {
        if store.view_state.query == TaskQuery::Recurring {
            if let Some(detail) = store.recurrence_detail.as_ref() {
                render_recurrence_detail(
                    frame,
                    theme,
                    &view.command_catalog,
                    detail,
                    detail_underlay_scroll(view),
                );
            }
        } else {
            render_detail_underlay(
                frame,
                theme,
                &view.command_catalog,
                store,
                widgets,
                list.selected_task(),
                detail_underlay_scroll(view),
                inline_detail_title_editor,
                view.detail_focus.as_ref(),
                view.detail_hover.as_ref(),
                &view.detail_expanded_sections,
                view.detail_text_selection.as_ref(),
                view.inline_images.as_ref(),
                &view.pending_attachments,
                view.removed_epic_child.as_ref(),
            );
        }
    }
    if let Some(triage) = view.triage {
        let choice = view.footer_choice_mode.map(|mode| match mode {
            FooterChoiceMode::Status => FooterMode::StatusChoice,
            FooterChoiceMode::Priority => FooterMode::PriorityChoice,
        });
        let custom_commands = view.command_catalog.custom_shortcut_starts_with(
            crate::tui::event::CommandContext::Normal,
            &[crossterm::event::KeyCode::Char('z')],
        ) && matches!(
            view.command_catalog.resolve_shortcut_in_domain(
                crate::tui::event::RoutingDomain::Normal,
                &[crossterm::event::KeyCode::Char('z')],
            ),
            crate::tui::event::CatalogShortcutLookup::Prefix
        );
        render_triage(
            frame,
            theme,
            &view.command_catalog,
            store,
            triage,
            choice,
            custom_commands,
        );
    }
    if let Some(overlay) = &view.overlay {
        render_overlay(
            frame,
            theme,
            store,
            widgets,
            list,
            overlay,
            inline_title_editor.is_some() || inline_detail_title_editor.is_some(),
            view.detail_focus.as_ref(),
            view.detail_hover.as_ref(),
            &view.detail_expanded_sections,
            view.detail_text_selection.as_ref(),
            view.inline_images.as_ref(),
            &view.pending_attachments,
            view.removed_epic_child.as_ref(),
            &view.command_catalog,
            view.has_primary_task,
            &view.undo_description,
        );
    }
    if !view.pending_shortcut.is_empty() && !add_task_dialog_prefix_active(view) {
        render_prefix_hints(frame, theme, view);
    }
    if let Some(toast) = &view.notification {
        render_toast(frame, theme, toast, banner_height);
    }
}

pub(crate) fn main_list_page_rows(store: &TuiStore, area: ratatui::layout::Rect) -> usize {
    if matches!(
        store.view_state.query,
        TaskQuery::RecentActions | TaskQuery::Recurring
    ) {
        usize::from(area.height.saturating_sub(1).max(1))
    } else if store.view_state.is_columns() {
        columns::column_page_rows(area)
    } else {
        task_list::task_list_page_rows(area, !store.tasks.is_empty())
    }
}

#[allow(clippy::too_many_arguments)]
fn render_main_surface(
    frame: &mut Frame,
    theme: &Theme,
    catalog: &crate::tui::event::CommandCatalog,
    store: &TuiStore,
    _widgets: &mut WidgetState,
    list: &mut ListSurface,
    focus: Focus,
    area: ratatui::layout::Rect,
    inline_title_editor: Option<&TextInputView>,
) {
    if store.view_state.query == TaskQuery::RecentActions {
        render_recent_actions(frame, theme, catalog, store, list, focus, area);
    } else if store.view_state.query == TaskQuery::Recurring {
        render_recurrence_series(frame, theme, catalog, store, list, focus, area);
    } else if store.view_state.is_columns() {
        let marked_task_ids = list.marked_task_ids().clone();
        let column_drag = list.column_drag().cloned();
        render_columns(
            frame,
            theme,
            catalog,
            store,
            list.table_state_mut(),
            focus,
            area,
            inline_title_editor,
            ColumnInteraction {
                marked_task_ids: &marked_task_ids,
                drag: column_drag.as_ref(),
            },
        );
    } else {
        render_tasks(
            frame,
            theme,
            catalog,
            store,
            list,
            focus,
            area,
            inline_title_editor,
        );
    }
}

fn add_task_dialog_prefix_active(view: &ViewState) -> bool {
    matches!(
        &view.overlay,
        Some(OverlayView::AddTask(state))
            if state.status_prefix_active || state.priority_prefix_active
    )
}

fn render_add_task_surface(frame: &mut Frame, theme: &Theme, view: &ViewState) {
    if frame.area().width < 30 || frame.area().height < 8 {
        frame.render_widget(
            Paragraph::new("terminal too small for add task")
                .alignment(Alignment::Center)
                .style(Style::new().fg(theme.fg).bg(theme.bg)),
            frame.area(),
        );
        return;
    }

    if let Some(overlay) = &view.overlay {
        render_add_task_surface_overlay(frame, theme, view, overlay);
    }
    if !view.pending_shortcut.is_empty() && !add_task_dialog_prefix_active(view) {
        render_prefix_hints(frame, theme, view);
    }
    if let Some(toast) = &view.notification {
        render_toast(frame, theme, toast, 0);
    }
}

fn render_add_task_surface_overlay(
    frame: &mut Frame,
    theme: &Theme,
    view: &ViewState,
    overlay: &OverlayView,
) {
    match overlay {
        OverlayView::AddTask(state) => {
            self::overlays::render_add_task_full_frame(frame, theme, state)
        }
        OverlayView::MultilineInput(state)
            if matches!(
                state.kind,
                MultilineInputKind::AddTaskDescription | MultilineInputKind::AddTaskNatural
            ) =>
        {
            render_add_task_multiline_full_frame(frame, theme, state)
        }
        _ => {
            if overlay_dims_underlay(overlay, false) {
                dialog::dim_rendered_background(frame, theme);
            }
            render_overlay_content(
                frame,
                theme,
                overlay,
                false,
                &view.command_catalog,
                view.has_primary_task,
                &view.undo_description,
            );
        }
    }
}

fn render_add_task_multiline_full_frame(
    frame: &mut Frame,
    theme: &Theme,
    state: &crate::tui::overlay::MultilineInputView,
) {
    let placeholder = match state.kind {
        MultilineInputKind::AddTaskDescription => "Optional details, links, or handoff context...",
        MultilineInputKind::AddTaskNatural => "Describe the task in natural language...",
        _ => return,
    };
    let hint_line = match state.kind {
        MultilineInputKind::AddTaskDescription => {
            self::overlays::add_task_description_hint_line(theme)
        }
        MultilineInputKind::AddTaskNatural => self::overlays::add_task_natural_hint_line(theme),
        _ => return,
    };
    let content = dialog::Dialog::new(theme, &state.title, frame.area().width, frame.area().height)
        .render_block_at(frame, frame.area());
    let visible_rows = content.height.saturating_sub(2).max(1) as usize;
    let start = self::overlays::tail_viewport_start(state.row, visible_rows);
    let mut lines = Vec::new();
    for (row_index, line) in state
        .lines
        .iter()
        .enumerate()
        .skip(start)
        .take(visible_rows)
    {
        lines.push(self::overlays::add_task_free_text_input_line(
            theme,
            line,
            if row_index == state.row {
                Some(state.column)
            } else {
                None
            },
            line.is_empty() && state.lines.len() == 1,
            placeholder,
        ));
    }
    while lines.len() + 1 < content.height as usize {
        lines.push(Line::from(""));
    }
    lines.push(hint_line);
    frame.render_widget(
        Paragraph::new(Text::from(lines)).style(Style::new().fg(theme.fg).bg(theme.bg_raised)),
        content,
    );
}

fn edit_title_view<'a>(view: &'a ViewState<'a>) -> Option<&'a TextInputView> {
    match &view.overlay {
        Some(OverlayView::TextInput(state)) if state.kind == TextInputKind::EditTitle => {
            Some(state)
        }
        _ => None,
    }
}

fn inline_title_editor<'a>(view: &'a ViewState<'a>, store: &TuiStore) -> Option<&'a TextInputView> {
    if view.focus != Focus::Tasks || view.detail_underlay {
        return None;
    }
    if !store.view_state.is_columns()
        && !store
            .config()
            .tui
            .table
            .columns
            .contains(&crate::config::TableColumn::Title)
    {
        return None;
    }
    edit_title_view(view)
}

fn inline_detail_title_editor<'a>(view: &'a ViewState<'a>) -> Option<&'a TextInputView> {
    if !view.detail_underlay {
        return None;
    }
    edit_title_view(view)
}

fn render_header_menu(frame: &mut Frame, theme: &Theme, state: &HeaderMenuView<'_>) {
    use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

    let area = crate::tui::overlay::header_menu_area(
        state.kind,
        state.column,
        state.row,
        state.items,
        frame.area().width,
        frame.area().height,
    );
    frame.render_widget(Clear, area);
    let block = Block::new()
        .title(menu_title(theme, header_menu_title(state.kind)))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme.accent))
        .style(Style::new().bg(theme.bg_raised));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let prefix_width = if matches!(state.kind, HeaderMenuKind::Scope) {
        state
            .items
            .iter()
            .map(|item| {
                project_prefix_and_name(&item.label).map_or(0, |(prefix, _)| prefix.width())
            })
            .max()
            .unwrap_or(0)
    } else {
        0
    };
    let lines = state
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            header_menu_line(
                theme,
                state.kind,
                index == state.selected,
                &item.key,
                &item.label,
                prefix_width,
            )
        })
        .collect::<Vec<_>>();
    frame.render_widget(
        Paragraph::new(Text::from(lines)).style(Style::new().fg(theme.fg).bg(theme.bg_raised)),
        inner,
    );
}

fn render_order_menu(frame: &mut Frame, theme: &Theme, state: &OrderMenuView) {
    use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

    let menu_state = crate::tui::overlay::OrderMenuState {
        column: state.column,
        row: state.row,
        selected: state.selected,
    };
    let area = menu_state.area(frame.area().width, frame.area().height);
    frame.render_widget(Clear, area);
    let block = Block::new()
        .title(menu_title(theme, "order"))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme.accent))
        .style(Style::new().bg(theme.bg_raised));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let mut lines = Vec::new();
    for (order, key, label) in order_menu_items() {
        lines.push(order_menu_line(theme, order, key, label, state.selected));
    }
    lines.push(Line::from(vec![
        Span::styled(
            "Esc",
            Style::new().fg(theme.fg).add_modifier(Modifier::BOLD),
        ),
        Span::styled(" close", theme.dim()),
    ]));
    frame.render_widget(
        Paragraph::new(Text::from(lines)).style(Style::new().fg(theme.fg).bg(theme.bg_raised)),
        inner,
    );
}

fn menu_title(theme: &Theme, title: &'static str) -> Line<'static> {
    Line::from(vec![
        Span::styled("─ ", Style::new().fg(theme.accent)),
        Span::styled(
            title,
            Style::new().fg(theme.fg).add_modifier(Modifier::BOLD),
        ),
        Span::styled(" ", Style::new().fg(theme.accent)),
    ])
}

fn header_menu_title(kind: HeaderMenuKind) -> &'static str {
    match kind {
        HeaderMenuKind::Workspace => "workspace",
        HeaderMenuKind::Scope => "scope",
        HeaderMenuKind::View => "view",
    }
}

fn header_menu_line(
    theme: &Theme,
    kind: HeaderMenuKind,
    selected: bool,
    key: &str,
    label: &str,
    prefix_width: usize,
) -> Line<'static> {
    let row_style = if selected {
        theme.selected()
    } else {
        Style::new().fg(theme.fg).bg(theme.bg_panel)
    };
    let marker = if selected { "▸" } else { " " };
    let mut spans = vec![
        Span::styled(format!("{marker} "), row_style),
        Span::styled(format!("{key:<2}"), row_style.add_modifier(Modifier::BOLD)),
        Span::styled(" ", row_style),
    ];
    if matches!(kind, HeaderMenuKind::Scope)
        && let Some((prefix, name)) = project_prefix_and_name(label)
    {
        let padding = prefix_width.saturating_sub(prefix.width());
        spans.extend([
            Span::styled(
                format!("{prefix}{}", " ".repeat(padding)),
                row_style
                    .fg(theme.project(name))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" ", row_style),
            Span::styled(name.to_string(), row_style),
        ]);
    } else {
        spans.push(Span::styled(
            label.to_string(),
            header_menu_label_style(theme, kind, label, row_style, selected),
        ));
    }
    Line::from(spans)
}

fn header_menu_label_style(
    theme: &Theme,
    kind: HeaderMenuKind,
    label: &str,
    row_style: Style,
    selected: bool,
) -> Style {
    if matches!(kind, HeaderMenuKind::View) {
        let bg = row_style.bg.unwrap_or(theme.bg_panel);
        let style = match label {
            "queue" => Style::new().fg(theme.accent).bg(bg),
            "open" => Style::new().fg(theme.success).bg(bg),
            "conflicts" => Style::new().fg(theme.conflict).bg(bg),
            _ => row_style,
        };
        if selected {
            style.add_modifier(Modifier::BOLD)
        } else {
            style
        }
    } else {
        row_style
    }
}

fn project_prefix_and_name(label: &str) -> Option<(&str, &str)> {
    label
        .split_once(' ')
        .filter(|(prefix, name)| !prefix.is_empty() && !name.is_empty())
}

fn order_menu_line(
    theme: &Theme,
    order: TaskOrder,
    key: &'static str,
    label: &'static str,
    selected: TaskOrder,
) -> Line<'static> {
    let row_style = if order == selected {
        theme.selected()
    } else {
        Style::new().fg(theme.fg).bg(theme.bg_panel)
    };
    let marker = if order == selected { "▸" } else { " " };
    Line::from(vec![
        Span::styled(format!("{marker} "), row_style),
        Span::styled(format!("{key:<2}"), row_style.add_modifier(Modifier::BOLD)),
        Span::styled(" ", row_style),
        Span::styled(label, row_style),
    ])
}

fn order_menu_items() -> [(TaskOrder, &'static str, &'static str); 6] {
    [
        (TaskOrder::DueOn, "d", "due"),
        (TaskOrder::Created, "c", "created"),
        (TaskOrder::Updated, "u", "updated"),
        (TaskOrder::Priority, "p", "priority"),
        (TaskOrder::Project, "g", "project"),
        (TaskOrder::Title, "t", "title"),
    ]
}

fn overlay_dims_underlay(overlay: &OverlayView, inline_title_editor: bool) -> bool {
    match overlay {
        OverlayView::ConfigWriteRefusal { .. }
        | OverlayView::Onboarding { .. }
        | OverlayView::Help { .. }
        | OverlayView::DetailHelp { .. }
        | OverlayView::Search { .. }
        | OverlayView::Command { .. }
        | OverlayView::Metadata(_)
        | OverlayView::ProjectEdit(_)
        | OverlayView::AddTask(_)
        | OverlayView::MultilineInput(_)
        | OverlayView::Picker(_)
        | OverlayView::TagCombobox(_)
        | OverlayView::Confirm(_)
        | OverlayView::TextPanel(_)
        | OverlayView::Changelog { .. }
        | OverlayView::Pairing(_)
        | OverlayView::RecurrenceHistory(_)
        | OverlayView::Sync(_)
        | OverlayView::DatabaseStats { .. }
        | OverlayView::Update(_) => true,
        OverlayView::TextInput(state) => {
            !(inline_title_editor && state.kind == TextInputKind::EditTitle)
        }
        OverlayView::Detail { .. }
        | OverlayView::AttachmentPreview { .. }
        | OverlayView::HeaderMenu(_)
        | OverlayView::OrderMenu(_) => false,
    }
}

fn render_overlay_content(
    frame: &mut Frame,
    theme: &Theme,
    overlay: &OverlayView,
    inline_title_editor: bool,
    command_catalog: &crate::tui::event::CommandCatalog,
    _has_primary_task: bool,
    undo_description: &str,
) {
    match overlay {
        OverlayView::Onboarding { .. } => render_onboarding(frame, theme, command_catalog),
        OverlayView::Help { scroll } => {
            render_help(frame, theme, command_catalog, *scroll, undo_description)
        }
        OverlayView::DetailHelp { scroll } => render_detail_help(
            frame,
            theme,
            command_catalog,
            *scroll,
            None,
            undo_description,
        ),
        OverlayView::Search {
            input,
            cursor,
            results,
            selected,
            total_matches,
            stale,
            no_matches_cached,
            intent,
            project,
            original_project,
            other_project_matches,
        } => render_search(
            frame,
            theme,
            SearchRenderView {
                input,
                cursor: *cursor,
                results,
                selected: *selected,
                total_matches: *total_matches,
                status: SearchRenderStatus {
                    stale: *stale,
                    no_matches_cached: *no_matches_cached,
                },
                intent,
                project: project.as_deref(),
                original_project: original_project.as_deref(),
                other_project_matches: *other_project_matches,
            },
        ),
        OverlayView::Command {
            input,
            cursor,
            session,
            catalog,
            candidates,
            highlighted,
        } => render_command(
            frame,
            input,
            *cursor,
            *highlighted,
            CommandRenderContext {
                theme,
                session,
                catalog,
                candidates,
                undo_description,
            },
        ),
        OverlayView::Metadata(state) => self::overlays::metadata::render(frame, theme, state),
        OverlayView::AddTask(state) => self::overlays::render_add_task(frame, theme, state),
        OverlayView::TextInput(state)
            if state.kind == TextInputKind::EditTitle && inline_title_editor => {}
        OverlayView::ProjectEdit(state) => self::overlays::render_project_edit(frame, theme, state),
        OverlayView::TextInput(state) => render_text_input(frame, theme, state),
        OverlayView::MultilineInput(state) => render_multiline_input(frame, theme, state),
        OverlayView::Picker(state) => render_picker(frame, theme, state),
        OverlayView::TagCombobox(state) => render_tag_combobox(frame, theme, state),
        OverlayView::HeaderMenu(state) => render_header_menu(frame, theme, state),
        OverlayView::OrderMenu(state) => render_order_menu(frame, theme, state),
        OverlayView::Confirm(state) => render_confirm(frame, theme, state),
        OverlayView::ConfigWriteRefusal {
            title,
            message,
            reason,
        } => {
            config_write_refusal::render(frame, theme, title, message, reason);
        }
        OverlayView::TextPanel(state) => render_text_panel(frame, theme, state),
        OverlayView::Changelog { markdown, scroll } => {
            self::overlays::render_changelog(frame, theme, markdown, *scroll)
        }
        OverlayView::Pairing(presentation) => render_pairing(frame, theme, presentation),
        OverlayView::RecurrenceHistory(state) => render_recurrence_history(frame, theme, state),
        OverlayView::Sync(view) => render_sync_dialog(frame, theme, view),
        OverlayView::DatabaseStats { stats, scroll } => {
            render_database_stats(frame, theme, stats, *scroll)
        }
        OverlayView::Update(state) => render_update(frame, theme, state),
        OverlayView::Detail { .. } | OverlayView::AttachmentPreview { .. } => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn render_overlay(
    frame: &mut Frame,
    theme: &Theme,
    store: &TuiStore,
    widgets: &mut WidgetState,
    list: &mut ListSurface,
    overlay: &OverlayView,
    inline_title_editor: bool,
    focused_detail_target: Option<&crate::tui::app::DetailTargetId>,
    hovered_detail_target: Option<&crate::tui::app::DetailTargetId>,
    detail_expanded_sections: &std::collections::BTreeSet<crate::tui::app::DetailSection>,
    detail_text_selection: Option<&crate::tui::detail_selection::DetailTextSelection>,
    inline_images: Option<&DetailInlineImageContext>,
    pending_attachments: &[crate::tui::attachment_controller::PendingAttachmentView],
    removed_epic_child: Option<&crate::tui::app::RemovedEpicChild>,
    command_catalog: &crate::tui::event::CommandCatalog,
    has_primary_task: bool,
    undo_description: &str,
) {
    if let OverlayView::AttachmentPreview { attachment_id, .. } = overlay {
        if let Some(item) = store.selected_task(list.selected_task()) {
            render_attachment_preview(frame, theme, item, attachment_id, widgets, inline_images);
        }
        return;
    }
    if matches!(overlay, OverlayView::Detail { .. }) {
        let OverlayView::Detail { scroll } = overlay else {
            unreachable!();
        };
        render_detail_underlay(
            frame,
            theme,
            command_catalog,
            store,
            widgets,
            list.selected_task(),
            *scroll,
            None,
            focused_detail_target,
            hovered_detail_target,
            detail_expanded_sections,
            detail_text_selection,
            inline_images,
            pending_attachments,
            removed_epic_child,
        );
        return;
    }
    if overlay_dims_underlay(overlay, inline_title_editor) {
        dialog::dim_rendered_background(frame, theme);
    }
    if let OverlayView::DetailHelp { scroll } = overlay {
        render_detail_help(
            frame,
            theme,
            command_catalog,
            *scroll,
            focused_detail_target,
            undo_description,
        );
        return;
    }
    render_overlay_content(
        frame,
        theme,
        overlay,
        inline_title_editor,
        command_catalog,
        has_primary_task,
        undo_description,
    );
}
