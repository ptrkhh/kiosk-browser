//! Boot wiring (spec §5): read `kiosk.ini` and `kiosk-config.json`, resolve device identity,
//! and derive the driver's `MachineConfig` + first `AppEvent`. Parsing, defaults and
//! validation all live in kiosk-core; this module never reimplements them.

use std::path::Path;

use kiosk_core::app::state::{Event as AppEvent, MachineConfig};
use kiosk_core::config::bootstrap::BootstrapConfig;
use kiosk_core::config::schema::Content;
use kiosk_core::config::ConfigManager;
use kiosk_core::error::ConfigError;

/// Map the effective `content` onto the FSM's static config (spec §3.3).
pub fn machine_config(content: &Content) -> MachineConfig {
    MachineConfig {
        idle_clear: content.clear_data_on_reset,
    }
}

/// A config that resolves a home url boots straight to it; otherwise the machine waits on
/// the video (rule 2). Home is present whenever `content.url` or `[bootstrap] url` is set,
/// which `ConfigManager::home_url()` already resolves.
pub fn boot_event(home_url: &str) -> AppEvent {
    AppEvent::ConfigApplied {
        url: home_url.to_string(),
    }
}

/// The outcome of a boot: the live `ConfigManager`, the FSM config derived from its current
/// content, the first event to feed the driver, and any warnings surfaced along the way
/// (spec §6 `config.applied`).
pub struct Booted {
    pub manager: ConfigManager,
    pub machine_cfg: MachineConfig,
    pub first_event: AppEvent,
    pub warnings: Vec<String>,
}

/// The kiosk's settings, next to `kiosk.ini`.
const SETTINGS_FILE: &str = "kiosk-config.json";

/// `settings`: the bytes of `kiosk-config.json`, if the folder has one. `machine_id` is used
/// when the ini leaves `device_id` empty.
pub fn boot(
    ini_text: &str,
    settings: Option<&[u8]>,
    machine_id: Option<&str>,
) -> Result<Booted, String> {
    let ini_error = |e: ConfigError| format!("kiosk.ini: {e}");
    let bootstrap = BootstrapConfig::parse(ini_text).map_err(ini_error)?;
    let device_id =
        kiosk_core::identity::effective_device_id(bootstrap.device_id.as_deref(), machine_id)
            .map_err(ini_error)?;
    let (manager, warnings) = ConfigManager::load(bootstrap, device_id, settings)
        .map_err(|e| format!("{SETTINGS_FILE}: {e}"))?;
    let machine_cfg = machine_config(&manager.current().content);
    let first_event = boot_event(&manager.home_url());
    Ok(Booted {
        manager,
        machine_cfg,
        first_event,
        warnings,
    })
}

/// Never aborts the process. With an error the safe page is shown, on a config that has
/// whatever `kiosk.ini` still gives: the device's name, the key for the logs, the staff exit.
pub fn load(ini_path: &Path, machine_id: Option<&str>) -> (Booted, Option<String>) {
    let unreadable = |path: &Path, e| format!("cannot read {} ({e})", path.display());
    let ini = std::fs::read_to_string(ini_path).map_err(|e| unreadable(ini_path, e));
    let settings_path = ini_path.with_file_name(SETTINGS_FILE);
    let settings = match std::fs::read(&settings_path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(unreadable(&settings_path, e)),
    };
    let booted = ini
        .clone()
        .and_then(|ini| boot(&ini, settings?.as_deref(), machine_id));
    match booted {
        Ok(booted) => (booted, None),
        Err(error) => {
            let ini_alone = ini.and_then(|ini| boot(&ini, None, machine_id));
            (
                ini_alone.unwrap_or_else(|_| safe_boot(machine_id)),
                Some(error),
            )
        }
    }
}

fn safe_boot(machine_id: Option<&str>) -> Booted {
    let device_id = machine_id
        .map(str::trim)
        .filter(|id| !id.is_empty() && !id.chars().any(|c| matches!(c, '\r' | '\n')))
        .unwrap_or("unknown");
    let ini = format!("[kiosk]\ndevice_id = {device_id}\n[bootstrap]\nurl = {APP_SAFE_URL}\n");
    boot(&ini, None, None).expect("built-in safe config is valid")
}

const APP_SAFE_URL: &str = "http://tauri.localhost/safe.html";

#[cfg(test)]
mod tests {
    use super::*;

    const INI: &str = "[kiosk]\ndevice_id = lobby-01\n[bootstrap]\nurl = https://site.test/\n";

    /// `load` on a folder with these files.
    fn load_folder(ini: &str, settings: Option<&str>) -> (Booted, Option<String>) {
        let dir = tempfile::tempdir().unwrap();
        let ini_path = dir.path().join("kiosk.ini");
        std::fs::write(&ini_path, ini).unwrap();
        if let Some(settings) = settings {
            std::fs::write(dir.path().join("kiosk-config.json"), settings).unwrap();
        }
        load(&ini_path, Some("machine-01"))
    }

    #[test]
    fn machine_config_maps_the_clear_flag() {
        for clear_data_on_reset in [true, false] {
            let content = Content {
                clear_data_on_reset,
                ..Content::default()
            };
            assert_eq!(machine_config(&content).idle_clear, clear_data_on_reset);
        }
    }

    #[test]
    fn without_a_settings_file_the_bootstrap_url_opens() {
        let (booted, error) = load_folder(INI, None);
        assert_eq!(error, None);
        let url = "https://site.test/".to_string();
        assert_eq!(booted.first_event, AppEvent::ConfigApplied { url });
    }

    #[test]
    fn the_folders_file_is_used() {
        let (booted, error) = load_folder(INI, Some(r#"{"content":{"url":"https://file.test/"}}"#));
        assert_eq!(error, None);
        assert_eq!(booted.manager.home_url(), "https://file.test/");
    }

    /// The site matters more than the logs.
    #[test]
    fn a_key_that_cannot_be_used_does_not_stop_the_site() {
        let ini = INI.replace("[kiosk]", "[kiosk]\ncredential = missing.json");
        assert_eq!(load_folder(&ini, None).1, None);
    }

    /// Running on with the defaults would open the kiosk under rules nobody asked for.
    #[test]
    fn a_broken_settings_file_is_an_error_that_names_the_file() {
        for (settings, names) in [
            (r#"{"content":{"#, "line 1"),
            (r#"{"content":{"zoom":9}}"#, "content.zoom"),
        ] {
            let (booted, error) = load_folder(INI, Some(settings));
            let error = error.expect("an error");
            assert!(error.contains("kiosk-config.json"), "{error}");
            assert!(error.contains(names), "{error}");
            // The rest of `kiosk.ini` still counts, so the error can reach Google's logs.
            assert_eq!(booted.manager.device_id(), "lobby-01");
        }
    }

    #[test]
    fn a_broken_or_missing_ini_is_an_error_and_the_device_still_has_a_name() {
        let (booted, error) = load_folder("not ini", None);
        assert!(error.unwrap().contains("kiosk.ini: "));
        assert_eq!(booted.manager.device_id(), "machine-01");

        let dir = tempfile::tempdir().unwrap();
        let (_, error) = load(&dir.path().join("kiosk.ini"), None);
        assert!(error.unwrap().contains("cannot read"));
    }

    /// Both shipped sample configs leave `device_id` empty.
    #[test]
    fn an_empty_device_id_falls_back_to_the_machine_id() {
        let ini = INI.replace("lobby-01", "");
        let booted = boot(&ini, None, Some("machine-1")).expect("boot ok");
        assert_eq!(booted.manager.device_id(), "machine-1");
        assert!(boot(&ini, None, None).is_err(), "no id at all");
    }
}
