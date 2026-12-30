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
    // Not `/` and `%`: the name can be a part of the path, or encoded already.
    let name = url_encode(device_id)
        .replace("%2F", "/")
        .replace("%25", "%");
    url.replace("{device_id}", &name)
}

/// Minimal query-string percent-encoding (P1-F1 Task 2: `safe.html`'s `?device=&err=`
/// params). No dependency pulls in a full `url`/`urlencoding` crate for two values —
/// unreserved chars (RFC 3986: alnum, `-`, `_`, `.`, `~`) pass through, everything else
/// (including `&`, `=`, `?`, newlines from a multi-line panic message) is `%XX`-encoded,
/// so the receiving page's `URLSearchParams` decodes it back exactly.
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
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
    fn a_name_with_spaces_and_signs_reaches_the_site_whole() {
        let url = expand_device_id_template("https://a.test/?d={device_id}", "Lobby & Bar #2");
        assert_eq!(url, "https://a.test/?d=Lobby%20%26%20Bar%20%232");
        // A part of the path, and a name that somebody encoded already.
        let url = expand_device_id_template("https://a.test/{device_id}", "hq/lobby%202");
        assert_eq!(url, "https://a.test/hq/lobby%202");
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

    #[test]
    fn unreserved_chars_pass_through() {
        assert_eq!(url_encode("device-01_A.B~C"), "device-01_A.B~C");
    }

    #[test]
    fn reserved_and_control_chars_are_percent_encoded() {
        assert_eq!(url_encode("a b&c=d\n"), "a%20b%26c%3Dd%0A");
    }

    /// The 500-char cap the `--safe` path puts on `crash-panic.txt` before encoding
    /// before building its diagnostic URL. Guards the two ways that cap could break `safe.html`:
    /// a cut landing mid-UTF-8 (byte slicing would panic / emit an undecodable
    /// %-sequence — `.chars()` cannot), and unbounded 3x encode expansion.
    #[test]
    fn capped_error_text_stays_valid_utf8_and_bounded() {
        let huge: String = "パニック💥".repeat(10_000);
        let capped: String = huge.chars().take(500).collect();
        assert_eq!(capped.chars().count(), 500);
        // 3 bytes/char worst case, x3 for percent-encoding: comfortably under any
        // browser URL limit, which is the whole point of the cap.
        assert!(url_encode(&capped).len() <= 500 * 4 * 3);
        // Round-trips: every escape is a well-formed %XX of the original bytes.
        assert_eq!(url_encode(&capped).matches('%').count(), capped.len());
    }
}
