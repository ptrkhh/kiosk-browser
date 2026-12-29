//! The settings (spec §5): `kiosk.ini`, read once at start.

pub mod schema;
pub mod validate;

use std::collections::HashSet;

use serde_json::Value;

use crate::error::FieldError;
use schema::Settings;

pub struct Parsed {
    /// Every setting without an error; the others keep their default. With an error the site must
    /// not open, but the safe page still needs the device's name, the logs and the staff exit.
    pub settings: Settings,
    pub errors: Vec<FieldError>,
    pub warnings: Vec<String>,
}

/// One `name = value` per line. `;` and `#` start a comment, and a `[heading]` has no meaning: it
/// only groups lines for the reader. An empty value is the default.
pub fn parse(text: &str) -> Parsed {
    // The defaults also say which names there are, and what kind of value each has.
    let defaults = match serde_json::to_value(Settings::default()) {
        Ok(Value::Object(defaults)) => defaults,
        other => unreachable!("settings are an object, not {other:?}"),
    };
    let read = |values| serde_json::from_value::<Settings>(Value::Object(values));
    let mut values = defaults.clone();
    let mut names = HashSet::new();
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());

    // Notepad can put a byte order mark in front.
    for (index, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = without_comment(line);
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        // Errors about a line do not quote it: it can be the one with the PIN's hash.
        let Some((name, text)) = line.split_once('=') else {
            let line = format!("line {}", index + 1);
            errors.push(FieldError::new(line, "is not `name = value`", ""));
            continue;
        };
        let (name, text) = (name.trim(), without_quotes(text.trim()));
        let Some(default) = defaults.get(name) else {
            warnings.push(format!("unknown setting {name} (ignored)"));
            continue;
        };
        if !names.insert(name) {
            errors.push(FieldError::new(name, "is in the file twice", ""));
            continue;
        }
        if text.is_empty() {
            continue;
        }
        let value = value_like(default, text).and_then(|value| {
            let mut values = values.clone();
            values.insert(name.to_string(), value);
            read(values.clone()).map_err(|e| e.to_string())?;
            Ok(values)
        });
        match value {
            Ok(with_it) => values = with_it,
            Err(reason) => errors.push(FieldError::new(name, reason, text)),
        }
    }

    let known = "every value was read before";
    let out_of_range = validate::validate(&read(values.clone()).expect(known));
    for error in &out_of_range {
        values.insert(error.field.clone(), defaults[&error.field].clone());
    }
    errors.extend(out_of_range);
    Parsed {
        settings: read(values).expect(known),
        errors,
        warnings,
    }
}

/// `text` as the kind of value that `default` is.
fn value_like(default: &Value, text: &str) -> Result<Value, String> {
    match default {
        Value::Bool(_) => match text.to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" => Ok(Value::from(true)),
            "false" | "no" | "0" => Ok(Value::from(false)),
            _ => Err("must be true or false".into()),
        },
        Value::Number(n) if n.is_f64() => match text.parse::<f64>() {
            Ok(number) if number.is_finite() => Ok(Value::from(number)),
            _ => Err("must be a number, such as 1.5".into()),
        },
        Value::Number(_) => match text.parse::<u64>() {
            Ok(number) => Ok(Value::from(number)),
            Err(_) => Err("must be a whole number".into()),
        },
        Value::Array(_) => {
            let items = text.split(|c: char| c == ',' || c.is_whitespace());
            Ok(items.filter(|item| !item.is_empty()).collect())
        }
        _ => Ok(Value::from(text)),
    }
}

/// `;` and `#` only start a comment at the start of the line or after a space. Inside a word they
/// belong to the value: `https://app.example.com/#/kiosk`.
fn without_comment(line: &str) -> &str {
    let mut after_space = true;
    for (i, c) in line.char_indices() {
        if after_space && matches!(c, ';' | '#') {
            return line[..i].trim();
        }
        after_space = c.is_whitespace();
    }
    line.trim()
}

fn without_quotes(value: &str) -> &str {
    let inside = value.strip_prefix('"').and_then(|v| v.strip_suffix('"'));
    inside.unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::schema::{GestureRegion, UrlDetail};
    use super::*;

    fn good(text: &str) -> Settings {
        let parsed = parse(text);
        assert_eq!(parsed.errors, [], "{text}");
        assert_eq!(parsed.warnings, Vec::<String>::new(), "{text}");
        parsed.settings
    }

    /// The names of the settings with an error.
    fn wrong(text: &str) -> Vec<String> {
        parse(text).errors.into_iter().map(|e| e.field).collect()
    }

    #[test]
    fn an_empty_file_gives_the_defaults() {
        assert_eq!(good(""), Settings::default());
    }

    #[test]
    fn every_kind_of_value_is_read() {
        let s = good(
            "url = https://a.test/?device={device_id}\n\
             zoom = 1.5\nmonitor = 1\nclear_data_on_reset = no\nkeep_awake = Yes\ncamera = true\n\
             allowlist = https://a.test/*, https://b.test/* https://c.test/*\n\
             exit_corner = bottom-right\nexit_taps=5\nlog_url_detail = full\nnightly_reload = 03:00\n\
             device_id = 12\n",
        );
        assert_eq!(s.device.url, "https://a.test/?device={device_id}");
        assert_eq!(s.device.device_id.as_deref(), Some("12"));
        assert_eq!(s.content.zoom, 1.5);
        assert_eq!(s.display.monitor, 1);
        assert!(!s.content.clear_data_on_reset);
        assert!(s.display.keep_awake);
        assert!(s.content.permissions.camera);
        assert_eq!(
            s.content.allowlist,
            ["https://a.test/*", "https://b.test/*", "https://c.test/*"]
        );
        assert_eq!(s.input.exit_corner, GestureRegion::BottomRight);
        assert_eq!(s.input.exit_taps, 5);
        assert_eq!(s.logging.url_detail, UrlDetail::Full);
        assert_eq!(s.maintenance.nightly_reload.as_deref(), Some("03:00"));
    }

    /// A whole number is also fine where a fraction is allowed.
    #[test]
    fn zoom_can_be_a_whole_number() {
        assert_eq!(good("zoom = 2").content.zoom, 2.0);
    }

    #[test]
    fn headings_have_no_meaning() {
        let s = good("[display]\nzoom = 2\n[anything] ; at all\nmonitor = 1\n");
        assert_eq!((s.content.zoom, s.display.monitor), (2.0, 1));
    }

    /// Notepad and PowerShell add these.
    #[test]
    fn a_file_from_windows_is_read() {
        let s = good("\u{feff}url\t=\t\"https://a.test/\"\r\n\r\nzoom = 2\r\n");
        assert_eq!(s.device.url, "https://a.test/");
        assert_eq!(s.content.zoom, 2.0);
    }

    #[test]
    fn a_comment_starts_a_line_or_follows_a_space() {
        let s =
            good("; url = https://no.test/\n# this neither\nurl = https://a.test/#/k;1 ; home\n");
        assert_eq!(s.device.url, "https://a.test/#/k;1");
        assert_eq!(good("site = ; nothing\n").device.site, "kiosk");
    }

    #[test]
    fn the_pin_hash_is_read_whole() {
        let hash = "$argon2id$v=19$m=65536,t=3,p=4$c2FsdA$aGFzaA";
        let s = good(&format!("pin_hash = {hash}\n"));
        assert_eq!(s.input.pin_hash.as_deref(), Some(hash));
    }

    #[test]
    fn an_empty_value_is_the_default() {
        let names = serde_json::to_value(Settings::default()).unwrap();
        let empty: Vec<String> = names
            .as_object()
            .unwrap()
            .keys()
            .map(|name| format!("{name} ="))
            .collect();
        assert_eq!(good(&empty.join("\n")), Settings::default());
    }

    #[test]
    fn a_wrong_value_is_an_error_that_names_the_setting() {
        for (line, field) in [
            ("keep_awake = maybe", "keep_awake"),
            ("monitor = -1", "monitor"),
            ("zoom = big", "zoom"),
            ("zoom = NaN", "zoom"),
            ("exit_taps = 300", "exit_taps"),
            ("exit_corner = middle", "exit_corner"),
            ("idle_reset_seconds = 1.5", "idle_reset_seconds"),
            ("just words", "line 1"),
        ] {
            assert_eq!(wrong(line), [field], "{line}");
        }
    }

    /// A wrong value must not reach the app: the safe page would get the zoom of 900 %.
    #[test]
    fn every_error_is_found_at_once_and_the_rest_still_counts() {
        let parsed =
            parse("zoom = 9\nlog_max_mb = 0\nnonsense\ndevice_id = lobby\npin_hash = $h\n");
        let fields: Vec<_> = parsed.errors.iter().map(|e| e.field.as_str()).collect();
        assert_eq!(fields, ["line 3", "zoom", "log_max_mb"]);
        assert_eq!(parsed.settings.content.zoom, 1.0);
        assert_eq!(parsed.settings.logging.max_mb, 50);
        assert_eq!(parsed.settings.device.device_id.as_deref(), Some("lobby"));
        assert_eq!(parsed.settings.input.pin_hash.as_deref(), Some("$h"));
    }

    #[test]
    fn a_setting_that_is_there_twice_is_an_error() {
        assert_eq!(wrong("zoom = 1\n[x]\nzoom = 2\n"), ["zoom"]);
    }

    /// The error is on the screen and in the logs.
    #[test]
    fn no_error_shows_the_pin_hash() {
        for text in [
            "pin_hash $argon2id$x",
            "pin_hash = $argon2id$x\npin_hash = $argon2id$x",
        ] {
            let errors = parse(text).errors;
            assert_eq!(errors.len(), 1, "{text}");
            assert!(!errors[0].to_string().contains("argon2id"), "{errors:?}");
        }
    }

    /// From before 0.2.0. The address and the PIN still count, and the log names the rest.
    #[test]
    fn an_old_file_still_opens_the_site() {
        let parsed = parse(
            "[kiosk]\nconfig_url = https://x.test/c.json\nregion = hq\n[bootstrap]\n\
             url = https://a.test/\n[exit_gesture]\npin_hash = $h\ntaps = 7\nregion = top-left\n",
        );
        assert_eq!(parsed.errors, []);
        assert_eq!(parsed.settings.device.url, "https://a.test/");
        assert_eq!(parsed.settings.input.pin_hash.as_deref(), Some("$h"));
        let warnings = parsed.warnings.join("\n");
        for name in ["config_url", "region", "taps"] {
            assert!(warnings.contains(name), "{name}: {warnings}");
        }
    }

    /// The file we ship must work as it is, and so must every line in it that is switched off.
    #[test]
    fn the_shipped_file_loads() {
        let text = include_str!("../../../../dist-template/kiosk.ini");
        assert_eq!(good(text).device.url, "https://example.com/");
        let all: String = text
            .lines()
            .map(|line| {
                line.strip_prefix(';')
                    .filter(|l| !l.starts_with(' '))
                    .unwrap_or(line)
            })
            .collect::<Vec<_>>()
            .join("\n");
        let all = good(&all);
        assert!(all.input.pin_hash.is_some() && !all.content.allowlist.is_empty());
    }
}
