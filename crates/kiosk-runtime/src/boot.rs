//! Start (spec §5): read `kiosk.ini`, find the device's name, and give the state machine its settings
//! and its first event.

use std::path::Path;

use kiosk_core::app::state::{Event as AppEvent, MachineConfig};
use kiosk_core::config::schema::{Content, Settings};
use kiosk_core::config::{self, validate::web_address};
use kiosk_core::error::FieldError;
use kiosk_core::identity::{effective_device_id, expand_device_id_template, is_opaque_guid};

/// Map the effective `content` onto the FSM's static config (spec §3.3).
pub fn machine_config(content: &Content) -> MachineConfig {
    MachineConfig {
        idle_clear: content.clear_data_on_reset,
    }
}

pub struct Booted {
    pub settings: Settings,
    pub device_id: String,
    pub home_url: String,
    pub machine_cfg: MachineConfig,
    pub first_event: AppEvent,
    /// For the log.
    pub warnings: Vec<String>,
}

const APP_SAFE_URL: &str = "http://tauri.localhost/safe.html";

/// The rules of the site were in a file of their own before 0.2.0.
const OLD_FILE: &str = "kiosk-config.json";

/// `machine_id` is used when `kiosk.ini` leaves `device_id` empty.
fn boot(ini: &str, machine_id: Option<&str>) -> (Booted, Vec<FieldError>) {
    let config::Parsed {
        settings,
        mut errors,
        mut warnings,
    } = config::parse(ini);
    let device_id = effective_device_id(settings.device.device_id.as_deref(), machine_id)
        .unwrap_or_else(|| {
            let reason = "is needed, because this computer has no ID of its own";
            errors.push(FieldError::new("device_id", reason, ""));
            "unknown".to_string()
        });
    let url = &settings.device.url;
    if url.contains("{device_id}") && is_opaque_guid(&device_id) {
        warnings.push(format!(
            "url uses {{device_id}}, but that is the computer's own ID ({device_id}); \
             set device_id to a readable name"
        ));
    }
    let mut home_url = expand_device_id_template(url, &device_id);
    if let Err(error) = web_address("url", &home_url) {
        errors.push(error);
        home_url = APP_SAFE_URL.to_string();
    }
    let booted = Booted {
        machine_cfg: machine_config(&settings.content),
        first_event: AppEvent::ConfigApplied {
            url: home_url.clone(),
        },
        settings,
        device_id,
        home_url,
        warnings,
    };
    (booted, errors)
}

/// Never aborts the process. With an error the safe page is shown, with whatever `kiosk.ini` still
/// gives: the device's name, the logs, the staff exit.
pub fn load(ini_path: &Path, machine_id: Option<&str>) -> (Booted, Option<String>) {
    let ini = std::fs::read_to_string(ini_path);
    let (booted, errors) = boot(ini.as_deref().unwrap_or_default(), machine_id);
    let error = if let Err(e) = ini {
        let hint = match e.kind() {
            std::io::ErrorKind::InvalidData => "; save it as UTF-8",
            _ if ini_path.with_extension("ini.txt").exists() => {
                "; rename kiosk.ini.txt to kiosk.ini (Windows may hide the .txt)"
            }
            _ => "",
        };
        Some(format!("cannot read {} ({e}{hint})", ini_path.display()))
    } else if !errors.is_empty() {
        let errors: Vec<_> = errors.iter().map(FieldError::to_string).collect();
        Some(format!("kiosk.ini: {}", errors.join("; ")))
    } else if ini_path.with_file_name(OLD_FILE).exists() {
        // Ignoring it would open the site under rules that nobody asked for.
        Some(format!(
            "{OLD_FILE} is not used any more: move its settings to kiosk.ini and delete it"
        ))
    } else {
        None
    };
    (booted, error)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INI: &str = "device_id = lobby-01\nurl = https://site.test/\n";

    /// `load` on a folder with this `kiosk.ini`.
    fn load_ini(ini: &str) -> (Booted, Option<String>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kiosk.ini");
        std::fs::write(&path, ini).unwrap();
        load(&path, Some("machine-01"))
    }

    /// Notepad can also save a file as "UTF-16".
    #[test]
    fn a_file_in_another_encoding_says_how_to_save_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kiosk.ini");
        std::fs::write(&path, b"\xff\xfeu\0r\0l\0").unwrap();
        let (_, error) = load(&path, None);
        assert!(error.unwrap().contains("save it as UTF-8"));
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
    fn the_address_opens_with_the_devices_name_in_it() {
        let (booted, error) = load_ini("device_id = lobby\nurl = https://{device_id}.a.test/\n");
        assert_eq!(error, None);
        assert_eq!(booted.home_url, "https://lobby.a.test/");
        let url = booted.home_url;
        assert_eq!(booted.first_event, AppEvent::ConfigApplied { url });
        assert_eq!(booted.warnings, Vec::<String>::new());
    }

    /// The usual typos. Without this check the screen would just stay black.
    #[test]
    fn an_address_that_is_missing_or_wrong_is_an_error() {
        for url in [
            "",
            "example.com",
            "htps://example.com/",
            "file:///etc/passwd",
            "https://",
            "https://https://example.com/", // pasted after the https:// of the shipped file
            "https://example.com/ #home",   // was a comment until 0.2.1
        ] {
            let (_, error) = load_ini(&format!("url = {url}\n"));
            let error = error.expect(url);
            assert!(error.starts_with("kiosk.ini: url: must be"), "{error}");
        }
    }

    /// Running on with the defaults would open the kiosk under rules nobody asked for.
    #[test]
    fn a_wrong_setting_is_an_error_and_the_device_keeps_its_name() {
        let (booted, error) = load_ini(&format!("{INI}zoom = 9\nnonsense\n"));
        let error = error.expect("an error");
        assert!(error.contains("zoom: out of range"), "{error}");
        assert!(error.contains("line 4: "), "{error}");
        assert_eq!(booted.device_id, "lobby-01");
    }

    #[test]
    fn a_missing_file_is_an_error_and_the_device_still_has_a_name() {
        let dir = tempfile::tempdir().unwrap();
        let (booted, error) = load(&dir.path().join("kiosk.ini"), Some("machine-01"));
        assert!(error.unwrap().contains("cannot read"));
        assert_eq!(booted.device_id, "machine-01");
    }

    /// Windows hides the ending, so both look like `kiosk.ini` there.
    #[test]
    fn a_file_with_a_hidden_ending_is_named() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("kiosk.ini.txt"), INI).unwrap();
        let (_, error) = load(&dir.path().join("kiosk.ini"), Some("machine-01"));
        assert!(error.unwrap().contains("rename kiosk.ini.txt to kiosk.ini"));
    }

    #[test]
    fn a_second_settings_file_from_an_older_version_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kiosk.ini");
        std::fs::write(&path, INI).unwrap();
        std::fs::write(dir.path().join("kiosk-config.json"), "{}").unwrap();
        let error = load(&path, None).1.expect("an error");
        assert!(error.contains("move its settings to kiosk.ini"), "{error}");
    }

    #[test]
    fn without_a_name_the_computers_own_id_is_used() {
        let ini = "url = https://a.test/{device_id}\n";
        let (booted, errors) = boot(ini, Some("machine-1"));
        assert_eq!(errors, []);
        assert_eq!(booted.device_id, "machine-1");
        assert_eq!(booted.warnings, Vec::<String>::new());

        let guid = "3f2504e0-4f89-11d3-9a0c-0305e82c3301";
        assert!(boot(ini, Some(guid)).0.warnings[0].contains(guid));
        assert_eq!(boot(ini, None).1[0].field, "device_id", "no id at all");
    }
}
