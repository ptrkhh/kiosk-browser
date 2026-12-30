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

/// Old settings whose loss nobody would notice.
const RENAMED: &[(&str, &str)] = &[
    (
        "taps",
        "is called exit_taps now, and the corner is exit_corner",
    ),
    (
        "credential",
        "is gone: call the key's file kiosk-credential.json and delete this line",
    ),
    ("pin_hash", "is gone: write the PIN itself, as pin = 4291"),
    (
        "restart_app",
        "is gone: nightly_reload opens the site again every day",
    ),
    (
        "timezone",
        "is gone: nightly_reload uses the time zone of the device itself",
    ),
];

/// One `name = value` per line. `;` and `#` start a comment. A `[heading]` has no meaning: it only
/// groups lines for the reader. An empty value is the default.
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
        let line = line.trim();
        if line.is_empty() || line.starts_with([';', '#', '[']) {
            continue;
        }
        let (name, text) = line.split_once('=').unwrap_or_default();
        let name = name.trim().to_ascii_lowercase();
        // Not quoted, as the PIN can be in it.
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            let line = format!("line {}", index + 1);
            let reason = "is not `name = value` (names have no spaces and `_`, not `-`)";
            errors.push(FieldError::new(line, reason, ""));
            continue;
        }
        if let Some((_, reason)) = RENAMED.iter().find(|(old, _)| *old == name) {
            errors.push(FieldError::new(name, *reason, ""));
            continue;
        }
        let Some(default) = defaults.get(&name) else {
            warnings.push(format!("unknown setting {name} (ignored)"));
            continue;
        };
        if !names.insert(name.clone()) {
            errors.push(FieldError::new(name, "is in the file twice", ""));
            continue;
        }
        let text = match value_in(text.trim()) {
            Ok(text) => text,
            Err(reason) => {
                errors.push(FieldError::new(name, reason, text.trim()));
                continue;
            }
        };
        if text.is_empty() {
            continue;
        }
        if name == "allowlist"
            && line
                .split_once(" ;")
                .is_some_and(|(_, comment)| comment.trim_start().starts_with("http"))
        {
            let reason = "has an address after ` ;`, where a comment starts: use only a space";
            errors.push(FieldError::new(name, reason, ""));
            continue;
        }
        let value = value_like(default, text).and_then(|value| {
            let mut values = values.clone();
            values.insert(name.clone(), value);
            read(values.clone()).map_err(|e| {
                match e.to_string().split_once("expected one of ") {
                    Some((_, names)) => format!("must be one of {names}"),
                    None => "is too large".to_string(),
                }
            })?;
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
            let items = text.split(|c: char| matches!(c, ',' | ';') || c.is_whitespace());
            let whole = |item: &str| match item.ends_with('/') {
                true => format!("{item}*"), // nobody means the start page alone
                false => item.to_string(),
            };
            Ok(items.filter(|i| !i.is_empty()).map(whole).collect())
        }
        _ => Ok(Value::from(text)),
    }
}

/// `;` only starts a comment at the start or after a space, and `#` only if a space follows too:
/// "Lobby #2" is a name.
fn without_comment(line: &str) -> &str {
    let mut after_space = true;
    for (i, c) in line.char_indices() {
        let before_space = line[i + c.len_utf8()..].starts_with([' ', '\t']);
        if after_space && (c == ';' || c == '#' && before_space) {
            return line[..i].trim();
        }
        after_space = c.is_whitespace();
    }
    line.trim()
}

/// What is after the `=`, without a comment. In quotes everything belongs to the value.
fn value_in(text: &str) -> Result<&str, &'static str> {
    let Some(inside) = text.strip_prefix('"') else {
        return Ok(without_comment(text));
    };
    match inside.split_once('"') {
        Some((value, rest)) if without_comment(rest).is_empty() => Ok(value),
        Some(_) => Err("has text after the closing quote"),
        None => Err("has no closing quote"),
    }
}

#[cfg(test)]
mod tests {
    use super::schema::GestureRegion;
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
    fn the_allowlist_is_read_as_people_write_it() {
        let both = ["https://a.test/*", "https://b.test/*"];
        for list in [
            "https://a.test/* https://b.test/*",
            "https://a.test/*, https://b.test/*",
            "https://a.test/*; https://b.test/*",
            "https://a.test/;https://b.test/ ; the two servers",
        ] {
            let s = good(&format!("allowlist = {list}"));
            assert_eq!(s.content.allowlist, both, "{list}");
        }
        let s = good("allowlist = https://a.test/* ; see https://wiki.test/kiosk");
        assert_eq!(s.content.allowlist, ["https://a.test/*"]);
        // The second one would be a comment, and missing without a word.
        assert_eq!(
            wrong("allowlist = https://a.test/* ; https://b.test/*"),
            ["allowlist"]
        );
    }

    #[test]
    fn a_number_sign_belongs_to_the_value() {
        let s = good("device_id = Lobby #2 ; near the door");
        assert_eq!(s.device.device_id.as_deref(), Some("Lobby #2"));
        assert_eq!(wrong("pin = #4291"), ["pin"]);
        // With a space on both sides it was a comment in every version.
        let s =
            good("idle_reset_seconds = 60 # one minute\npin = 4291 # staff\nsite = # nothing\n");
        assert_eq!(s.content.idle_reset_seconds, 60);
        assert_eq!(s.input.pin.as_deref(), Some("4291"));
        assert_eq!(s.device.site, "kiosk");
    }

    #[test]
    fn every_kind_of_value_is_read() {
        let s = good(
            "url = https://a.test/?device={device_id}\n\
             zoom = 1.5\nmonitor = 1\nclear_data_on_reset = no\nkeep_awake = Yes\ncamera = true\n\
             allowlist = https://a.test/*, https://b.test/* https://c.test/*\n\
             exit_corner = bottom-right\nexit_taps=5\nnightly_reload = 03:00\n\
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
    fn the_pin_keeps_its_zeros() {
        assert_eq!(good("pin = 0042\n").input.pin.as_deref(), Some("0042"));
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
            ("nightly_reload = 3am", "nightly_reload"),
            ("nightly_reload = 25:00", "nightly_reload"),
            ("connectivity_check_url = gstatic", "connectivity_check_url"),
            ("site = \"Lobby", "site"),
            ("site = \"Lobby\" 2", "site"),
        ] {
            assert_eq!(wrong(line), [field], "{line}");
        }
    }

    /// A wrong value must not reach the app: the safe page would get the zoom of 900 %.
    #[test]
    fn every_error_is_found_at_once_and_the_rest_still_counts() {
        let parsed = parse("zoom = 9\nlog_max_mb = 0\nnonsense\ndevice_id = lobby\npin = 4291\n");
        let fields: Vec<_> = parsed.errors.iter().map(|e| e.field.as_str()).collect();
        assert_eq!(fields, ["line 3", "zoom", "log_max_mb"]);
        assert_eq!(parsed.settings.content.zoom, 1.0);
        assert_eq!(parsed.settings.logging.max_mb, 50);
        assert_eq!(parsed.settings.device.device_id.as_deref(), Some("lobby"));
        assert_eq!(parsed.settings.input.pin.as_deref(), Some("4291"));
    }

    /// The PIN pad only has digits, so it would open and refuse every PIN.
    #[test]
    fn a_pin_that_nobody_can_type_is_an_error() {
        for pin in ["42a1", "4 2 9 1", "-4291", "٤٢٩١", "'4291'"] {
            assert_eq!(wrong(&format!("pin = {pin}")), ["pin"], "{pin}");
        }
    }

    #[test]
    fn a_forgotten_equals_sign_is_an_error() {
        for line in ["pin 4291", "pin: 4291"] {
            assert_eq!(wrong(line), ["line 1"], "{line}");
        }
    }

    #[test]
    fn quotes_protect_a_comment_sign() {
        let s = good("site = \"Lobby #2\" ; upstairs\ndevice_id = \"a;b\"\n");
        assert_eq!(s.device.site, "Lobby #2");
        assert_eq!(s.device.device_id.as_deref(), Some("a;b"));
    }

    #[test]
    fn a_name_can_have_capital_letters() {
        assert_eq!(good("Zoom = 2").content.zoom, 2.0);
        assert_eq!(wrong("Zoom = 2\nzoom = 1"), ["zoom"]);
    }

    #[test]
    fn a_setting_that_is_there_twice_is_an_error() {
        assert_eq!(wrong("zoom = 1\n[x]\nzoom = 2\n"), ["zoom"]);
    }

    /// The error is on the screen and in the logs. Two lines can have become one.
    #[test]
    fn no_error_shows_the_pin() {
        for text in [
            "pin 8305",
            "pin: 8305",
            "pin = 8305x",
            "pin = \"8305",
            "pin = \"8305\" x",
            "PIN = 8305 5",
            "pin = 8305\npin = 8305",
            "screensaver_seconds = 300pin = 8305",
            "exit_corner = top-leftPin=8305",
            "log_level = infopin = 8305",
            "allowlist = https://a.test/*Pin = 8305",
            "pin_hash = 8305",
        ] {
            let errors = parse(text).errors;
            assert!(!errors.is_empty(), "{text}");
            let shown: String = errors.iter().map(FieldError::to_string).collect();
            assert!(!shown.contains("8305"), "{shown}");
        }
    }

    /// For people who set a kiosk up, not for programmers.
    #[test]
    fn an_error_says_what_is_allowed() {
        let error = |text| parse(text).errors[0].to_string();
        assert_eq!(
            error("exit_taps = 300"),
            "exit_taps: is too large (got \"300\")"
        );
        let corner = error("exit_corner = middle");
        assert!(
            corner.starts_with("exit_corner: must be one of `top-left`"),
            "{corner}"
        );
    }

    /// From before 0.2.0, and from 0.2.0 itself. The staff exit would move or be gone, the logs would
    /// no longer be sent, and nobody would notice.
    #[test]
    fn an_old_file_says_what_to_change() {
        let parsed = parse(
            "[kiosk]\nconfig_url = https://x.test/c.json\ncredential = my-key.json\n[bootstrap]\n\
             url = https://a.test/\n[exit_gesture]\npin_hash = $x\ntaps = 5\nregion = center\n\
             [maintenance]\nrestart_app = 03:00\ntimezone = Asia/Jakarta\n",
        );
        let errors: Vec<_> = parsed.errors.iter().map(FieldError::to_string).collect();
        assert_eq!(errors.len(), 5, "{errors:?}");
        assert!(errors[0].contains("kiosk-credential.json"), "{errors:?}");
        assert!(errors[1].contains("pin = 4291"), "{errors:?}");
        assert!(errors[2].contains("exit_taps") && errors[2].contains("exit_corner"));
        assert!(errors[3].contains("nightly_reload"), "{errors:?}");
        assert!(errors[4].contains("of the device"), "{errors:?}");
        assert_eq!(parsed.settings.device.url, "https://a.test/");
        assert!(parsed.warnings.join("\n").contains("config_url"));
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
        assert!(all.input.pin.is_some() && !all.content.allowlist.is_empty());
    }

    /// Nobody should have to look a setting up to know that it is there.
    #[test]
    fn the_shipped_file_has_every_setting() {
        let text = include_str!("../../../../dist-template/kiosk.ini");
        let settings = serde_json::to_value(Settings::default()).unwrap();
        for name in settings.as_object().unwrap().keys() {
            let line = format!("{name} = ");
            let count = text
                .lines()
                .filter(|l| l.strip_prefix(';').unwrap_or(l).starts_with(&line))
                .count();
            assert_eq!(count, 1, "{name}");
        }
    }
}
