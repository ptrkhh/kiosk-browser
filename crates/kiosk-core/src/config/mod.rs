//! Configuration subsystem (spec §5): `kiosk.ini` plus the optional `kiosk-config.json`
//! next to it. Both are read once, at start.

pub mod bootstrap;
pub mod schema;
pub mod validate;

use crate::error::ConfigError;
use crate::identity::{expand_device_id_template, is_opaque_guid};
use schema::RemoteConfig;

pub struct ConfigManager {
    bootstrap: bootstrap::BootstrapConfig,
    device_id: String,
    current: RemoteConfig,
}

impl ConfigManager {
    /// `local`: the bytes of `kiosk-config.json`, or `None` when the folder has none; the
    /// kiosk then runs with the defaults and the `[bootstrap]` url. A file that is there but
    /// wrong is an error, never a fallback: the defaults are not the rules it asks for.
    /// Also returns the warnings to log.
    pub fn load(
        bootstrap: bootstrap::BootstrapConfig,
        device_id: String,
        local: Option<&[u8]>,
    ) -> Result<(ConfigManager, Vec<String>), ConfigError> {
        let mut current = match local {
            None => RemoteConfig::default(),
            Some(bytes) => {
                // Notepad can put a byte order mark in front.
                let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
                serde_json::from_slice(bytes).map_err(|e| ConfigError::Parse(e.to_string()))?
            }
        };
        let mut warnings = validate::validate(&current)?;
        validate::clamp_effective(&mut current);
        warnings.extend(Self::identity_warnings(&current, &device_id));
        let manager = ConfigManager {
            bootstrap,
            device_id,
            current,
        };
        if manager.current.content.url.is_some() {
            validate::web_address("content.url", &manager.home_url())
                .map_err(|e| ConfigError::Invalid { errors: vec![e] })?;
        }
        Ok((manager, warnings))
    }

    /// The URL to navigate to: `content.url` with `{device_id}` expanded, or the
    /// `[bootstrap]` url when the config supplies none (spec cfg-05).
    pub fn home_url(&self) -> String {
        match self.current.content.url.as_deref() {
            Some(url) => expand_device_id_template(url, &self.device_id),
            None => self.bootstrap.bootstrap_url.clone(),
        }
    }

    pub fn current(&self) -> &RemoteConfig {
        &self.current
    }

    /// The operator's own label for this version of the file. It only shows up in the logs.
    pub fn revision(&self) -> Option<i64> {
        self.current.revision
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn bootstrap(&self) -> &bootstrap::BootstrapConfig {
        &self.bootstrap
    }

    /// cfg-09: templating with an opaque machine GUID makes fleet triage painful.
    fn identity_warnings(config: &RemoteConfig, device_id: &str) -> Vec<String> {
        let mut w = Vec::new();
        let uses_template = config
            .content
            .url
            .as_deref()
            .is_some_and(|u| u.contains("{device_id}"));
        if uses_template && is_opaque_guid(device_id) {
            w.push(format!(
                "content.url uses {{device_id}} but it resolves to an opaque GUID ({device_id}) \
                 — set [kiosk] device_id to a human-readable name"
            ));
        }
        w
    }
}

#[cfg(test)]
mod manager_tests {
    use super::*;

    fn bootstrap() -> bootstrap::BootstrapConfig {
        bootstrap::BootstrapConfig::parse(
            "[kiosk]\nconfig_url = https://example.com/c.json\nsite = hq\nproject_id = proj\n\
             credential = cred.json\n[bootstrap]\nurl = https://boot.example.com/\n",
        )
        .unwrap()
    }

    fn load(file: Option<&[u8]>) -> Result<(ConfigManager, Vec<String>), ConfigError> {
        ConfigManager::load(bootstrap(), "lobby-01".to_string(), file)
    }

    #[test]
    fn no_file_uses_the_bootstrap_url() {
        let (m, warnings) = load(None).unwrap();
        assert_eq!(m.home_url(), "https://boot.example.com/");
        assert_eq!(m.revision(), None);
        assert!(warnings.is_empty(), "got {warnings:?}");
    }

    #[test]
    fn a_file_sets_the_site() {
        let (m, _) = load(Some(br#"{"content":{"url":"https://a.test/{device_id}"}}"#)).unwrap();
        assert_eq!(m.home_url(), "https://a.test/lobby-01");
    }

    #[test]
    fn a_file_without_a_url_uses_the_bootstrap_url() {
        let (m, _) = load(Some(br#"{"content":{"zoom":1.5}}"#)).unwrap();
        assert_eq!(m.home_url(), "https://boot.example.com/");
        assert_eq!(m.current().content.zoom, 1.5);
    }

    /// The usual typos: the safe page names them, instead of a black screen or a site that
    /// is blocked for no visible reason.
    #[test]
    fn addresses_without_a_scheme_are_refused() {
        for (field, file) in [
            ("content.url", r#"{"content":{"url":"www.example.com"}}"#),
            (
                "content.allowlist",
                r#"{"content":{"allowlist":["https://a.test/*","cdn.example.com/*"]}}"#,
            ),
        ] {
            let error = load(Some(file.as_bytes())).err().unwrap().to_string();
            assert!(error.contains(field), "{error}");
            assert!(error.contains("example.com"), "{error}");
        }
        assert!(load(Some(
            br#"{"content":{"url":"https://{device_id}.a.test/"}}"#
        ))
        .is_ok());
    }

    /// Windows Notepad can put one in front of the text.
    #[test]
    fn a_byte_order_mark_is_accepted() {
        let file = [
            b"\xEF\xBB\xBF".as_slice(),
            br#"{"content":{"url":"https://a.test/"}}"#,
        ]
        .concat();
        assert_eq!(load(Some(&file)).unwrap().0.home_url(), "https://a.test/");
    }

    #[test]
    fn a_typo_is_an_error_with_its_line() {
        let e = load(Some(b"{\"content\":{")).err().unwrap().to_string();
        assert!(e.contains("line 1"), "got {e}");
    }

    #[test]
    fn an_out_of_range_value_is_an_error_that_names_the_field() {
        let e = load(Some(br#"{"content":{"zoom":9}}"#))
            .err()
            .unwrap()
            .to_string();
        assert!(e.contains("content.zoom"), "got {e}");
    }

    /// Kiosks set up before 0.2.0 have a file made for the online settings.
    #[test]
    fn a_signed_file_from_an_old_kiosk_still_loads() {
        let (m, warnings) = load(Some(
            br#"{"sig":"ed25519:x","device_id":"other","revision":7,
                 "content":{"url":"https://a.test/"},"network":{"config_poll_s":0}}"#,
        ))
        .unwrap();
        assert_eq!(m.home_url(), "https://a.test/");
        assert_eq!(m.revision(), Some(7));
        let all = warnings.join("\n");
        for field in ["(root).sig", "(root).device_id", "network.config_poll_s"] {
            assert!(all.contains(field), "no warning for {field} in {all}");
        }
    }

    #[test]
    fn a_device_id_in_the_address_that_is_a_guid_warns() {
        let (_, warnings) = ConfigManager::load(
            bootstrap(),
            "3f2504e0-4f89-11d3-9a0c-0305e82c3301".to_string(),
            Some(br#"{"content":{"url":"https://a.test/{device_id}"}}"#),
        )
        .unwrap();
        assert!(warnings.iter().any(|w| w.contains("opaque GUID")));
    }

    /// The files we ship must work as they are: no errors, no warnings, no Google key.
    #[test]
    fn the_shipped_templates_load() {
        let ini = include_str!("../../../../dist-template/kiosk.ini");
        let settings = include_bytes!("../../../../dist-template/kiosk-config.json");
        let bootstrap = bootstrap::BootstrapConfig::parse(ini).unwrap();
        assert_eq!(bootstrap.credential, None);
        assert_eq!(bootstrap.exit_gesture, None);

        let (manager, warnings) =
            ConfigManager::load(bootstrap, "device".to_string(), Some(settings)).unwrap();
        assert_eq!(warnings, Vec::<String>::new());
        assert_eq!(manager.home_url(), "https://example.com/");
    }
}
