//! Device identity (spec §4, cfg-09). The effective device_id is used BOTH as the
//! `{device_id}` URL template value and as the Cloud Logging `device_id` label, so
//! URL identity and log identity are identical by construction.

/// The name in `kiosk.ini`, or the computer's own ID. `None` when there is neither: a kiosk without
/// a name cannot be told apart in the logs, so the caller must not guess.
pub fn effective_device_id(configured: Option<&str>, machine_id: Option<&str>) -> Option<String> {
    [configured, machine_id]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|id| !id.is_empty())
        .map(str::to_string)
}

/// Expand every `{device_id}` placeholder in a URL (spec cfg-09).
pub fn expand_device_id_template(url: &str, device_id: &str) -> String {
    url.replace("{device_id}", device_id)
}

/// True when the id looks like a machine GUID rather than a human-assigned name.
/// Callers warn on this at apply time: an opaque id makes fleet triage painful
/// (spec cfg-09).
pub fn is_opaque_guid(id: &str) -> bool {
    let hex: String = id.chars().filter(|c| *c != '-').collect();
    hex.len() == 32 && hex.chars().all(|c| c.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_id_wins_over_machine_id() {
        let id = effective_device_id(Some("lobby-01"), Some("9f8e7d6c")).unwrap();
        assert_eq!(id, "lobby-01");
    }

    #[test]
    fn falls_back_to_machine_id_when_unconfigured() {
        let id = effective_device_id(None, Some("9f8e7d6c")).unwrap();
        assert_eq!(id, "9f8e7d6c");
    }

    #[test]
    fn blank_configured_id_is_treated_as_unset() {
        let id = effective_device_id(Some("   "), Some("machine-1")).unwrap();
        assert_eq!(id, "machine-1");
    }

    #[test]
    fn there_is_no_id_when_neither_source_has_one() {
        assert_eq!(effective_device_id(None, Some(" ")), None);
    }

    #[test]
    fn expands_every_device_id_placeholder() {
        let url = expand_device_id_template(
            "https://app.example.com/k?device={device_id}&d={device_id}",
            "lobby-01",
        );
        assert_eq!(url, "https://app.example.com/k?device=lobby-01&d=lobby-01");
    }

    #[test]
    fn leaves_url_untouched_when_no_placeholder() {
        let url = expand_device_id_template("https://app.example.com/k", "lobby-01");
        assert_eq!(url, "https://app.example.com/k");
    }

    #[test]
    fn detects_opaque_guids() {
        // Machine GUIDs are opaque: a human cannot tell which kiosk this is.
        assert!(is_opaque_guid("6f9619ff-8b86-d011-b42d-00c04fc964ff"));
        assert!(is_opaque_guid("6F9619FF8B86D011B42D00C04FC964FF"));
        // Human-assigned names are not.
        assert!(!is_opaque_guid("lobby-01"));
        assert!(!is_opaque_guid("jakarta-hq-entrance"));
    }
}
