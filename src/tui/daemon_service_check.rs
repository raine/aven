use std::time::Instant;

use anyhow::Result;
use tokio::task::JoinHandle;

use crate::tui::store::DaemonService;
use aven_host::daemon::ServiceStatus;

/// Asks the service manager about the background service off the event loop,
/// because the answer can take several child processes.
pub(super) struct DaemonServiceCheck {
    ask: fn() -> Result<ServiceStatus>,
    task: Option<JoinHandle<DaemonService>>,
    /// The refresh the newest question belongs to.
    asked_for: Option<Instant>,
}

impl DaemonServiceCheck {
    pub(super) fn new() -> Self {
        Self {
            ask: crate::daemon::status_snapshot,
            task: None,
            asked_for: None,
        }
    }

    #[cfg(test)]
    pub(super) fn ask_with_for_test(&mut self, ask: fn() -> Result<ServiceStatus>) {
        self.ask = ask;
    }

    pub(super) fn work_pending(&self) -> bool {
        self.task.is_some()
    }

    /// Makes the next poll ask, whatever it asked for last.
    pub(super) fn ask_again(&mut self) {
        self.asked_for = None;
    }

    /// Forgets the question and any answer on its way.
    pub(super) fn stop(&mut self) {
        self.task = None;
        self.asked_for = None;
    }

    /// Returns a finished answer, and asks once for each `refresh`.
    pub(super) async fn poll(&mut self, refresh: Instant) -> Option<DaemonService> {
        let answer = match self.task.take_if(|task| task.is_finished()) {
            Some(task) => Some(task.await.unwrap_or(DaemonService::Unavailable)),
            None => None,
        };
        if self.task.is_none() && self.asked_for != Some(refresh) {
            let ask = self.ask;
            self.task = Some(tokio::task::spawn_blocking(move || {
                DaemonService::new(ask())
            }));
            self.asked_for = Some(refresh);
        }
        answer
    }
}
