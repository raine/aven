use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Size;
use tokio::task::JoinHandle;

use crate::tui::app::App;
use crate::tui::markdown::markdown_reflowed_rows_without_link_urls;
use crate::tui::navigation::scroll_with_delta;
use crate::tui::overlay::{
    ChangelogState, OverlayState, UpdateActionFocus, UpdateNotesState, UpdateOverlayState,
};
use crate::update::changelog::{
    ChangelogCache, HISTORICAL_CHANGELOG_REF, cache_enabled, fetch_changelog, load_cache,
    omit_empty_unreleased_section, save_cache,
};

const LOADING_MESSAGE: &str = "## Loading changelog…";
const UNAVAILABLE_MESSAGE: &str =
    "## Changelog unavailable\n\nAven could not load the changelog from GitHub.";
pub(super) struct ChangelogController {
    fetch: Option<JoinHandle<Result<FetchedChangelog>>>,
    fetch_ref: Option<String>,
    visible_ref: Option<String>,
    cached: Option<ChangelogCache>,
}

struct FetchedChangelog {
    git_ref: String,
    markdown: String,
}

impl ChangelogController {
    pub(super) fn new() -> Self {
        Self {
            fetch: None,
            fetch_ref: None,
            visible_ref: None,
            cached: None,
        }
    }

    pub(super) fn work_pending(&self) -> bool {
        self.fetch.is_some()
    }
}

impl App {
    pub(super) fn show_changelog(&mut self) {
        let git_ref = HISTORICAL_CHANGELOG_REF.to_string();
        self.changelog.visible_ref = Some(git_ref.clone());
        self.load_changelog_cache();
        let markdown = self
            .cached_changelog(&git_ref)
            .unwrap_or_else(|| LOADING_MESSAGE.to_string());
        self.overlay = Some(OverlayState::Changelog(ChangelogState {
            markdown,
            scroll: 0,
        }));
        self.start_changelog_fetch(git_ref);
    }

    pub(super) fn show_update_release(&mut self, release: crate::update::Release, cached: bool) {
        let git_ref = release.tag.clone();
        self.changelog.visible_ref = Some(git_ref.clone());
        self.load_changelog_cache();
        let notes = self
            .cached_changelog(&git_ref)
            .map(UpdateNotesState::Ready)
            .unwrap_or(UpdateNotesState::Loading);
        let needs_fetch = matches!(notes, UpdateNotesState::Loading);
        self.overlay = Some(OverlayState::Update(UpdateOverlayState::Available {
            plan: crate::update::install_plan(release),
            notes,
            scroll: 0,
            focus: UpdateActionFocus::Primary,
            cached,
        }));
        if needs_fetch {
            self.start_changelog_fetch(git_ref);
        }
    }

    fn load_changelog_cache(&mut self) {
        if cache_enabled()
            && self.changelog.cached.is_none()
            && let Some(cache) = load_cache()
        {
            self.changelog.cached = Some(cache);
        }
    }

    fn cached_changelog(&self, git_ref: &str) -> Option<String> {
        self.changelog
            .cached
            .as_ref()
            .and_then(|cache| cache.markdown(git_ref))
            .map(|markdown| {
                mark_installed_release(
                    &omit_empty_unreleased_section(markdown),
                    crate::update::CURRENT_VERSION,
                )
            })
    }

    fn start_changelog_fetch(&mut self, git_ref: String) {
        if self.changelog.fetch_ref.as_deref() == Some(&git_ref) {
            return;
        }
        if let Some(fetch) = self.changelog.fetch.take() {
            fetch.abort();
        }
        self.changelog.fetch_ref = Some(git_ref.clone());
        self.changelog.fetch = Some(tokio::spawn(async move {
            let markdown = fetch_changelog(&git_ref).await?;
            Ok(FetchedChangelog { git_ref, markdown })
        }));
    }

    pub(super) async fn poll_changelog(&mut self) -> bool {
        let Some(fetch) = self.changelog.fetch.as_ref() else {
            return false;
        };
        if !fetch.is_finished() {
            return false;
        }

        let result = self
            .changelog
            .fetch
            .take()
            .expect("finished changelog fetch must exist")
            .await;
        let requested_ref = self
            .changelog
            .fetch_ref
            .take()
            .expect("changelog fetch must have a ref");
        let FetchedChangelog { git_ref, markdown } = match result {
            Ok(Ok(result)) => result,
            Ok(Err(_)) | Err(_) => {
                let visible = self.changelog.visible_ref.as_deref() == Some(requested_ref.as_str());
                if !visible || self.cached_changelog(&requested_ref).is_some() {
                    return false;
                }
                return match self.overlay.as_mut() {
                    Some(OverlayState::Changelog(state)) => {
                        state.markdown = UNAVAILABLE_MESSAGE.to_string();
                        state.scroll = 0;
                        true
                    }
                    Some(OverlayState::Update(UpdateOverlayState::Available {
                        notes,
                        scroll,
                        ..
                    })) => {
                        *notes = UpdateNotesState::Failed;
                        *scroll = 0;
                        true
                    }
                    _ => false,
                };
            }
        };
        debug_assert_eq!(git_ref, requested_ref);
        let visible = self.changelog.visible_ref.as_deref() == Some(git_ref.as_str());
        let cache = self
            .changelog
            .cached
            .get_or_insert_with(ChangelogCache::empty);
        cache.insert(git_ref, markdown.clone());
        if cache_enabled() {
            save_cache(cache);
        }
        let markdown = mark_installed_release(&markdown, crate::update::CURRENT_VERSION);
        if visible {
            match self.overlay.as_mut() {
                Some(OverlayState::Changelog(state)) => {
                    state.markdown = markdown;
                    state.scroll = 0;
                    return true;
                }
                Some(OverlayState::Update(UpdateOverlayState::Available {
                    notes, scroll, ..
                })) => {
                    *notes = UpdateNotesState::Ready(markdown);
                    *scroll = 0;
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    pub(super) fn handle_changelog_key(
        &mut self,
        mut state: ChangelogState,
        key: KeyEvent,
        terminal_size: Size,
    ) {
        if matches!(key.code, KeyCode::Esc | KeyCode::Enter) {
            return;
        }
        let page_rows = changelog_dialog_size(terminal_size).1.saturating_sub(3);
        let half_page = page_rows.saturating_add(1) / 2;
        let delta = match key.code {
            KeyCode::Char('j') | KeyCode::Down => Some(1),
            KeyCode::Char('k') | KeyCode::Up => Some(-1),
            KeyCode::Char('d') => Some(half_page as isize),
            KeyCode::Char('u') => Some(-(half_page as isize)),
            KeyCode::PageDown => Some(page_rows as isize),
            KeyCode::PageUp => Some(-(page_rows as isize)),
            _ => None,
        };
        if let Some(delta) = delta {
            let cap = changelog_scroll_cap(&state.markdown, terminal_size);
            state.scroll = scroll_with_delta(state.scroll, delta, cap);
        }
        self.overlay = Some(OverlayState::Changelog(state));
    }
}

pub(crate) fn changelog_scroll_cap(markdown: &str, terminal_size: Size) -> u16 {
    let (width, height) = changelog_dialog_size(terminal_size);
    let content_width = width.saturating_sub(6).max(1) as usize;
    let visible_rows = height.saturating_sub(3) as usize;
    markdown_reflowed_rows_without_link_urls(markdown, content_width)
        .len()
        .saturating_add(2)
        .saturating_sub(visible_rows)
        .try_into()
        .unwrap_or(u16::MAX)
}

pub(crate) fn changelog_dialog_size(terminal_size: Size) -> (u16, u16) {
    (
        terminal_size.width.saturating_sub(8).clamp(56, 96),
        terminal_size.height.saturating_sub(4).clamp(12, 30),
    )
}

fn mark_installed_release(markdown: &str, version: &str) -> String {
    let heading = format!("## v{version}");
    markdown
        .lines()
        .map(|line| {
            let release = line == heading || line.starts_with(&format!("{heading} "));
            // Caches written before badges were added on read hold them.
            if release && !line.ends_with("`installed`") {
                format!("{line}  `installed`")
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_release_heading_gets_a_badge() {
        let marked = mark_installed_release(
            "## Unreleased\n\n## v1.2.3 (2026-07-30)\n\n- Fixed it.",
            "1.2.3",
        );

        assert!(marked.contains("## v1.2.3 (2026-07-30)  `installed`"));
        assert!(!marked.lines().next().unwrap().contains("installed"));
        assert_eq!(mark_installed_release(&marked, "1.2.3"), marked);
    }

    #[test]
    fn scroll_cap_accounts_for_rendered_markdown_wrapping() {
        let markdown = format!(
            "## Release\n\n{}",
            "- a long changelog entry that wraps over several lines in a narrow reader\n".repeat(8)
        );

        assert!(changelog_scroll_cap(&markdown, Size::new(56, 12)) > 0);
    }
}
