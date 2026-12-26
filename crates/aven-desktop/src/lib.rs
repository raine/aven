//! The Aven desktop app, a GPUI application on the shared Aven crates. It exists
//! on macOS and Linux, where `aven` links it behind the `desktop` feature.
#![cfg(any(target_os = "macos", target_os = "linux"))]

/// A key binding on the platform's shortcut modifier, Cmd on macOS and Ctrl
/// on Linux, such as `secondary!("shift-z")`.
macro_rules! secondary {
    ($keys:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $keys)
        } else {
            concat!("ctrl-", $keys)
        }
    };
}

/// Text that differs by platform, given as the macOS form and then the Linux
/// form, such as a shortcut written `⌘K` on macOS and `Ctrl+K` on Linux.
macro_rules! by_platform {
    ($macos:expr, $linux:expr) => {
        if cfg!(target_os = "macos") {
            $macos
        } else {
            $linux
        }
    };
}

mod actions;
pub mod adapter;
mod app;
mod assets;
mod board;
mod bounce;
mod commands;
mod composer;
mod composer_host;
mod details;
mod dialogs;
mod display;
mod draft;
mod empty;
mod gesture;
pub mod hotkey;
mod images;
mod input;
pub mod intro;
mod keymap;
mod kit;
pub mod launch;
mod launcher;
mod lazy_row;
mod ledger;
mod markdown;
mod notifications;
mod overlays;
#[cfg_attr(target_os = "linux", path = "platform_linux.rs")]
mod platform;
mod schedule;
pub mod session;
mod settings;
#[cfg(target_os = "macos")]
mod setup;
mod shell;
mod startup;
mod switch;
mod sync_ops;
pub mod theme;
pub mod toast;
mod tooltip;
pub mod updates;
mod welcome;
mod workflows;

/// Starts the app and returns when it quits. Takes over the main thread, and
/// must run outside any async runtime. `version` is the running Aven release,
/// and `updates` lets the app update itself.
pub fn launch(
    version: String,
    updates: Option<std::sync::Arc<dyn updates::Updates>>,
) -> anyhow::Result<()> {
    app::run(version, updates)
}

/// Starts the app on `database` at what the clicked notification `tag` is
/// about, or hands the click to the app already open there, and returns when
/// the app quits. Runs as [`launch`] does.
#[cfg(target_os = "linux")]
pub fn open_notification(
    version: String,
    database: std::path::PathBuf,
    tag: String,
) -> anyhow::Result<()> {
    app::run_clicked(version, database, tag)
}
