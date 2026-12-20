use std::collections::BTreeSet;
use std::sync::mpsc::{self, TryRecvError};
use std::time::Instant;

use anyhow::Result;
use aven_host::notify::Authorization;
use ratatui::layout::Size;

use crate::tui::app::{App, loading_frame};
use crate::tui::store::ReminderHintKind;
use crate::tui::ui::{MIN_TUI_HEIGHT, MIN_TUI_WIDTH, ReminderHintView};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReminderHintState {
    Inactive,
    Pending(ReminderHintKind),
    Visible(ReminderHintBanner),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReminderHintBanner {
    NotAsked { retry_note: bool },
    Asking { started_at: Instant },
    Denied,
}

impl ReminderHintBanner {
    fn for_kind(kind: ReminderHintKind) -> Self {
        match kind {
            ReminderHintKind::NotAsked => Self::NotAsked { retry_note: false },
            ReminderHintKind::Denied => Self::Denied,
        }
    }

    pub(crate) fn view(self) -> ReminderHintView {
        match self {
            Self::NotAsked { retry_note } => ReminderHintView::NotAsked { retry_note },
            Self::Asking { started_at } => ReminderHintView::Asking {
                frame: loading_frame(started_at),
            },
            Self::Denied => ReminderHintView::Denied,
        }
    }
}

pub(super) struct ReminderHintController {
    acknowledged: BTreeSet<ReminderHintKind>,
    state: ReminderHintState,
    check_rx: Option<mpsc::Receiver<Option<Result<Authorization>>>>,
    ask_rx: Option<mpsc::Receiver<Option<Authorization>>>,
}

impl ReminderHintController {
    pub(super) fn new() -> Self {
        Self {
            acknowledged: BTreeSet::new(),
            state: ReminderHintState::Inactive,
            check_rx: None,
            ask_rx: None,
        }
    }

    pub(super) fn work_pending(&self) -> bool {
        self.check_rx.is_some() || self.ask_rx.is_some()
    }

    pub(super) fn needs_poll(&self) -> bool {
        self.work_pending() || matches!(self.state, ReminderHintState::Pending(_))
    }

    pub(super) fn is_asking(&self) -> bool {
        self.ask_rx.is_some()
    }
}

pub(crate) fn decide_reminder_hint(
    reminders_enabled: bool,
    authorization: Option<&Result<Authorization>>,
    acknowledged: &BTreeSet<ReminderHintKind>,
) -> Option<ReminderHintKind> {
    if !reminders_enabled {
        return None;
    }
    let kind = match authorization {
        Some(Ok(Authorization::NotAsked)) => ReminderHintKind::NotAsked,
        Some(Ok(Authorization::Denied)) => ReminderHintKind::Denied,
        Some(Ok(Authorization::Allowed | Authorization::Unavailable)) | None => return None,
        Some(Err(_)) => return None,
    };
    (!acknowledged.contains(&kind)).then_some(kind)
}

fn spawn_detached_authorization_check() -> mpsc::Receiver<Option<Result<Authorization>>> {
    let (tx, rx) = mpsc::channel();
    // A detached OS thread avoids blocking Tokio runtime shutdown for up to
    // the notify child's timeout if the user quits before the check returns.
    std::thread::spawn(move || {
        let _ = tx.send(crate::notification::authorization());
    });
    rx
}

fn spawn_detached_permission_ask() -> mpsc::Receiver<Option<Authorization>> {
    let (tx, rx) = mpsc::channel();
    // Asking can block for up to ASK_TIMEOUT (5 min). Keeping it off Tokio's
    // blocking pool lets the TUI exit immediately while the notify child
    // finishes recording the user's answer with macOS.
    std::thread::spawn(move || {
        let _ = tx.send(crate::notification::ask());
    });
    rx
}

impl App {
    pub(crate) async fn start_reminder_hint_check(&mut self) {
        self.start_reminder_hint_check_with(spawn_detached_authorization_check)
            .await;
    }

    async fn start_reminder_hint_check_with(
        &mut self,
        spawn_check: impl FnOnce() -> mpsc::Receiver<Option<Result<Authorization>>>,
    ) {
        if !self.store.config().reminders.enabled {
            return;
        }
        match self.store.acknowledged_reminder_hints().await {
            Ok(acknowledged) => self.reminder_hint.acknowledged = acknowledged,
            Err(error) => {
                tracing::debug!(
                    error = %format!("{error:#}"),
                    "failed to load reminder hint state"
                );
                return;
            }
        }
        if ReminderHintKind::ALL
            .iter()
            .all(|kind| self.reminder_hint.acknowledged.contains(kind))
        {
            return;
        }
        self.reminder_hint.check_rx = Some(spawn_check());
    }

    fn reminder_hint_unobscured(&self) -> bool {
        self.overlay.is_none()
            && self.detail.is_inactive()
            && self.triage.is_none()
            && self.footer_choice.is_none()
            && self.onboarding_intro.is_none()
            && self.pending_shortcut.is_empty()
    }

    pub(super) fn reminder_hint_surface_ready(&self, terminal_size: Size) -> bool {
        terminal_size.width >= MIN_TUI_WIDTH
            && terminal_size.height >= MIN_TUI_HEIGHT
            && self.reminder_hint_unobscured()
    }

    pub(super) fn visible_reminder_hint_at(
        &self,
        terminal_size: Size,
    ) -> Option<ReminderHintBanner> {
        if !self.reminder_hint_surface_ready(terminal_size) {
            return None;
        }
        match self.reminder_hint.state {
            ReminderHintState::Visible(banner) => Some(banner),
            ReminderHintState::Inactive | ReminderHintState::Pending(_) => None,
        }
    }

    pub(super) fn reminder_hint_animating(&self) -> bool {
        matches!(
            self.reminder_hint.state,
            ReminderHintState::Visible(ReminderHintBanner::Asking { .. })
        ) && self.reminder_hint_unobscured()
    }

    pub(super) fn reminder_hint_height_at(&self, terminal_size: Size) -> u16 {
        let view = self
            .visible_reminder_hint_at(terminal_size)
            .map(ReminderHintBanner::view);
        crate::tui::ui::reminder_hint_height(view.as_ref(), terminal_size.width)
    }

    pub(super) async fn poll_reminder_hint(&mut self, terminal_size: Size) -> bool {
        let mut changed = false;

        if let Some(rx) = &self.reminder_hint.check_rx {
            match rx.try_recv() {
                Ok(result) => {
                    self.reminder_hint.check_rx = None;
                    if let Some(Err(error)) = &result {
                        tracing::debug!(
                            error = %format!("{error:#}"),
                            "failed to read notification authorization"
                        );
                    }
                    if let Some(kind) = decide_reminder_hint(
                        self.store.config().reminders.enabled,
                        result.as_ref(),
                        &self.reminder_hint.acknowledged,
                    ) && !self.reminder_hint.is_asking()
                        && matches!(self.reminder_hint.state, ReminderHintState::Inactive)
                    {
                        self.reminder_hint.state = ReminderHintState::Pending(kind);
                        changed = true;
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.reminder_hint.check_rx = None;
                }
            }
        }

        if let Some(rx) = &self.reminder_hint.ask_rx {
            let received = match rx.try_recv() {
                Ok(answer) => Some(answer),
                Err(TryRecvError::Disconnected) => Some(None),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(answer) = received {
                self.reminder_hint.ask_rx = None;
                self.handle_notification_ask_result(answer);
                changed = true;
            }
        }

        if let ReminderHintState::Pending(kind) = self.reminder_hint.state
            && self.reminder_hint_surface_ready(terminal_size)
        {
            let show = match self.store.claim_reminder_hint(kind).await {
                Ok(claimed) => claimed,
                Err(error) => {
                    self.set_warning(format!("could not save reminder hint state: {error}"));
                    true
                }
            };
            self.reminder_hint.acknowledged.insert(kind);
            self.reminder_hint.state = if show {
                ReminderHintState::Visible(ReminderHintBanner::for_kind(kind))
            } else {
                ReminderHintState::Inactive
            };
            changed = true;
        }

        changed
    }

    fn handle_notification_ask_result(&mut self, result: Option<Authorization>) {
        match result {
            Some(Authorization::Allowed) => {
                self.reminder_hint.state = ReminderHintState::Inactive;
                self.set_success("notifications allowed");
            }
            Some(Authorization::Denied) => {
                if !self
                    .reminder_hint
                    .acknowledged
                    .contains(&ReminderHintKind::Denied)
                {
                    self.reminder_hint.state = ReminderHintState::Pending(ReminderHintKind::Denied);
                } else {
                    self.reminder_hint.state = ReminderHintState::Inactive;
                    self.set_warning(format!(
                        "notifications are off — {}",
                        crate::notification::DENIED_GUIDANCE
                    ));
                }
            }
            Some(Authorization::NotAsked | Authorization::Unavailable) | None => {
                if matches!(
                    self.reminder_hint.state,
                    ReminderHintState::Visible(ReminderHintBanner::Asking { .. })
                ) {
                    self.reminder_hint.state =
                        ReminderHintState::Visible(ReminderHintBanner::NotAsked {
                            retry_note: true,
                        });
                    self.set_info("no answer came — press Ctrl+N to try again");
                } else {
                    self.set_info("no answer came for notification permission");
                }
            }
        }
    }

    pub(super) fn trigger_reminder_hint_ask(&mut self) {
        self.trigger_reminder_hint_ask_with(spawn_detached_permission_ask);
    }

    fn trigger_reminder_hint_ask_with(
        &mut self,
        spawn_ask: impl FnOnce() -> mpsc::Receiver<Option<Authorization>>,
    ) {
        if self.reminder_hint.is_asking() {
            return;
        }
        if !matches!(
            self.reminder_hint.state,
            ReminderHintState::Visible(ReminderHintBanner::NotAsked { .. })
        ) {
            return;
        }
        self.reminder_hint.state = ReminderHintState::Visible(ReminderHintBanner::Asking {
            started_at: Instant::now(),
        });
        self.reminder_hint.ask_rx = Some(spawn_ask());
    }

    pub(super) fn start_notification_permission_ask_from_sync(&mut self) {
        self.start_notification_permission_ask_from_sync_with(spawn_detached_permission_ask);
    }

    fn start_notification_permission_ask_from_sync_with(
        &mut self,
        spawn_ask: impl FnOnce() -> mpsc::Receiver<Option<Authorization>>,
    ) {
        if self.reminder_hint.is_asking() {
            return;
        }
        if matches!(
            self.reminder_hint.state,
            ReminderHintState::Pending(ReminderHintKind::NotAsked)
                | ReminderHintState::Visible(ReminderHintBanner::NotAsked { .. })
        ) {
            self.reminder_hint.state = ReminderHintState::Inactive;
        }
        self.reminder_hint.ask_rx = Some(spawn_ask());
    }

    pub(super) fn dismiss_reminder_hint(&mut self) {
        if matches!(self.reminder_hint.state, ReminderHintState::Visible(_)) {
            self.reminder_hint.state = ReminderHintState::Inactive;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use crossterm::event::{
        KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    async fn test_app() -> App {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("aven.sqlite");
        let database = aven_core::test_support::open_blank_database(&db_path)
            .await
            .unwrap();
        let mut app = App::new_for_tests(database).await.unwrap();
        app._test_database_dir = Some(dir);
        app
    }

    fn reminders_enabled_config() -> crate::config::AppConfig {
        let mut config = crate::config::AppConfig::default();
        config.reminders.enabled = true;
        config
    }

    #[test]
    fn decision_table_covers_all_permission_and_acknowledgment_states() {
        let empty = BTreeSet::new();
        let not_asked_only = BTreeSet::from([ReminderHintKind::NotAsked]);
        let denied_only = BTreeSet::from([ReminderHintKind::Denied]);
        let both = BTreeSet::from([ReminderHintKind::NotAsked, ReminderHintKind::Denied]);

        assert_eq!(
            decide_reminder_hint(false, Some(&Ok(Authorization::NotAsked)), &empty),
            None
        );
        assert_eq!(
            decide_reminder_hint(false, Some(&Ok(Authorization::Denied)), &empty),
            None
        );
        assert_eq!(decide_reminder_hint(true, None, &empty), None);
        assert_eq!(
            decide_reminder_hint(true, Some(&Err(anyhow!("child failed"))), &empty),
            None
        );
        assert_eq!(
            decide_reminder_hint(true, Some(&Ok(Authorization::Allowed)), &empty),
            None
        );
        assert_eq!(
            decide_reminder_hint(true, Some(&Ok(Authorization::Unavailable)), &empty),
            None
        );
        assert_eq!(
            decide_reminder_hint(true, Some(&Ok(Authorization::NotAsked)), &empty),
            Some(ReminderHintKind::NotAsked)
        );
        assert_eq!(
            decide_reminder_hint(true, Some(&Ok(Authorization::NotAsked)), &not_asked_only),
            None
        );
        assert_eq!(
            decide_reminder_hint(true, Some(&Ok(Authorization::Denied)), &not_asked_only),
            Some(ReminderHintKind::Denied)
        );
        assert_eq!(
            decide_reminder_hint(true, Some(&Ok(Authorization::Denied)), &denied_only),
            None
        );
        assert_eq!(
            decide_reminder_hint(true, Some(&Ok(Authorization::NotAsked)), &both),
            None
        );
        assert_eq!(
            decide_reminder_hint(true, Some(&Ok(Authorization::Denied)), &both),
            None
        );
    }

    #[tokio::test]
    async fn startup_skips_check_when_reminders_disabled_or_both_states_claimed() {
        let mut app = test_app().await;
        let mut spawned = false;
        app.start_reminder_hint_check_with(|| {
            spawned = true;
            mpsc::channel().1
        })
        .await;
        assert!(!spawned);

        app.set_config(reminders_enabled_config());
        app.store
            .claim_reminder_hint(ReminderHintKind::NotAsked)
            .await
            .unwrap();
        app.store
            .claim_reminder_hint(ReminderHintKind::Denied)
            .await
            .unwrap();
        app.start_reminder_hint_check_with(|| {
            spawned = true;
            mpsc::channel().1
        })
        .await;
        assert!(!spawned);
    }

    #[tokio::test]
    async fn pending_hint_waits_for_valid_terminal_size_and_unobscured_surface() {
        let mut app = test_app().await;
        app.set_config(reminders_enabled_config());

        let (tx, rx) = mpsc::channel();
        app.start_reminder_hint_check_with(|| rx).await;
        tx.send(Some(Ok(Authorization::NotAsked))).unwrap();

        // Too-small terminals must neither display nor claim the hint.
        for small in [Size::new(69, 18), Size::new(70, 17)] {
            assert!(
                app.poll_reminder_hint(small).await
                    || matches!(app.reminder_hint.state, ReminderHintState::Pending(_))
            );
            assert!(app.visible_reminder_hint_at(small).is_none());
            assert!(
                app.store
                    .acknowledged_reminder_hints()
                    .await
                    .unwrap()
                    .is_empty()
            );
        }

        // An open overlay also defers claiming.
        app.overlay = Some(crate::tui::overlay::OverlayState::Help { scroll: 0 });
        assert!(!app.poll_reminder_hint(Size::new(80, 24)).await);
        assert!(app.visible_reminder_hint_at(Size::new(80, 24)).is_none());
        assert!(
            app.store
                .acknowledged_reminder_hints()
                .await
                .unwrap()
                .is_empty()
        );

        // Closing the overlay on a normal terminal activates and claims once.
        app.overlay = None;
        assert!(app.poll_reminder_hint(Size::new(80, 24)).await);
        assert_eq!(
            app.visible_reminder_hint_at(Size::new(80, 24)),
            Some(ReminderHintBanner::NotAsked { retry_note: false })
        );
        assert_eq!(
            app.store.acknowledged_reminder_hints().await.unwrap(),
            BTreeSet::from([ReminderHintKind::NotAsked])
        );
    }

    #[tokio::test]
    async fn ask_flow_prevents_duplicates_and_defers_denied_claim_while_obscured() {
        let mut app = test_app().await;
        app.set_config(reminders_enabled_config());

        let (tx, rx) = mpsc::channel();
        app.start_reminder_hint_check_with(|| rx).await;
        tx.send(Some(Ok(Authorization::NotAsked))).unwrap();
        assert!(app.poll_reminder_hint(Size::new(90, 24)).await);

        let (ask_tx, ask_rx) = mpsc::channel();
        let mut ask_count = 0;
        let mut ask_rx = Some(ask_rx);
        app.trigger_reminder_hint_ask_with(|| {
            ask_count += 1;
            ask_rx.take().unwrap()
        });
        // Repeated trigger while asking does not spawn another child.
        app.trigger_reminder_hint_ask_with(|| {
            ask_count += 1;
            mpsc::channel().1
        });
        assert_eq!(ask_count, 1);
        assert!(matches!(
            app.visible_reminder_hint_at(Size::new(90, 24)),
            Some(ReminderHintBanner::Asking { .. })
        ));

        // Open an overlay before macOS answers Denied: Denied must stay Pending
        // and unclaimed until the overlay closes.
        app.overlay = Some(crate::tui::overlay::OverlayState::Help { scroll: 0 });
        ask_tx.send(Some(Authorization::Denied)).unwrap();
        assert!(app.poll_reminder_hint(Size::new(90, 24)).await);
        assert_eq!(
            app.store.acknowledged_reminder_hints().await.unwrap(),
            BTreeSet::from([ReminderHintKind::NotAsked])
        );

        app.overlay = None;
        assert!(app.poll_reminder_hint(Size::new(90, 24)).await);
        assert_eq!(
            app.visible_reminder_hint_at(Size::new(90, 24)),
            Some(ReminderHintBanner::Denied)
        );
        assert_eq!(
            app.store.acknowledged_reminder_hints().await.unwrap(),
            BTreeSet::from([ReminderHintKind::NotAsked, ReminderHintKind::Denied])
        );
    }

    #[tokio::test]
    async fn inconclusive_ask_allows_retry_and_allowed_clears_banner() {
        let mut app = test_app().await;
        app.set_config(reminders_enabled_config());

        let (tx, rx) = mpsc::channel();
        app.start_reminder_hint_check_with(|| rx).await;
        tx.send(Some(Ok(Authorization::NotAsked))).unwrap();
        assert!(app.poll_reminder_hint(Size::new(90, 24)).await);

        let (ask_tx, ask_rx) = mpsc::channel();
        app.trigger_reminder_hint_ask_with(|| ask_rx);
        ask_tx.send(None).unwrap();
        assert!(app.poll_reminder_hint(Size::new(90, 24)).await);
        assert_eq!(
            app.visible_reminder_hint_at(Size::new(90, 24)),
            Some(ReminderHintBanner::NotAsked { retry_note: true })
        );

        let (retry_tx, retry_rx) = mpsc::channel();
        app.trigger_reminder_hint_ask_with(|| retry_rx);
        retry_tx.send(Some(Authorization::Allowed)).unwrap();
        assert!(app.poll_reminder_hint(Size::new(90, 24)).await);
        assert!(app.visible_reminder_hint_at(Size::new(90, 24)).is_none());
        assert_eq!(
            app.notification.as_ref().map(|n| n.toast_view().message),
            Some("notifications allowed".to_string())
        );
    }

    #[tokio::test]
    async fn esc_dismisses_banner_before_clearing_marks_and_ctrl_n_respects_visibility() {
        let mut app = test_app().await;
        app.set_config(reminders_enabled_config());

        let (tx, rx) = mpsc::channel();
        app.start_reminder_hint_check_with(|| rx).await;
        tx.send(Some(Ok(Authorization::Denied))).unwrap();
        assert!(app.poll_reminder_hint(Size::new(90, 24)).await);

        // Ctrl+N does nothing in Denied state.
        app.dispatch_key(
            KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL),
            Size::new(90, 24),
        )
        .await
        .unwrap();
        assert!(!app.reminder_hint.is_asking());

        // Esc dismisses the banner first.
        app.dispatch_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            Size::new(90, 24),
        )
        .await
        .unwrap();
        assert!(app.visible_reminder_hint_at(Size::new(90, 24)).is_none());
    }

    #[tokio::test]
    async fn esc_while_asking_hides_banner_but_still_delivers_late_answer() {
        let mut app = test_app().await;
        app.set_config(reminders_enabled_config());

        let (tx, rx) = mpsc::channel();
        app.start_reminder_hint_check_with(|| rx).await;
        tx.send(Some(Ok(Authorization::NotAsked))).unwrap();
        assert!(app.poll_reminder_hint(Size::new(90, 24)).await);

        let (ask_tx, ask_rx) = mpsc::channel();
        app.trigger_reminder_hint_ask_with(|| ask_rx);
        app.dismiss_reminder_hint();
        assert!(app.visible_reminder_hint_at(Size::new(90, 24)).is_none());
        assert!(app.reminder_hint.is_asking());

        ask_tx.send(Some(Authorization::Allowed)).unwrap();
        assert!(app.poll_reminder_hint(Size::new(90, 24)).await);
        assert_eq!(
            app.notification.as_ref().map(|n| n.toast_view().message),
            Some("notifications allowed".to_string())
        );
    }

    #[tokio::test]
    async fn sync_dialog_ask_shares_single_flight_guard_and_clears_not_asked_banner() {
        let mut app = test_app().await;
        app.set_config(reminders_enabled_config());

        let (tx, rx) = mpsc::channel();
        app.start_reminder_hint_check_with(|| rx).await;
        tx.send(Some(Ok(Authorization::NotAsked))).unwrap();
        assert!(app.poll_reminder_hint(Size::new(90, 24)).await);

        let (ask_tx, ask_rx) = mpsc::channel();
        app.start_notification_permission_ask_from_sync_with(|| ask_rx);
        assert!(app.visible_reminder_hint_at(Size::new(90, 24)).is_none());
        assert!(app.reminder_hint.is_asking());

        let mut second_spawned = false;
        app.start_notification_permission_ask_from_sync_with(|| {
            second_spawned = true;
            mpsc::channel().1
        });
        assert!(!second_spawned);

        ask_tx.send(Some(Authorization::Denied)).unwrap();
        assert!(app.poll_reminder_hint(Size::new(90, 24)).await);
        assert_eq!(
            app.visible_reminder_hint_at(Size::new(90, 24)),
            Some(ReminderHintBanner::Denied)
        );
    }

    #[tokio::test]
    async fn banner_offsets_toast_and_blocks_sidebar_clicks_in_banner_rows() {
        let mut app = test_app().await;
        app.set_config(reminders_enabled_config());
        let (tx, rx) = mpsc::channel();
        app.start_reminder_hint_check_with(|| rx).await;
        tx.send(Some(Ok(Authorization::NotAsked))).unwrap();
        let size = Size::new(100, 24);
        assert!(app.poll_reminder_hint(size).await);

        app.set_info("saved");
        let mut terminal = Terminal::new(TestBackend::new(size.width, size.height)).unwrap();
        terminal.draw(|frame| app.render_frame(frame)).unwrap();

        let buffer = terminal.backend().buffer();
        let row_text =
            |y: u16| -> String { (0..size.width).map(|x| buffer[(x, y)].symbol()).collect() };
        let banner_y = (0..size.height)
            .find(|&y| row_text(y).contains(crate::tui::ui::REMINDER_HINT_HEADLINE))
            .expect("banner headline rendered");
        let toast_y = (0..size.height)
            .find(|&y| row_text(y).contains("saved"))
            .expect("toast rendered");
        assert!(
            toast_y < banner_y,
            "toast (row {toast_y}) must render above banner (row {banner_y})"
        );

        // Clicking inside the sidebar columns on a banner row must not select a sidebar item.
        let before_query = app.store.view_state.query;
        let before_focus = app.list.focus();
        app.dispatch_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 4,
                row: banner_y,
                modifiers: KeyModifiers::NONE,
            },
            size,
        )
        .await
        .unwrap();
        assert_eq!(app.store.view_state.query, before_query);
        assert_eq!(app.list.focus(), before_focus);
    }
}
