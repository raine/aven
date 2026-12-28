use super::*;
use crate::query::SyncHistoryStats;
use crate::tui::authoring::{AddTaskStep, PendingTaskAttachmentSummary};
use crate::tui::config_overlay::DATABASE_STATS_TITLE;
use crate::tui::event::ComposerKeys;
use crate::tui::overlay::{
    AddTaskAttachmentsView, AddTaskMode, AddTaskView, ConfirmView, LineEdit, MultilineInputKind,
    MultilineInputMode, MultilineInputView, OverlayState, OverlayView, PairingOverlay,
    PickerIntent, PickerItem, PickerKind, PickerMode, PickerState, PickerView, ScheduleEditorField,
    ScheduleEditorMode, ScheduleEditorState, SearchKind, SearchResultItem, SyncDialogState,
    SyncDialogView, TagComboboxIntent, TagComboboxKind, TagComboboxView, TextInputKind,
    TextInputView, TextPanelView,
};
use crate::tui::store::{
    DatabaseStatsPriorityCounts, DatabaseStatsStatusCounts, SyncStatusCheck, TuiDatabaseStats,
    TuiSyncStatus,
};
use crate::tui::theme::Theme;
use crate::tui::widgets::priority_icon;
use ratatui::Frame;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Modifier;
use ratatui::text::Line;

fn buffer_text(backend: &TestBackend) -> String {
    backend
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

fn render_non_help_overlay_content(frame: &mut Frame, overlay: &OverlayView<'_>) {
    let theme = &Theme::dark();
    match overlay {
        OverlayView::Onboarding { .. } => {
            render_onboarding(frame, theme, &crate::tui::event::CommandCatalog::default())
        }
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
        OverlayView::Metadata(state) => super::metadata::render(frame, theme, state),
        OverlayView::AddTask(state) => render_add_task(frame, theme, state),
        OverlayView::ProjectEdit(state) => render_project_edit(frame, theme, state),
        OverlayView::TextInput(state) => render_text_input(frame, theme, state),
        OverlayView::MultilineInput(state) => render_multiline_input(frame, theme, state),
        OverlayView::Picker(state) => render_picker(frame, theme, state),
        OverlayView::TagCombobox(state) => render_tag_combobox(frame, theme, state),
        OverlayView::Confirm(state) => render_confirm(frame, theme, state),
        OverlayView::TextPanel(state) => render_text_panel(frame, theme, state),
        OverlayView::Changelog { markdown, scroll } => {
            render_changelog(frame, theme, markdown, *scroll)
        }
        OverlayView::Pairing(presentation) => render_pairing(frame, theme, presentation),
        OverlayView::Sync(view) => render_sync_dialog(frame, theme, view),
        OverlayView::DatabaseStats { stats, scroll } => {
            render_database_stats(frame, theme, stats, *scroll)
        }
        OverlayView::Update(state) => render_update(frame, theme, state),
        OverlayView::Detail { .. } => {}
        _ => unreachable!("test helper only renders non-help overlays"),
    }
}

fn render_overlay_view_at(overlay: OverlayView<'_>, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| render_non_help_overlay_content(frame, &overlay))
        .unwrap();
    buffer_text(terminal.backend())
}

fn render_overlay_view(overlay: OverlayView<'_>) -> String {
    render_overlay_view_at(overlay, 100, 30)
}

fn add_task_overlay(view: AddTaskView<'_>) -> OverlayView<'_> {
    OverlayView::AddTask(Box::new(view))
}

fn overlay_buffer(overlay: OverlayView<'_>) -> ratatui::buffer::Buffer {
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| render_non_help_overlay_content(frame, &overlay))
        .unwrap();
    terminal.backend().buffer().clone()
}

fn buffer_row(buffer: &ratatui::buffer::Buffer, row: u16) -> String {
    (0..buffer.area.width)
        .map(|column| buffer[(column, row)].symbol())
        .collect()
}

fn assert_overlay_uses_dialog_chrome(overlay: OverlayView<'_>, title: &str) {
    let buffer = overlay_buffer(overlay);
    let title_row = (0..buffer.area.height)
        .map(|row| buffer_row(&buffer, row))
        .find(|row| row.contains(title))
        .unwrap_or_else(|| panic!("missing overlay title {title:?}"));

    assert!(title_row.contains(&format!("╭─ {title} ")), "{title_row}");
    assert!(title_row.contains("─╮"), "{title_row}");
}

fn styled_key_contents(line: Line<'static>) -> Vec<String> {
    line.spans
        .iter()
        .filter(|span| span.style.fg == Some(Theme::dark().fg))
        .map(|span| span.content.to_string())
        .collect()
}

fn borrow_slice<T>(items: Vec<T>) -> &'static [T] {
    Box::leak(items.into_boxed_slice())
}

fn borrow_value<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

// -- Fixture helpers --

fn picker_item(label: &str, value: &str) -> PickerItem {
    PickerItem {
        label: label.to_string(),
        value: value.to_string(),
        selected: false,
    }
}

fn pending_attachment(
    filename: &str,
    byte_size: i64,
    dimensions: Option<(u32, u32)>,
) -> PendingTaskAttachmentSummary {
    PendingTaskAttachmentSummary {
        filename: filename.to_string(),
        byte_size,
        dimensions,
    }
}

fn add_task_view() -> AddTaskView<'static> {
    static COMPOSE_MODE: AddTaskMode = AddTaskMode::Compose;
    AddTaskView {
        title: String::new(),
        title_cursor: 0,
        description: borrow_slice(vec![String::new()]),
        description_row: 0,
        description_column: 0,
        focus: AddTaskStep::Title,
        project: "aven".to_string(),
        status: "inbox".to_string(),
        status_automatic: true,
        priority: "none".to_string(),
        labels: &[],
        is_epic: false,
        create_more: false,
        create_more_available: true,
        available_at: String::new(),
        available_at_cursor: 0,
        due_on: String::new(),
        due_on_cursor: 0,
        schedule_input: String::new(),
        schedule_input_cursor: 0,
        schedule_error: None,
        schedule_validation_requested: false,
        attachments: Box::new(AddTaskAttachmentsView {
            items: &[],
            selected: 0,
        }),
        recurrence_series_id: None,
        editing_template: false,
        repeat_rule: String::new(),
        repeat_rule_cursor: 0,
        repeat_at: String::new(),
        repeat_at_cursor: 0,
        repeat_due: "same-day".to_string(),
        time_zone: "UTC".to_string(),
        repeat_start_on: "2026-07-20".to_string(),
        repeat_start_on_cursor: 0,
        schedule_expanded: false,
        recurrence_preview: &[],
        recurrence_error: None,
        mode: &COMPOSE_MODE,
        title_error: false,
        status_prefix_active: false,
        priority_prefix_active: false,
        composer_keys: borrow_value(ComposerKeys::default()),
    }
}

fn schedule_editor(mode: ScheduleEditorMode) -> ScheduleEditorState {
    ScheduleEditorState {
        mode,
        focus: ScheduleEditorField::Mode,
        available_at: LineEdit::blank(),
        due_on: LineEdit::blank(),
        repeat_rule: LineEdit::new("every Friday".to_string()),
        repeat_at: LineEdit::new("09:00".to_string()),
        repeat_due: "same-day".to_string(),
        repeat_start_on: LineEdit::new("2026-08-03".to_string()),
        time_zone: "UTC".to_string(),
        template_schedule: None,
        preview: vec!["Fri Aug 7".to_string(), "Fri Aug 14".to_string()],
        error: None,
        validation_requested: false,
    }
}

fn picker_view() -> PickerView<'static> {
    PickerView {
        kind: PickerKind::Generic,
        title: String::new(),
        filter: String::new(),
        filter_cursor: 0,
        items: &[],
        selected: 0,
        scroll: 0,
        multi: false,
        mode: PickerMode::Navigate,
        visible_indices: vec![],
    }
}

fn project_picker_view() -> PickerView<'static> {
    PickerView {
        kind: PickerKind::ScopeProject,
        title: "Scope: project".to_string(),
        filter: String::new(),
        filter_cursor: 0,
        items: Box::leak(vec![picker_item("CC claude-code", "claude-code")].into_boxed_slice()),
        selected: 0,
        scroll: 0,
        multi: false,
        mode: PickerMode::Navigate,
        visible_indices: vec![0],
    }
}

fn search_result_item(title: &str) -> SearchResultItem {
    SearchResultItem {
        task_id: crate::test_support::task_id("task-1"),
        display_ref: "AVN-1".to_string(),
        title: title.to_string(),
        description: "Preview body".to_string(),
        project_key: "aven".to_string(),
        status: "todo".to_string(),
        priority: "high".to_string(),
        created_at: "2026-06-20T00:00:00Z".to_string(),
        labels: vec!["ux".to_string()],
        matched_field: crate::query::SearchMatchedField::Title,
        snippet: None,
        score: 100,
        deleted: false,
        is_epic: false,
        unavailable_reason: None,
        create_new: false,
    }
}

mod onboarding;

mod text_panel_and_search;

mod text_input;

mod add_task_overlay;

mod multiline_overlays;

mod picker_overlays;

mod database_stats_overlay;

mod pairing_overlay;
mod sync_dialog_overlay;

mod presentation_kind_rendering;

mod confirm_overlays;

mod metadata;
