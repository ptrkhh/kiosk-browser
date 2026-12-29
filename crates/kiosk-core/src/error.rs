//! The single error vocabulary for the config subsystem.

use serde::Serialize;

/// One offending field in a rejected config. The `config.error` telemetry
/// payload carries a list of these (spec §5.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldError {
    pub field: String,
    pub reason: String,
    pub value: String,
}

impl FieldError {
    pub fn new(
        field: impl Into<String>,
        reason: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        FieldError {
            field: field.into(),
            reason: reason.into(),
            value: value.into(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// Whole-document rejection: the config is never applied partially (spec cfg-11).
    #[error("{}", list(.errors))]
    Invalid { errors: Vec<FieldError> },
    #[error("unsupported_version: {0}")]
    UnsupportedVersion(u32),
    #[error("{0}")]
    Parse(String),
}

/// The safe page shows this to whoever sets the kiosk up, so it names every field.
fn list(errors: &[FieldError]) -> String {
    let lines: Vec<String> = errors
        .iter()
        .map(|e| format!("{}: {} (got {:?})", e.field, e.reason, e.value))
        .collect();
    lines.join("; ")
}
