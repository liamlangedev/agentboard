//! Error type shared by CLI, GUI and runner. Every variant maps to a stable
//! process exit code (see `exit_code`) so scripts and Hermes can react.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum AbError {
    /// Invalid user input (bad id format, empty title, unknown enum value...).
    #[error("invalid input: {0}")]
    Invalid(String),
    #[error("not found: {0}")]
    NotFound(String),
    /// Optimistic concurrency / state conflict (version mismatch, active run exists,
    /// transition not allowed from the current state).
    #[error("conflict: {0}")]
    Conflict(String),
    /// The action needs an explicit user approval / human actor.
    #[error("approval required: {0}")]
    ApprovalRequired(String),
    /// Something in the environment is missing or broken (git, tmux, bwrap, cage probe...).
    #[error("environment: {0}")]
    Environment(String),
    #[error("database: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

pub type AbResult<T> = Result<T, AbError>;

impl AbError {
    /// Stable exit codes, documented in docs/cli.md.
    pub fn exit_code(&self) -> i32 {
        match self {
            AbError::Other(_) => 1,
            AbError::Invalid(_) => 2,
            AbError::NotFound(_) => 3,
            AbError::Conflict(_) => 4,
            AbError::ApprovalRequired(_) => 5,
            AbError::Environment(_) => 6,
            AbError::Db(_) => 7,
            AbError::Io(_) => 8,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            AbError::Other(_) => "error",
            AbError::Invalid(_) => "invalid",
            AbError::NotFound(_) => "not_found",
            AbError::Conflict(_) => "conflict",
            AbError::ApprovalRequired(_) => "approval_required",
            AbError::Environment(_) => "environment",
            AbError::Db(_) => "database",
            AbError::Io(_) => "io",
        }
    }
}

impl From<serde_json::Error> for AbError {
    fn from(e: serde_json::Error) -> Self {
        AbError::Other(format!("json: {e}"))
    }
}

#[macro_export]
macro_rules! invalid {
    ($($t:tt)*) => { $crate::error::AbError::Invalid(format!($($t)*)) };
}
#[macro_export]
macro_rules! conflict {
    ($($t:tt)*) => { $crate::error::AbError::Conflict(format!($($t)*)) };
}
#[macro_export]
macro_rules! envfail {
    ($($t:tt)*) => { $crate::error::AbError::Environment(format!($($t)*)) };
}
