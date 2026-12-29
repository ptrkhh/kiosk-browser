//! `kiosk.ini` — the per-device config written at install time (spec §5.1). Only
//! `[bootstrap] url` is required.

use crate::error::{ConfigError, FieldError};

/// The staff exit (spec cfg-12). `input.exit_gesture` in `kiosk-config.json` wins over it;
/// absent in both, the exit gesture is DISABLED.
#[derive(Debug, Clone, PartialEq)]
pub struct BootstrapExitGesture {
    pub pin_hash: String,
    pub taps: u8,
    pub region: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BootstrapConfig {
    /// `None` when the ini value is empty → caller resolves the machine id.
    pub device_id: Option<String>,
    pub site: String,
    /// `None` when empty → falls back to `site` (spec §6 TEL-04).
    pub region: Option<String>,
    /// The Google Cloud project; `None` means the one in the key file.
    pub project_id: Option<String>,
    /// The Google key's file name, next to `kiosk.ini`. Without it logs stay on the device.
    pub credential: Option<String>,
    pub startup_grace_s: u64,
    pub healthy_run_s: u64,
    /// MVP-only escape hatch for devices that do not preserve the credential DACL.
    /// Secure default: false.
    pub allow_insecure_credential_permissions: bool,
    /// `[bootstrap] url` — the home URL unless `kiosk-config.json` has a `content.url`.
    pub bootstrap_url: String,
    pub exit_gesture: Option<BootstrapExitGesture>,
}

/// Strip a trailing `;`/`#` inline comment and surrounding whitespace from a raw
/// ini value. `rust-ini`'s inline-comment support is an off-by-default cargo
/// feature, so the raw value we get back still carries any trailing comment —
/// and the spec's kiosk.ini puts comments after values (spec §5.1). We therefore
/// normalize explicitly, applying the standard ini rule:
///
/// A `;`/`#` opens a comment ONLY at the start of the value or when preceded by
/// whitespace. One embedded mid-token is literal content — otherwise a URL
/// fragment (`https://app.example.com/#/kiosk`) would be silently truncated, and
/// `bootstrap_url` is exactly the value this parser exists to read.
fn clean(raw: &str) -> String {
    // Start-of-value behaves like "preceded by whitespace".
    let mut prev_is_ws = true;
    for (i, c) in raw.char_indices() {
        if prev_is_ws && matches!(c, ';' | '#') {
            return raw[..i].trim().to_string();
        }
        prev_is_ws = c.is_whitespace();
    }
    raw.trim().to_string()
}

fn required(v: Option<&str>, field: &str, errors: &mut Vec<FieldError>) -> Option<String> {
    match v.map(clean).filter(|s| !s.is_empty()) {
        Some(s) => Some(s),
        None => {
            errors.push(FieldError::new(
                field,
                "required field is missing or empty",
                "",
            ));
            None
        }
    }
}

fn optional(v: Option<&str>) -> Option<String> {
    v.map(clean).filter(|s| !s.is_empty())
}

fn number<T: std::str::FromStr>(
    v: Option<&str>,
    field: &str,
    default: T,
    errors: &mut Vec<FieldError>,
) -> T {
    match optional(v) {
        None => default,
        Some(s) => match s.parse::<T>() {
            Ok(n) => n,
            Err(_) => {
                errors.push(FieldError::new(field, "not a valid number", &s));
                default
            }
        },
    }
}

impl BootstrapConfig {
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        // Notepad can put a byte order mark in front.
        let ini = ini::Ini::load_from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|e| ConfigError::Parse(format!("kiosk.ini: {e}")))?;
        let mut errors: Vec<FieldError> = Vec::new();

        let k = ini.section(Some("kiosk"));
        let get = |key: &str| k.and_then(|s| s.get(key));

        let startup_grace_s = number(
            get("startup_grace_s"),
            "kiosk.startup_grace_s",
            90u64,
            &mut errors,
        );
        let healthy_run_s = number(
            get("healthy_run_s"),
            "kiosk.healthy_run_s",
            120u64,
            &mut errors,
        );

        let allow_insecure_credential_permissions =
            match optional(get("allow_insecure_credential_permissions")) {
                None => false,
                Some(s) => match s.to_ascii_lowercase().as_str() {
                    "true" | "1" | "yes" => true,
                    "false" | "0" | "no" => false,
                    _ => {
                        errors.push(FieldError::new(
                            "kiosk.allow_insecure_credential_permissions",
                            "not a boolean",
                            &s,
                        ));
                        false
                    }
                },
            };

        let bootstrap_url = required(
            ini.section(Some("bootstrap")).and_then(|s| s.get("url")),
            "bootstrap.url",
            &mut errors,
        );

        if let Some(url) = &bootstrap_url {
            errors.extend(super::validate::web_address("bootstrap.url", url).err());
        }

        let exit_gesture = ini.section(Some("exit_gesture")).and_then(|s| {
            let pin_hash = optional(s.get("pin_hash"))?;
            let taps = number(s.get("taps"), "exit_gesture.taps", 7u8, &mut errors);
            let region = optional(s.get("region")).unwrap_or_else(|| "top-left".to_string());
            Some(BootstrapExitGesture {
                pin_hash,
                taps,
                region,
            })
        });

        if !errors.is_empty() {
            return Err(ConfigError::Invalid { errors });
        }

        Ok(BootstrapConfig {
            device_id: optional(get("device_id")),
            site: optional(get("site")).unwrap_or_else(|| "kiosk".to_string()),
            region: optional(get("region")),
            project_id: optional(get("project_id")),
            credential: optional(get("credential")),
            startup_grace_s,
            healthy_run_s,
            allow_insecure_credential_permissions,
            bootstrap_url: bootstrap_url.expect("checked above"),
            exit_gesture,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
[kiosk]
config_url    = https://storage.googleapis.com/kiosk/devices/lobby-01.json
device_id     =                       ; empty -> auto (machine GUID / machine-id / Android ID)
site          = jakarta-hq
region        =                       ; optional
project_id    = my-gcp-project
credential    = kiosk-credential.json
startup_grace_s = 90
healthy_run_s   = 120

[bootstrap]
url = https://app.example.com/kiosk   ; home URL until remote config arrives

[exit_gesture]
pin_hash = $argon2id$v=19$m=65536,t=3,p=4$c2FsdA$aGFzaA
taps     = 7
region   = top-left
"#;

    #[test]
    fn parses_full_ini_and_strips_inline_comments() {
        let c = BootstrapConfig::parse(FULL).expect("must parse");
        // Empty value with a trailing comment must be None, NOT the comment text.
        assert_eq!(c.device_id, None);
        assert_eq!(c.region, None);
        assert_eq!(c.site, "jakarta-hq");
        assert_eq!(c.project_id.as_deref(), Some("my-gcp-project"));
        assert_eq!(c.credential.as_deref(), Some("kiosk-credential.json"));
        assert_eq!(c.startup_grace_s, 90);
        assert_eq!(c.healthy_run_s, 120);
        // Trailing comment must not leak into the URL.
        assert_eq!(c.bootstrap_url, "https://app.example.com/kiosk");
        let g = c.exit_gesture.expect("exit gesture present");
        assert_eq!(g.pin_hash, "$argon2id$v=19$m=65536,t=3,p=4$c2FsdA$aGFzaA");
        assert_eq!(g.taps, 7);
        assert_eq!(g.region, "top-left");
    }

    #[test]
    fn insecure_credential_permission_bypass_defaults_false() {
        let c = BootstrapConfig::parse(FULL).expect("must parse");
        assert!(!c.allow_insecure_credential_permissions);
    }

    #[test]
    fn parses_insecure_credential_permission_bypass() {
        let text = FULL.replace(
            "healthy_run_s   = 120",
            "healthy_run_s   = 120\nallow_insecure_credential_permissions = true",
        );
        let c = BootstrapConfig::parse(&text).expect("must parse");
        assert!(c.allow_insecure_credential_permissions);
    }

    #[test]
    fn applies_defaults_for_optional_watchdog_fields() {
        let ini = r#"
[kiosk]
config_url = https://example.com/c.json
site = s
project_id = p
credential = cred.json

[bootstrap]
url = https://app.example.com/
"#;
        let c = BootstrapConfig::parse(ini).expect("must parse");
        assert_eq!(c.startup_grace_s, 90);
        assert_eq!(c.healthy_run_s, 120);
        assert_eq!(
            c.exit_gesture, None,
            "no [exit_gesture] section => disabled"
        );
    }

    #[test]
    fn only_the_url_is_required() {
        let c = BootstrapConfig::parse("[bootstrap]\nurl = https://a.test/\n").unwrap();
        assert_eq!(c.bootstrap_url, "https://a.test/");
        assert_eq!(c.site, "kiosk");
        assert_eq!(c.project_id, None);
        assert_eq!(c.credential, None);
    }

    /// Kiosks set up before 0.2.0 still have the address of their online settings.
    #[test]
    fn an_old_ini_still_loads() {
        assert!(FULL.contains("config_url"));
        assert!(BootstrapConfig::parse(FULL).is_ok());
    }

    /// The usual typo. Without this check the screen would just stay black.
    #[test]
    fn a_url_that_is_not_a_web_address_is_rejected() {
        for url in [
            "example.com",
            "htps://example.com/",
            "file:///etc/passwd",
            "https://",
        ] {
            let err = BootstrapConfig::parse(&format!("[bootstrap]\nurl = {url}\n"));
            assert!(
                err.as_ref()
                    .is_err_and(|e| e.to_string().contains("bootstrap.url")),
                "{url}: {err:?}"
            );
        }
    }

    /// Windows Notepad can put one in front of the text.
    #[test]
    fn a_byte_order_mark_is_accepted() {
        let ini = "\u{feff}[kiosk]\ndevice_id = lobby\n[bootstrap]\nurl = https://e/\n";
        let c = BootstrapConfig::parse(ini).unwrap();
        assert_eq!(c.device_id.as_deref(), Some("lobby"));
    }

    #[test]
    fn missing_bootstrap_url_is_rejected() {
        let ini = "[kiosk]\nconfig_url = https://e/c.json\nsite = s\nproject_id = p\ncredential = c.json\n";
        let err = BootstrapConfig::parse(ini).expect_err("must reject");
        match err {
            ConfigError::Invalid { errors } => {
                assert!(errors.iter().any(|e| e.field == "bootstrap.url"));
            }
            other => panic!("expected Invalid, got {other:?}"),
        }
    }

    #[test]
    fn non_numeric_grace_value_is_a_field_error() {
        let ini = r#"
[kiosk]
config_url = https://e/c.json
site = s
project_id = p
credential = c.json
startup_grace_s = ninety

[bootstrap]
url = https://app.example.com/
"#;
        let err = BootstrapConfig::parse(ini).expect_err("must reject");
        match err {
            ConfigError::Invalid { errors } => {
                let e = errors
                    .iter()
                    .find(|e| e.field == "kiosk.startup_grace_s")
                    .expect("field error present");
                assert_eq!(e.value, "ninety");
            }
            other => panic!("expected Invalid, got {other:?}"),
        }
    }

    fn url_in_ini(value: &str) -> String {
        let ini = format!("[bootstrap]\nurl = {value}\n");
        BootstrapConfig::parse(&ini).unwrap().bootstrap_url
    }

    #[test]
    fn url_fragment_is_not_mistaken_for_an_inline_comment() {
        // No comment anywhere on the line: a `#` with no preceding whitespace is
        // literal value content and must survive verbatim (SPA hash routes).
        let url = "https://app.example.com/#/kiosk";
        assert_eq!(url_in_ini(url), url);
    }

    #[test]
    fn whitespace_preceded_comment_after_a_url_is_still_stripped() {
        assert_eq!(
            url_in_ini("https://app.example.com/k   ; home url"),
            "https://app.example.com/k"
        );
    }

    #[test]
    fn comment_opens_only_at_value_start_or_after_whitespace() {
        // Preceded by whitespace => comment.
        assert_eq!(clean("value ; trailing comment"), "value");
        assert_eq!(clean("value\t# trailing comment"), "value");
        // At the very start of the value => the whole value is a comment.
        assert_eq!(clean("; empty -> auto"), "");
        assert_eq!(clean("   # optional"), "");
        // NOT preceded by whitespace => literal content, kept verbatim.
        assert_eq!(
            clean("https://app.example.com/#/kiosk"),
            "https://app.example.com/#/kiosk"
        );
        assert_eq!(clean("a;b#c"), "a;b#c");
        // Only the comment is removed; the value keeps its own inner punctuation.
        assert_eq!(clean("a#b ; note"), "a#b");
        // Surrounding whitespace is still trimmed (contract unchanged).
        assert_eq!(clean("   spaced   "), "spaced");
    }
}
