//! Whole-document validation (spec §5.2 cfg-07/cfg-11/cfg-03, RT-08).
//! Any invalid value rejects the ENTIRE config — never a partial apply.

use crate::config::schema::RemoteConfig;
use crate::error::{ConfigError, FieldError};
use crate::nav::allowlist::Allowlist;
use url::Url;

/// The schema MAJOR version this build supports (spec cfg-03).
pub const SCHEMA_MAJOR: u32 = 1;

/// Severity levels recognized by `logging.level` (spec §6).
const VALID_LOG_LEVELS: &[&str] = &["debug", "info", "warning", "error", "critical"];

fn range_u64(value: u64, lo: u64, hi: u64, field: &str, errors: &mut Vec<FieldError>) {
    if value < lo || value > hi {
        errors.push(FieldError::new(
            field,
            format!("out of range [{lo}, {hi}]"),
            value.to_string(),
        ));
    }
}

/// Anything else would leave the screen black, because the site cannot open.
pub fn web_address(field: &str, url: &str) -> Result<(), FieldError> {
    match Url::parse(url) {
        Ok(parsed) if matches!(parsed.scheme(), "http" | "https") => Ok(()),
        _ => Err(FieldError::new(
            field,
            "must be a web address with https:// or http:// in front",
            url,
        )),
    }
}

/// Validate the whole document. `Ok(warnings)` or a rejection carrying EVERY
/// offending field (spec cfg-11: never a partial apply).
pub fn validate(cfg: &RemoteConfig) -> Result<Vec<String>, ConfigError> {
    if cfg.version > SCHEMA_MAJOR {
        return Err(ConfigError::UnsupportedVersion(cfg.version));
    }

    let mut errors: Vec<FieldError> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    // content
    if !(0.5..=3.0).contains(&cfg.content.zoom) {
        errors.push(FieldError::new(
            "content.zoom",
            "out of range [0.5, 3.0]",
            cfg.content.zoom.to_string(),
        ));
    }
    for pattern in Allowlist::new(&cfg.content.allowlist, "").invalid_patterns() {
        errors.push(FieldError::new(
            "content.allowlist",
            "must be a web address, such as https://example.com/*",
            pattern,
        ));
    }

    // display — `display.monitor` is NOT range-validated here. Spec §5.2 says an index
    // beyond the available displays falls back to primary WITH a warning, but that check
    // needs the real display count, and enumerating displays is a per-OS API — forbidden
    // in kiosk-core by the layering rule (spec §4). The platform layer (kiosk-main) knows
    // the topology and performs the fallback + warning. Any index is accepted here.
    range_u64(
        cfg.display.cursor_autohide_seconds,
        0,
        3600,
        "display.cursor_autohide_seconds",
        &mut errors,
    );

    // input
    if let Some(g) = &cfg.input.exit_gesture {
        if !(3..=10).contains(&g.taps) {
            errors.push(FieldError::new(
                "input.exit_gesture.taps",
                "out of range [3, 10]",
                g.taps.to_string(),
            ));
        }
        if g.pin_hash.trim().is_empty() {
            errors.push(FieldError::new(
                "input.exit_gesture.pin_hash",
                "must not be empty when an exit gesture is configured",
                "",
            ));
        }
    }

    // network
    range_u64(
        cfg.network.probe_online_s,
        5,
        3600,
        "network.probe_online_s",
        &mut errors,
    );
    range_u64(
        cfg.network.probe_offline_s,
        5,
        3600,
        "network.probe_offline_s",
        &mut errors,
    );

    // maintenance — {0} ∪ [256, 8192]
    let mem = cfg.maintenance.max_webview_mem_mb;
    if mem != 0 && !(256..=8192).contains(&mem) {
        errors.push(FieldError::new(
            "maintenance.max_webview_mem_mb",
            "must be 0 (off) or within [256, 8192]",
            mem.to_string(),
        ));
    }

    if cfg.display.screensaver_seconds != 0 {
        range_u64(
            cfg.display.screensaver_seconds,
            10,
            86_400,
            "display.screensaver_seconds",
            &mut errors,
        );
    }

    // logging
    range_u64(
        cfg.logging.health_sample_s,
        10,
        3600,
        "logging.health_sample_s",
        &mut errors,
    );
    range_u64(
        cfg.logging.spool_max_mb,
        5,
        1024,
        "logging.spool_max_mb",
        &mut errors,
    );
    if cfg.logging.spool_reserve_high_mb > cfg.logging.spool_max_mb {
        warnings.push(format!(
            "logging.spool_reserve_high_mb ({}) > spool_max_mb ({}) — clamped",
            cfg.logging.spool_reserve_high_mb, cfg.logging.spool_max_mb
        ));
    }
    if !VALID_LOG_LEVELS
        .iter()
        .any(|lvl| lvl.eq_ignore_ascii_case(&cfg.logging.level))
    {
        errors.push(FieldError::new(
            "logging.level",
            format!("must be one of {VALID_LOG_LEVELS:?}"),
            cfg.logging.level.clone(),
        ));
    }

    // unknown fields → warnings (spec §5.2: unknown fields warn, never reject)
    let unknowns: [(&str, &serde_json::Map<String, serde_json::Value>); 7] = [
        ("(root)", &cfg.unknown),
        ("content", &cfg.content.unknown),
        ("display", &cfg.display.unknown),
        ("input", &cfg.input.unknown),
        ("network", &cfg.network.unknown),
        ("maintenance", &cfg.maintenance.unknown),
        ("logging", &cfg.logging.unknown),
    ];
    for (section, map) in unknowns {
        for key in map.keys() {
            warnings.push(format!("unknown field {section}.{key} — ignored"));
        }
    }
    // Nested sections that don't fit the flat (section, map) shape above.
    for key in cfg.content.permissions.unknown.keys() {
        warnings.push(format!("unknown field content.permissions.{key} — ignored"));
    }
    if let Some(g) = &cfg.input.exit_gesture {
        for key in g.unknown.keys() {
            warnings.push(format!("unknown field input.exit_gesture.{key} — ignored"));
        }
    }

    if !errors.is_empty() {
        return Err(ConfigError::Invalid { errors });
    }
    Ok(warnings)
}

/// The one value that is corrected with a warning instead of refused.
pub fn clamp_effective(cfg: &mut RemoteConfig) {
    let logging = &mut cfg.logging;
    logging.spool_reserve_high_mb = logging.spool_reserve_high_mb.min(logging.spool_max_mb);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(json: &str) -> RemoteConfig {
        serde_json::from_str(json).expect("test json must parse")
    }

    #[test]
    fn empty_config_is_valid_with_no_warnings() {
        let warnings = validate(&cfg("{}")).expect("defaults are valid");
        assert!(warnings.is_empty(), "got {warnings:?}");
    }

    #[test]
    fn the_screensaver_is_off_or_starts_after_ten_seconds_to_a_day() {
        for (seconds, ok) in [
            (0, true),
            (9, false),
            (10, true),
            (86_400, true),
            (86_401, false),
        ] {
            let c = cfg(&format!(
                r#"{{"display":{{"screensaver_seconds":{seconds}}}}}"#
            ));
            assert_eq!(validate(&c).is_ok(), ok, "{seconds}");
        }
        assert_eq!(cfg("{}").display.screensaver_seconds, 0);
    }

    #[test]
    fn collects_every_out_of_range_field_in_one_rejection() {
        let c = cfg(r#"{
          "content": { "zoom": 9.0 },
          "network": { "probe_online_s": 1 },
          "logging": { "spool_max_mb": 0, "health_sample_s": 1 }
        }"#);
        let err = validate(&c).expect_err("must reject");
        match err {
            ConfigError::Invalid { errors } => {
                let f: Vec<&str> = errors.iter().map(|e| e.field.as_str()).collect();
                assert!(f.contains(&"content.zoom"), "got {f:?}");
                assert!(f.contains(&"network.probe_online_s"), "got {f:?}");
                assert!(f.contains(&"logging.spool_max_mb"), "got {f:?}");
                assert!(f.contains(&"logging.health_sample_s"), "got {f:?}");
                assert_eq!(errors.len(), 4, "whole-document: all errors at once");
            }
            other => panic!("expected Invalid, got {other:?}"),
        }
    }

    #[test]
    fn max_webview_mem_allows_zero_meaning_off_but_rejects_between() {
        assert!(validate(&cfg(r#"{"maintenance":{"max_webview_mem_mb":0}}"#)).is_ok());
        assert!(validate(&cfg(r#"{"maintenance":{"max_webview_mem_mb":256}}"#)).is_ok());
        assert!(validate(&cfg(r#"{"maintenance":{"max_webview_mem_mb":100}}"#)).is_err());
        assert!(validate(&cfg(r#"{"maintenance":{"max_webview_mem_mb":9000}}"#)).is_err());
    }

    #[test]
    fn restart_app_no_longer_warns_as_unimplemented() {
        let warnings = validate(&cfg(r#"{"maintenance":{"restart_app":"03:30"}}"#))
            .expect("restart_app is now implemented");
        assert!(
            !warnings
                .iter()
                .any(|w| w.contains("maintenance.restart_app")),
            "got {warnings:?}"
        );
    }

    #[test]
    fn exit_gesture_taps_range_is_enforced() {
        let bad = r#"{"input":{"exit_gesture":{"taps":99,"region":"top-left","pin_hash":"$h"}}}"#;
        let err = validate(&cfg(bad)).expect_err("must reject");
        match err {
            ConfigError::Invalid { errors } => {
                assert_eq!(errors[0].field, "input.exit_gesture.taps");
            }
            other => panic!("expected Invalid, got {other:?}"),
        }
    }

    #[test]
    fn future_major_version_is_rejected_as_unsupported() {
        let err = validate(&cfg(r#"{"version":2}"#)).expect_err("must reject");
        match err {
            ConfigError::UnsupportedVersion(v) => assert_eq!(v, 2),
            other => panic!("expected UnsupportedVersion, got {other:?}"),
        }
    }

    #[test]
    fn monitor_never_rejects_topology_is_device_local() {
        // A high index must never reject: kiosk-core cannot know how many displays exist
        // (enumeration is a per-OS API, spec §4), so the "beyond available displays ⇒
        // primary + WARNING" check belongs to the platform layer, not here. Core emits
        // no display.monitor warning at all — a legit dual-head `monitor: 1` must be silent.
        let warnings = validate(&cfg(r#"{"display":{"monitor":9}}"#))
            .expect("monitor must never reject — display topology is device-local");
        assert!(
            !warnings.iter().any(|w| w.contains("display.monitor")),
            "core must not warn on display.monitor; got {warnings:?}"
        );
        let warnings = validate(&cfg(r#"{"display":{"monitor":1}}"#)).expect("valid dual-head");
        assert!(warnings.is_empty(), "got {warnings:?}");
    }

    #[test]
    fn unknown_fields_produce_warnings_not_errors() {
        let warnings = validate(&cfg(r#"{"content":{"future_knob":1},"nonsense":2}"#))
            .expect("unknown fields must not reject");
        assert!(
            warnings.iter().any(|w| w.contains("future_knob")),
            "got {warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.contains("nonsense")),
            "got {warnings:?}"
        );
    }

    /// Configs in the field still have these. They must load, and the operator must hear that
    /// the setting does nothing.
    #[test]
    fn settings_that_were_removed_still_load_and_warn() {
        for (json, field) in [
            (
                r#"{"content":{"frame_allowlist":[],"inject_css":"","inject_js":"x","pdf_view":true}}"#,
                &[
                    "content.frame_allowlist",
                    "content.inject_css",
                    "content.inject_js",
                    "content.pdf_view",
                ][..],
            ),
            (
                r#"{"input":{"allow_context_menu":true,"touch_keyboard":"off"}}"#,
                &["input.allow_context_menu", "input.touch_keyboard"],
            ),
            (
                r#"{"input":{"exit_gesture":{"taps":5,"region":"center","pin_hash":"h","min_len":6,"alphanumeric":true}}}"#,
                &[
                    "input.exit_gesture.min_len",
                    "input.exit_gesture.alphanumeric",
                ],
            ),
        ] {
            let warnings = validate(&cfg(json)).expect("accepted");
            for field in field {
                let expected = format!("unknown field {field} — ignored");
                assert!(warnings.contains(&expected), "{field}: {warnings:?}");
            }
        }
        let plain = r#"{"input":{"exit_gesture":{"taps":5,"region":"center","pin_hash":"h"}}}"#;
        assert_eq!(validate(&cfg(plain)).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn spool_reserve_is_clamped_not_rejected() {
        let mut c = cfg(r#"{"logging":{"spool_max_mb":20,"spool_reserve_high_mb":50}}"#);
        let warnings = validate(&c).expect("clamped, not rejected");
        assert!(warnings.iter().any(|w| w.contains("spool_reserve_high_mb")));
        clamp_effective(&mut c);
        assert_eq!(c.logging.spool_reserve_high_mb, 20);
    }

    // --- Extra scope 1: nested unknown-field capture for Permissions and ExitGesture ---

    #[test]
    fn unknown_field_in_permissions_warns_not_rejects() {
        let warnings = validate(&cfg(r#"{"content":{"permissions":{"midi":true}}}"#))
            .expect("unknown permissions field must not reject");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("content.permissions.midi")),
            "got {warnings:?}"
        );
    }

    #[test]
    fn unknown_field_in_exit_gesture_warns_not_rejects() {
        let json = r#"{"input":{"exit_gesture":{
            "taps": 5, "region": "top-left", "pin_hash": "$h", "cooldown_ms": 500
        }}}"#;
        let warnings = validate(&cfg(json)).expect("unknown exit_gesture field must not reject");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("input.exit_gesture.cooldown_ms")),
            "got {warnings:?}"
        );
    }

    // --- Extra scope 2: logging.level validation ---

    #[test]
    fn bad_logging_level_is_rejected() {
        let err = validate(&cfg(r#"{"logging":{"level":"OOPS"}}"#)).expect_err("must reject");
        match err {
            ConfigError::Invalid { errors } => {
                let f: Vec<&str> = errors.iter().map(|e| e.field.as_str()).collect();
                assert!(f.contains(&"logging.level"), "got {f:?}");
            }
            other => panic!("expected Invalid, got {other:?}"),
        }
    }

    #[test]
    fn each_valid_logging_level_is_accepted() {
        for level in ["debug", "info", "warning", "error", "critical"] {
            let json = format!(r#"{{"logging":{{"level":"{level}"}}}}"#);
            validate(&cfg(&json)).unwrap_or_else(|e| {
                panic!("level {level:?} should be valid, got {e:?}");
            });
        }
    }

    /// The error page is gone, but configs in the field still ask for it.
    #[test]
    fn a_config_that_asks_for_the_error_page_loads_and_warns() {
        let json = r#"{"content":{"fallback":"error_page","error_max_retries":3}}"#;
        let warnings = validate(&cfg(json)).expect("accepted");
        for field in ["content.fallback", "content.error_max_retries"] {
            let expected = format!("unknown field {field} — ignored");
            assert!(warnings.contains(&expected), "{field}: {warnings:?}");
        }
    }
}
