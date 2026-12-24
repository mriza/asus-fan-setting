use thiserror::Error;

/// Domain and I/O errors returned by `asus-fan-core`.
#[derive(Debug, Error)]
pub enum AsusFanError {
    #[error("{0}")]
    HwmonNotFound(String),

    #[error("{0}")]
    InvalidCurve(String),

    #[error("{0}")]
    InvalidMode(String),

    #[error("{0}")]
    AlreadyInitialized(String),

    #[error("{0}")]
    NotInitialized(String),

    #[error("{0}")]
    FactoryResetRefused(String),

    #[error("{0}")]
    StateError(String),

    #[error("{0}")]
    PrivilegeError(String),

    #[error("{0}")]
    UpdateFailed(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
