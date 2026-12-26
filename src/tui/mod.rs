use anyhow::{Context, Result};
use aven_core::db::Database;
use ratatui::DefaultTerminal;

mod app;
mod app_attachments;
mod app_authoring;
mod app_commands;
mod app_config;
mod app_conflicts;
mod app_custom_commands;
mod app_detail;
mod app_detail_input;
mod app_dispatch;
mod app_edit;
mod app_filters;
mod app_intake;
mod app_lifecycle;
mod app_metadata;
mod app_mouse;
mod app_navigation;
mod app_notes;
mod app_onboarding;
mod app_overlay_input;
mod app_overlay_submit;
mod app_pairing;
mod app_projects;
mod app_recurrence;
mod app_relationships;
mod app_reminder_hint;
mod app_search;
mod app_sync_dialog;
mod app_update;
mod app_workspaces;
mod attachment_controller;
mod authoring;
mod bounded_history;
mod changelog;
#[cfg(test)]
mod command_rule_tests;
use store::columns;
mod config_overlay;
mod conflict_flow;
mod custom_command;
mod custom_command_runtime;
mod daemon_service_check;
mod detail_selection;
mod detail_session;
mod event;
mod gist_controller;
mod inline_image_surface;
mod inline_images;
mod input;
mod launch;
mod list_surface;
mod markdown;
mod natural_add_runtime;
mod navigation;
mod overlay;
mod platform;
mod preview_controller;
mod shortcut_buffer;
pub(crate) use aven_host::store;
mod sync_controller;
mod sync_errors;
mod sync_operations;
use store::task_selection;
#[cfg(test)]
mod task_selection_tests;
mod terminal_command;
#[cfg(test)]
pub(crate) mod test_support;
mod text;
mod theme;
mod time;
mod toast;
mod triage;
mod ui;
mod widgets;

fn built_in_command_names() -> Vec<&'static str> {
    event::COMMANDS
        .iter()
        .flat_map(|command| std::iter::once(command.name).chain(command.aliases.iter().copied()))
        .collect()
}

/// Makes config validation reject custom commands that collide with the TUI.
pub(crate) fn install_command_rules() {
    crate::config::install_tui_command_rules(crate::config::TuiCommandRules {
        built_in_names: built_in_command_names,
        validate_keys: event::validate_custom_command_keys,
    });
}

struct TerminalSession {
    terminal: DefaultTerminal,
    keyboard_enhancement: platform::KeyboardEnhancementGuard,
    restored: bool,
}

impl TerminalSession {
    fn init() -> Result<Self> {
        let terminal = init_terminal()?;
        let keyboard_enhancement = match platform::KeyboardEnhancementGuard::enable() {
            Ok(guard) => guard,
            Err(error) => {
                ratatui::restore();
                return Err(error);
            }
        };
        Ok(Self {
            terminal,
            keyboard_enhancement,
            restored: false,
        })
    }

    fn terminal_mut(&mut self) -> &mut DefaultTerminal {
        &mut self.terminal
    }

    fn restore(&mut self) -> Result<()> {
        let result = self.keyboard_enhancement.disable();
        ratatui::restore();
        if result.is_ok() {
            self.restored = true;
        }
        result
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        if !self.restored {
            let _ = self.keyboard_enhancement.disable();
            ratatui::restore();
        }
    }
}

pub(crate) async fn resolve_launch(
    database: &Database,
    workspace: &crate::workspaces::Workspace,
    args: crate::cli::TuiArgs,
    routing: &crate::routing::InvocationRouting<'_>,
) -> Result<launch::TuiLaunch> {
    launch::TuiLaunch::resolve(database, workspace, args, routing).await
}

pub(crate) async fn run(
    database: Database,
    workspace: crate::workspaces::Workspace,
    launch: launch::TuiLaunch,
    db_path: std::path::PathBuf,
    config: crate::config::AppConfig,
) -> Result<()> {
    run_with_welcome_intro(database, workspace, launch, db_path, config, false).await
}

pub(crate) async fn run_demo(
    database: Database,
    workspace: crate::workspaces::Workspace,
    launch: launch::TuiLaunch,
    db_path: std::path::PathBuf,
    config: crate::config::AppConfig,
) -> Result<()> {
    run_with_welcome_intro(database, workspace, launch, db_path, config, true).await
}

async fn run_with_welcome_intro(
    database: Database,
    workspace: crate::workspaces::Workspace,
    launch: launch::TuiLaunch,
    db_path: std::path::PathBuf,
    config: crate::config::AppConfig,
    show_welcome_intro: bool,
) -> Result<()> {
    let appearance = match config.tui.appearance {
        crate::config::TuiAppearance::Auto => platform::detect_appearance(),
        crate::config::TuiAppearance::Dark => theme::Appearance::Dark,
        crate::config::TuiAppearance::Light => theme::Appearance::Light,
        crate::config::TuiAppearance::Terminal => theme::Appearance::Terminal,
    };
    let mut app =
        app::App::new_with_view_state_and_config(database, workspace, launch.view_state, config)
            .await?;
    app.set_add_task_db_path(db_path);
    app.set_appearance(appearance);
    match launch.startup {
        launch::TuiStartup::AddTaskOnly { natural } => {
            let mut terminal = TerminalSession::init()?;
            let result = app
                .run_add_task_only(terminal.terminal_mut(), natural)
                .await;
            let restore_result = terminal.restore();
            let result = match (result, restore_result) {
                (Ok(value), Ok(())) => Ok(value),
                (Err(error), _) | (Ok(_), Err(error)) => Err(error),
            };
            if let Ok(Some(message)) = &result {
                println!("{message}");
            }
            result.map(|_| ())
        }
        startup => {
            app.start_update_check();
            if !show_welcome_intro {
                app.start_reminder_hint_check().await;
            }
            match startup {
                launch::TuiStartup::Browse if show_welcome_intro => app.show_welcome_intro(),
                launch::TuiStartup::Browse => app.maybe_open_onboarding().await,
                launch::TuiStartup::AddTask { natural } => {
                    app.open_add_task_on_start(natural).await?;
                }
                launch::TuiStartup::Detail { task_id } => {
                    app.open_task_on_start(&task_id)?;
                }
                launch::TuiStartup::AddTaskOnly { .. } => unreachable!(),
            }
            app.report_key_problems();
            let mut terminal = TerminalSession::init()?;
            let result = app.run(terminal.terminal_mut()).await;
            let restore_result = terminal.restore();
            result.and(restore_result)
        }
    }
}

fn init_terminal() -> Result<DefaultTerminal> {
    match ratatui::try_init() {
        Ok(terminal) => Ok(terminal),
        Err(error) => {
            ratatui::restore();
            Err(error).context("initialize terminal")
        }
    }
}
