//! Which values make sense (spec §5.2 cfg-07).

use crate::config::schema::Settings;
use crate::error::FieldError;
use crate::exit::is_pin_hash;
use crate::maintenance::next_fire;
use crate::nav::allowlist::Allowlist;
use chrono::Utc;
use url::Url;

/// Severity levels that `log_level` can have (spec §6).
const VALID_LOG_LEVELS: &[&str] = &["debug", "info", "warning", "error", "critical"];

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

/// Every setting whose value makes no sense. The address is checked at start, with the device's
/// name in it. `monitor` is not checked here: only the platform knows its screens.
pub fn validate(cfg: &Settings) -> Vec<FieldError> {
    let mut errors: Vec<FieldError> = Vec::new();
    if !(0.5..=3.0).contains(&cfg.content.zoom) {
        errors.push(FieldError::new(
            "zoom",
            "out of range [0.5, 3.0]",
            cfg.content.zoom.to_string(),
        ));
    }
    for pattern in Allowlist::new(&cfg.content.allowlist, "").invalid_patterns() {
        errors.push(FieldError::new(
            "allowlist",
            "must be web addresses, such as https://example.com/*",
            pattern,
        ));
    }
    if !VALID_LOG_LEVELS
        .iter()
        .any(|lvl| lvl.eq_ignore_ascii_case(&cfg.logging.level))
    {
        errors.push(FieldError::new(
            "log_level",
            format!("must be one of {VALID_LOG_LEVELS:?}"),
            cfg.logging.level.clone(),
        ));
    }
    if cfg
        .input
        .pin_hash
        .as_deref()
        .is_some_and(|h| !is_pin_hash(h))
    {
        let reason = "is not what `kioskctl hash-pin` prints";
        errors.push(FieldError::new("pin_hash", reason, ""));
    }
    let maintenance = &cfg.maintenance;
    let can_come = |time: &str, zone: &str| next_fire(time, Some(zone), Utc::now()).is_some();
    for (field, time) in [
        ("nightly_reload", &maintenance.nightly_reload),
        ("restart_app", &maintenance.restart_app),
    ] {
        if let Some(time) = time.as_deref().filter(|time| !can_come(time, "UTC")) {
            errors.push(FieldError::new(
                field,
                "must be a time, such as 03:00",
                time,
            ));
        }
    }
    if let Some(zone) = maintenance.timezone.as_deref() {
        if !can_come("12:00", zone) {
            let reason = "must be a time zone, such as Europe/Berlin";
            errors.push(FieldError::new("timezone", reason, zone));
        }
    }
    errors.extend(
        web_address(
            "connectivity_check_url",
            &cfg.network.connectivity_check_url,
        )
        .err(),
    );
    let taps = u64::from(cfg.input.exit_taps);
    for (field, value, lo, hi, zero_is_off) in [
        (
            "cursor_autohide_seconds",
            cfg.display.cursor_autohide_seconds,
            1,
            3600,
            true,
        ),
        (
            "screensaver_seconds",
            cfg.display.screensaver_seconds,
            10,
            86_400,
            true,
        ),
        ("exit_taps", taps, 3, 10, false),
        ("probe_online_s", cfg.network.probe_online_s, 5, 3600, false),
        (
            "probe_offline_s",
            cfg.network.probe_offline_s,
            5,
            3600,
            false,
        ),
        (
            "max_webview_mem_mb",
            cfg.maintenance.max_webview_mem_mb,
            256,
            8192,
            true,
        ),
        (
            "health_sample_s",
            cfg.logging.health_sample_s,
            10,
            3600,
            false,
        ),
        ("log_max_mb", cfg.logging.max_mb, 5, 1024, false),
    ] {
        if !(lo..=hi).contains(&value) && !(zero_is_off && value == 0) {
            let off = if zero_is_off { "0 (off) or " } else { "" };
            let reason = format!("must be {off}between {lo} and {hi}");
            errors.push(FieldError::new(field, reason, value.to_string()));
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use crate::config::parse;

    #[test]
    fn values_must_be_in_range() {
        for (name, good, bad) in [
            ("zoom", &["0.5", "3"][..], &["0.4", "3.1"][..]),
            ("cursor_autohide_seconds", &["0", "3600"], &["3601"]),
            (
                "screensaver_seconds",
                &["0", "10", "86400"],
                &["9", "86401"],
            ),
            ("exit_taps", &["3", "10"], &["0", "2", "11"]),
            ("probe_online_s", &["5", "3600"], &["0", "4", "3601"]),
            ("probe_offline_s", &["5", "3600"], &["0", "4", "3601"]),
            (
                "max_webview_mem_mb",
                &["0", "256", "8192"],
                &["255", "8193"],
            ),
            ("health_sample_s", &["10", "3600"], &["0", "9", "3601"]),
            ("log_max_mb", &["5", "1024"], &["0", "4", "1025"]),
            ("log_level", &["debug", "INFO", "critical"], &["loud"]),
            ("allowlist", &["https://a.test/*"], &["cdn.example.com/*"]),
            ("monitor", &["0", "9"], &[]),
        ] {
            for value in good {
                let errors = parse(&format!("{name} = {value}")).errors;
                assert_eq!(errors, [], "{name} = {value}");
            }
            for value in bad {
                let errors = parse(&format!("{name} = {value}")).errors;
                assert_eq!(errors.len(), 1, "{name} = {value}");
                assert_eq!(errors[0].field, name);
                assert!(errors[0].to_string().contains(value), "{}", errors[0]);
            }
        }
    }
}
