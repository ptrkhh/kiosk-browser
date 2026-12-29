//! Linux functional-gate primitives.
//!
//! Scenario tests are ignored by default because they need a compositor and
//! release artifacts. The helpers are deliberately stdlib-heavy: the smoke
//! gate must not pull the kiosk-main dependency graph into its test binary.

pub mod compositor;
pub mod httpd;
pub mod preflight;
pub mod spool;

use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvError {
    Missing(&'static str),
    Empty(&'static str),
    NotExecutable(PathBuf),
    Io(String),
}

impl From<std::io::Error> for EnvError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}
