use std::collections::BTreeSet;

use anyhow::Result;

pub use aven_core::local_state::{OnboardingStatus, ReminderHintKind};

use super::TuiStore;

impl TuiStore {
    pub async fn onboarding_status(&self) -> Result<OnboardingStatus> {
        self.database.onboarding_status().await
    }

    pub async fn complete_onboarding(&self) -> Result<()> {
        self.database.complete_onboarding().await
    }

    pub async fn acknowledged_reminder_hints(&self) -> Result<BTreeSet<ReminderHintKind>> {
        self.database.acknowledged_reminder_hints().await
    }

    pub async fn claim_reminder_hint(&self, kind: ReminderHintKind) -> Result<bool> {
        self.database.claim_reminder_hint(kind).await
    }
}
