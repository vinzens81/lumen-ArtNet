use std::fmt;

use lumen_domain::DomainError;

/// Why a use case failed. The web adapter maps these to HTTP status codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppError {
    /// The requested object does not exist (or does not belong to the given project).
    NotFound(String),
    /// The action conflicts with the current state, e.g. a universe is still in use.
    Conflict(String),
    /// The input is invalid; one message per problem.
    Invalid(Vec<String>),
    /// The setup is locked for this client: it has to enter the PIN first.
    Locked(String),
    /// Something outside failed, e.g. the database.
    Internal(String),
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    pub fn not_found(message: impl Into<String>) -> Self {
        AppError::NotFound(message.into())
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        AppError::Conflict(message.into())
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        AppError::Invalid(vec![message.into()])
    }

    pub fn internal(message: impl fmt::Display) -> Self {
        AppError::Internal(message.to_string())
    }

    /// The text shown to the user.
    pub fn message(&self) -> String {
        match self {
            AppError::NotFound(m) | AppError::Conflict(m) | AppError::Locked(m) | AppError::Internal(m) => m.clone(),
            AppError::Invalid(errors) => errors.join("; "),
        }
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for AppError {}

impl From<DomainError> for AppError {
    fn from(error: DomainError) -> Self {
        AppError::Invalid(error.errors().to_vec())
    }
}

impl From<serde_json::Error> for AppError {
    fn from(error: serde_json::Error) -> Self {
        AppError::Internal(format!("stored data could not be read: {error}"))
    }
}
