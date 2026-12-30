//! Which values make sense (spec §5.2 cfg-07).

use crate::config::schema::Settings;
use crate::error::{may_have_pin, FieldError};
use crate::maintenance::next_fire;
use crate::nav::allowlist::Allowlist;
use chrono::Utc;
use url::Url;

/// Severity levels that `log_level` can have (spec §6).
const VALID_LOG_LEVELS: &[&str] = &["debug", "info", "warning", "error", "critical"];

/// Anything else would leave the screen black, because the site cannot open.
pub fn web_address(field: &str, url: &str) -> Result<(), FieldError> {
    match Url::parse(url) {
        // `https://https://a.test/` is a server called "https".
        Ok(parsed)
            if matches!(parsed.scheme(), "http" | "https")
                && !matches!(parsed.host_str(), Some("http" | "https"))
                && !url.contains(" #") =>
        {
            Ok(())
        }
        _ => Err(FieldError::new(
            field,
            "must be a web address with https:// or http:// in front, once, and only `;` starts a comment",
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
    let hide = cfg.content.allowlist.iter().any(|item| may_have_pin(item));
    for pattern in Allowlist::new(&cfg.content.allowlist, "").invalid_patterns() {
        errors.push(FieldError::new(
            "allowlist",
            "must be web addresses, such as https://example.com/*",
            if hide { "" } else { pattern },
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
    if let Some(pin) = &cfg.input.pin {
        if !pin.bytes().all(|b| b.is_ascii_digit()) {
            errors.push(FieldError::new(
                "pin",
                "must be digits only, such as 4291",
                "",
            ));
        }
    }
    if let Some(time) = &cfg.maintenance.nightly_reload {
        if next_fire(time, Utc, Utc::now()).is_none() {
            let reason = "must be a time, such as 03:00";
            errors.push(FieldError::new("nightly_reload", reason, time));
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
            "idle_reset_seconds",
            cfg.content.idle_reset_seconds,
            10,
            31_536_000, // a year
            true,
        ),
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
        (
            "max_webview_mem_mb",
            cfg.maintenance.max_webview_mem_mb,
            256,
            8192,
            true,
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
            ("idle_reset_seconds", &["0", "10", "604800"], &["3"]),
            ("exit_taps", &["3", "10"], &["0", "2", "11"]),
            (
                "max_webview_mem_mb",
                &["0", "256", "8192"],
                &["255", "8193"],
            ),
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
