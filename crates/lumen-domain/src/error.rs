use std::fmt;

/// Invalid input for a domain object. Contains all errors found, not just the first one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainError {
    errors: Vec<String>,
}

impl DomainError {
    pub fn new(errors: Vec<String>) -> Self {
        Self { errors }
    }

    pub fn single(message: impl Into<String>) -> Self {
        Self { errors: vec![message.into()] }
    }

    pub fn errors(&self) -> &[String] {
        &self.errors
    }
}

impl fmt::Display for DomainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.errors.join("; "))
    }
}

impl std::error::Error for DomainError {}

pub type DomainResult<T> = Result<T, DomainError>;

/// Collects validation errors and finally returns a [`DomainError`].
#[derive(Debug, Default)]
pub struct Validation {
    errors: Vec<String>,
}

impl Validation {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn require(&mut self, condition: bool, message: impl Into<String>) -> &mut Self {
        if !condition {
            self.errors.push(message.into());
        }
        self
    }

    pub fn require_text(&mut self, value: &str, field: &str) -> &mut Self {
        self.require(!value.trim().is_empty(), format!("{field} is missing"))
    }

    pub fn require_range(&mut self, value: i64, min: i64, max: i64, field: &str) -> &mut Self {
        self.require(
            value >= min && value <= max,
            format!("{field} must be between {min} and {max}, was {value}"),
        )
    }

    pub fn add(&mut self, message: impl Into<String>) -> &mut Self {
        self.errors.push(message.into());
        self
    }

    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }

    pub fn finish(&mut self) -> DomainResult<()> {
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(DomainError::new(std::mem::take(&mut self.errors)))
        }
    }
}
