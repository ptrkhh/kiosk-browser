use std::path::{Path, PathBuf};

use crate::EnvError;

/// Checks the app under test (`KIOSK_BIN`) before any scenario runs. A missing binary is
/// a runner failure, not a kiosk scenario failure.
pub fn preflight_from_env() -> Result<(), EnvError> {
    preflight(std::env::var_os("KIOSK_BIN").map(PathBuf::from))
}

fn preflight(kiosk_bin: Option<PathBuf>) -> Result<(), EnvError> {
    let path = kiosk_bin.ok_or(EnvError::Missing("KIOSK_BIN"))?;
    if is_executable(&path) {
        Ok(())
    } else {
        Err(EnvError::NotExecutable(path))
    }
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.is_file()
        && std::fs::metadata(path)
            .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_binary_is_reported_before_running_a_scenario() {
        assert_eq!(preflight(None), Err(EnvError::Missing("KIOSK_BIN")));
        let missing = PathBuf::from("/definitely/missing/kiosk-main");
        assert_eq!(
            preflight(Some(missing.clone())),
            Err(EnvError::NotExecutable(missing))
        );
    }
}
