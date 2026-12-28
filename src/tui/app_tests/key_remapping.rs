use super::*;
use crate::choices::TaskStatus;

fn remap(app: &mut App, keys: &str) {
    crate::tui::install_command_rules();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yaml");
    std::fs::write(&path, format!("tui:\n  keys:\n{keys}")).unwrap();
    app.set_config(crate::config::AppConfig::load_from_path(&path).unwrap());
}

async fn press(app: &mut App, keys: &str) {
    for key in keys.split(' ') {
        let code = match key {
            "Enter" => KeyCode::Enter,
            "Esc" => KeyCode::Esc,
            "PageDown" => KeyCode::PageDown,
            key => KeyCode::Char(key.chars().next().unwrap()),
        };
        app.dispatch_key(KeyEvent::new(code, KeyModifiers::NONE), (120, 40).into())
            .await
            .unwrap();
    }
}

fn screen_rows(app: &mut App, width: u16, height: u16) -> Vec<String> {
    render_app_buffer(app, width, height)
        .content
        .chunks(usize::from(width))
        .map(|row| row.iter().map(|cell| cell.symbol()).collect())
        .collect()
}

fn row_with<'a>(rows: &'a [String], text: &str) -> &'a str {
    rows.iter()
        .find(|row| row.contains(text))
        .unwrap_or_else(|| panic!("no {text} in {rows:#?}"))
}

fn selected_status(app: &App) -> TaskStatus {
    app.store
        .selected_task(app.list.selected_task())
        .unwrap()
        .task
        .status
}

async fn app_with_task(keys: &str) -> App {
    let mut app = test_app().await;
    create_and_select_task(&mut app, test_task_draft("Remap me")).await;
    remap(&mut app, keys);
    app
}

#[tokio::test]
async fn moving_a_command_changes_dispatch_hints_help_and_palette() {
    let mut app = app_with_task("    g j: scope-project\n    g p: none\n").await;

    press(&mut app, "g").await;
    let hints = screen_rows(&mut app, 120, 40);
    assert!(
        row_with(&hints, "scope-project").contains(" j "),
        "{hints:#?}"
    );
    press(&mut app, "p").await;
    assert!(app.overlay.is_none());
    assert_eq!(
        toast_message(&app).as_deref(),
        Some("invalid shortcut: g p")
    );

    press(&mut app, "g j").await;
    assert!(
        matches!(&app.overlay, Some(OverlayState::Picker(state)) if state.title == SCOPE_PROJECT_TITLE)
    );
    app.overlay = None;

    press(&mut app, "?").await;
    assert!(matches!(app.overlay, Some(OverlayState::Help { .. })));
    let mut help = Vec::new();
    for page in 0..12 {
        app.overlay = Some(OverlayState::Help { scroll: page * 10 });
        help.extend(screen_rows(&mut app, 160, 40));
    }
    let scope = crate::tui::event::COMMANDS
        .iter()
        .find(|command| command.name == "scope-project")
        .unwrap();
    assert!(
        row_with(&help, scope.description).contains("g j"),
        "{help:#?}"
    );
    assert!(!help.iter().any(|row| row.contains("g p   ")), "{help:#?}");
    app.overlay = None;

    press(&mut app, ": s c o p e - p r o").await;
    let palette = screen_rows(&mut app, 120, 40);
    let row = palette.iter().rfind(|row| row.contains("scope-project"));
    assert!(row.is_some_and(|row| row.contains("g j")), "{palette:#?}");
}

#[tokio::test]
async fn an_unbound_prefix_opens_only_the_keys_bound_under_it() {
    for keys in [
        "    g: none\n    g j: scope-project\n",
        "    g j: scope-project\n    g: none\n",
    ] {
        let mut app = app_with_task(keys).await;
        app.report_key_problems();
        assert!(app.overlay.is_none());

        press(&mut app, "g").await;
        let hints = screen_rows(&mut app, 120, 40);
        assert!(row_with(&hints, "scope-project").contains(" j "));
        assert!(
            !hints.iter().any(|row| row.contains("workspace-switch")),
            "{hints:#?}"
        );
        press(&mut app, "j").await;
        assert!(
            matches!(&app.overlay, Some(OverlayState::Picker(state)) if state.title == SCOPE_PROJECT_TITLE)
        );
    }
}

#[tokio::test]
async fn an_unbound_command_runs_from_the_palette_and_leaves_the_footer() {
    let mut app = app_with_task("    d: none\n    t d: none\n").await;
    assert!(!render_app_text(&mut app, 160, 40).contains("d done"));
    press(&mut app, "d").await;
    assert_eq!(selected_status(&app), TaskStatus::Inbox);
    press(&mut app, ": s t a t u s - d o n e Enter").await;
    assert!(toast_message(&app).unwrap().contains("status=done"));
}

#[tokio::test]
async fn detail_gives_reassigned_and_unbound_keys_to_the_configuration() {
    let mut app = app_with_task(
        "    q: status-active\n    j: status-todo\n    e q: status-backlog\n    k: none\n    U: undo\n",
    )
    .await;
    app.show_detail(0);

    press(&mut app, "q").await;
    assert!(app.detail.is_active(), "q is no longer close");
    assert_eq!(selected_status(&app), TaskStatus::Active);
    assert!(toast_message(&app).unwrap().contains(" · U undo"));
    press(&mut app, "j").await;
    assert_eq!(selected_status(&app), TaskStatus::Todo);
    press(&mut app, "e q").await;
    assert!(app.detail.is_active());
    assert_eq!(selected_status(&app), TaskStatus::Backlog);
    press(&mut app, "k").await;
    assert_eq!(detail_scroll(&app), 0);
    let screen = render_app_text(&mut app, 140, 40);
    assert!(!screen.contains("close"), "{screen}");
}

#[tokio::test]
async fn the_command_panel_and_paging_keys_can_be_reassigned() {
    let mut app = app_with_task("    ':': none\n    ;: command\n    PageDown: status-done\n").await;
    press(&mut app, ":").await;
    assert!(app.overlay.is_none());
    press(&mut app, ";").await;
    assert!(matches!(app.overlay, Some(OverlayState::Command { .. })));
    app.overlay = None;

    app.show_detail(0);
    press(&mut app, ":").await;
    assert!(app.overlay.is_none());
    press(&mut app, ";").await;
    assert!(matches!(app.overlay, Some(OverlayState::Command { .. })));
    app.overlay = None;
    press(&mut app, "Esc PageDown").await;
    assert!(toast_message(&app).unwrap().contains("status=done"));
}

#[tokio::test]
async fn bad_entries_share_one_message_and_the_rest_apply() {
    let mut app = app_with_task(
        "    g x: scope-projects\n    ctrl-p: quit\n    1: status-active\n    2: [quit]\n",
    )
    .await;
    app.report_key_problems();
    let Some(OverlayState::TextPanel(panel)) = &app.overlay else {
        panic!("expected one message");
    };
    let text = panel.lines.join(" ");
    for part in ["`g x`", "scope-projects", "`ctrl-p`", "`2`"] {
        assert!(text.contains(part), "{text}");
    }
    app.overlay = None;
    press(&mut app, "1").await;
    assert_eq!(selected_status(&app), TaskStatus::Active);

    remap(&mut app, "    1: status-active\n");
    app.report_key_problems();
    assert!(app.overlay.is_none());
}

#[tokio::test]
async fn an_unbound_key_stays_silent_on_a_focused_relationship() {
    let (_dir, pool, mut app) = test_app_with_pool().await;
    let (parent_id, child_ids) =
        create_epic_with_children(&mut app, &pool, "Parent epic", &["Child task"]).await;
    remap(&mut app, "    q: none\n");
    app.store.refresh(Some(&parent_id)).await.unwrap();
    let parent = app
        .store
        .tasks
        .iter()
        .position(|item| item.task.id == parent_id);
    app.list.select_task(parent);
    app.show_detail(0);
    app.detail.state_mut().unwrap().focused_target = Some(DetailTargetId::Task {
        section: DetailSection::EpicChildren,
        task_id: child_ids[0].clone(),
    });
    press(&mut app, "q").await;
    assert!(app.detail.is_active());
    assert!(!toast_message(&app).is_some_and(|toast| toast.contains("does not support")));
}

#[tokio::test]
async fn recurring_detail_does_not_point_to_an_unbound_enter() {
    let mut app = test_app().await;
    add_recurring_series(&mut app, "Series").await;
    app.list
        .select_task(app.store.show_view(TaskQuery::Recurring).await.unwrap());
    press(&mut app, "Enter").await;
    assert!(app.detail.is_active());
    remap(&mut app, "    Enter: none\n");
    press(&mut app, "s").await;
    assert_eq!(
        toast_message(&app).as_deref(),
        Some("Status applies to occurrence tasks")
    );
}

#[tokio::test]
async fn composer_field_keys_follow_the_configuration() {
    let mut app = test_app().await;
    remap(
        &mut app,
        "    alt-s: composer-schedule\n    ctrl-t: composer-epic\n    ctrl-y: none\n",
    );
    app.report_key_problems();
    assert!(app.overlay.is_none());
    press(&mut app, "a").await;

    let rows = screen_rows(&mut app, 120, 40);
    assert!(row_with(&rows, "Schedule:").contains("Alt-s Schedule:"));
    assert!(row_with(&rows, "Epic:").contains("^T Epic:"));
    assert!(!row_with(&rows, "Status:").contains("^T"));

    let held = |ch, modifiers| KeyEvent::new(KeyCode::Char(ch), modifiers);
    let size = ratatui::layout::Size::new(120, 40);
    for (event, epic) in [
        (held('y', KeyModifiers::CONTROL), false),
        (held('t', KeyModifiers::CONTROL), true),
    ] {
        app.dispatch_key(event, size).await.unwrap();
        assert!(app.pending_shortcut.is_empty());
        assert!(matches!(
            &app.overlay,
            Some(OverlayState::AddTask(state)) if state.is_epic == epic
        ));
    }
    app.dispatch_key(held('s', KeyModifiers::ALT), size)
        .await
        .unwrap();
    press(&mut app, "m o n d a y").await;
    assert!(matches!(
        &app.overlay,
        Some(OverlayState::AddTask(state)) if state.schedule_input.as_str() == "monday"
    ));
}
