//! Pure state machine and helpers for the in-app Check for Updates modal.

use asus_fan_core::updater::{UpdateCheckResult, UpdateRelation};

pub const MAX_RELEASE_NOTES_CHARS: usize = 360;

pub const RESTART_WARNING_COPY: &str =
    "This update will download the latest release, replace the installed binaries \
     (asusfanctl and asusfangui), and automatically restart the application when finished.";

pub const PACKAGE_MANAGED_UPDATE_COPY: &str =
    "This installation is managed by your system package manager (.deb / .rpm). \
     Download and install the updated package from the release page instead of running \
     an in-app self-update.";

/// State of the in-window Check for Updates modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateModalState {
    Hidden,
    Checking,
    UpToDate {
        current: String,
    },
    Ahead {
        current: String,
        latest: String,
    },
    Available {
        info: UpdateCheckResult,
        self_update_supported: bool,
    },
    Updating {
        target_version: String,
    },
    Error {
        message: String,
    },
}

/// Events driving `UpdateModalState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateEvent {
    OpenAndCheck,
    CheckSucceeded(UpdateCheckResult),
    CheckFailed(String),
    ConfirmUpdate,
    UpdateSucceeded,
    UpdateFailed(String),
    Retry,
    Close,
}

/// Side effect requested by a state transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateAction {
    None,
    CheckLatest,
    RunSelfUpdate(Vec<&'static str>),
}

impl UpdateModalState {
    /// Whether any modal overlay is currently visible.
    pub fn is_visible(&self) -> bool {
        !matches!(self, Self::Hidden)
    }

    /// Advance the modal state machine with self-update allowed.
    pub fn transition(self, event: UpdateEvent) -> (Self, UpdateAction) {
        self.transition_with_policy(event, true)
    }

    /// Advance the modal state machine without performing any I/O or subprocess calls.
    pub fn transition_with_policy(
        self,
        event: UpdateEvent,
        self_update_supported: bool,
    ) -> (Self, UpdateAction) {
        match (self, event) {
            (
                Self::Hidden
                | Self::UpToDate { .. }
                | Self::Ahead { .. }
                | Self::Available { .. }
                | Self::Error { .. },
                UpdateEvent::OpenAndCheck,
            ) => (Self::Checking, UpdateAction::CheckLatest),
            (Self::Error { .. }, UpdateEvent::Retry) => (Self::Checking, UpdateAction::CheckLatest),
            (Self::Checking, UpdateEvent::CheckSucceeded(info)) => match info.relation {
                UpdateRelation::Outdated => (
                    Self::Available {
                        info,
                        self_update_supported,
                    },
                    UpdateAction::None,
                ),
                UpdateRelation::UpToDate => (
                    Self::UpToDate {
                        current: info.current_version,
                    },
                    UpdateAction::None,
                ),
                UpdateRelation::Ahead => (
                    Self::Ahead {
                        current: info.current_version,
                        latest: info.latest_version,
                    },
                    UpdateAction::None,
                ),
            },
            (Self::Checking, UpdateEvent::CheckFailed(message)) => {
                (Self::Error { message }, UpdateAction::None)
            }
            (
                Self::Available {
                    info,
                    self_update_supported: state_supported,
                },
                UpdateEvent::ConfirmUpdate,
            ) => {
                if self_update_supported && state_supported {
                    (
                        Self::Updating {
                            target_version: info.latest_version,
                        },
                        UpdateAction::RunSelfUpdate(vec!["self-update"]),
                    )
                } else {
                    (
                        Self::Available {
                            info,
                            self_update_supported: state_supported,
                        },
                        UpdateAction::None,
                    )
                }
            }
            (Self::Updating { .. }, UpdateEvent::UpdateSucceeded) => {
                (Self::Hidden, UpdateAction::None)
            }
            (Self::Updating { .. }, UpdateEvent::UpdateFailed(message)) => {
                (Self::Error { message }, UpdateAction::None)
            }
            // Do not allow dismissing the modal while binaries are actively being replaced.
            (state @ Self::Updating { .. }, UpdateEvent::Close) => (state, UpdateAction::None),
            (_, UpdateEvent::Close) => (Self::Hidden, UpdateAction::None),
            (state, _) => (state, UpdateAction::None),
        }
    }
}

/// Trim and truncate GitHub release notes cleanly to `max_chars` characters.
pub fn truncate_release_notes(notes: &str, max_chars: usize) -> String {
    let cleaned: String = notes
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    if cleaned.is_empty() {
        return "No release notes provided.".to_string();
    }

    let char_count = cleaned.chars().count();
    if char_count <= max_chars {
        return cleaned;
    }

    let cutoff: String = cleaned.chars().take(max_chars).collect();
    format!("{}…", cutoff.trim_end())
}
