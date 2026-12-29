use std::fmt;

/// A setting with a problem, for whoever sets the kiosk up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldError {
    pub field: String,
    pub reason: String,
    /// Empty when there is none to show, or when it is secret.
    pub value: String,
}

impl FieldError {
    pub fn new(
        field: impl Into<String>,
        reason: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        let mut value = value.into();
        // Errors are on the screen and in the logs. Two lines can have become one.
        if value.contains("$argon2") {
            value.clear();
        }
        FieldError {
            field: field.into(),
            reason: reason.into(),
            value,
        }
    }
}

impl fmt::Display for FieldError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}: {}", self.field, self.reason)?;
        if !self.value.is_empty() {
            write!(f, " (got {:?})", self.value)?;
        }
        Ok(())
    }
}
