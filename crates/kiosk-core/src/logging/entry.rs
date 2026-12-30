//! LogEntry construction (spec TEL-02/03/04/08).

use crate::logging::event::{Event, Severity};
use crate::logging::time::TrustedClock;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct EntryContext {
    /// Empty when `kiosk.ini` names none; the key's own project is filled in when sending.
    pub project_id: String,
    pub device_id: String,
    pub site: String,
    pub app_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceLabels {
    pub project_id: String,
    pub node_id: String,
    pub namespace: String,
    pub location: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resource {
    /// Always `generic_node` (spec TEL-04).
    pub r#type: String,
    pub labels: ResourceLabels,
}

/// The Cloud Logging `LogEntry` wire shape.
///
/// `rename_all = "camelCase"` is load-bearing, not cosmetic. proto3 JSON is
/// documented to accept the original proto field names (`log_name`) alongside
/// lowerCamelCase (`logName`) — but that was a *belief* about someone else's
/// server that nothing here had verified, and if it is wrong then every batch is
/// rejected and nothing ships. lowerCamelCase is the canonical spelling Google's
/// own examples and discovery document use, so it retires the risk without a live
/// API call.
///
/// `resource.labels` keys are deliberately NOT renamed: they are literal map keys
/// in the `generic_node` monitored-resource descriptor (`project_id`, `node_id`,
/// `namespace`, `location`), not proto fields.
///
/// **This is also the spool's on-disk format.** `spool.rs::max_seq_on_disk` scans
/// raw lines for the insertId field by NAME — if that name and this rename ever
/// disagree, the seq self-heal silently returns 0 and reopens the insertId
/// collision hole. It reads `insertId` (and still accepts the old `insert_id`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub log_name: String,
    pub resource: Resource,
    pub labels: Map<String, Value>,
    pub severity: Severity,
    /// `None` when trusted time was not established at creation (spec TEL-02).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    /// Cloud Logging's ONLY dedup key. Assigned once, reused verbatim on retry.
    pub insert_id: String,
    pub json_payload: Map<String, Value>,
}

pub fn log_name(project_id: &str) -> String {
    format!("projects/{project_id}/logs/kiosk")
}

impl LogEntry {
    pub fn new(
        event: Event,
        ctx: &EntryContext,
        seq: u64,
        clock: &TrustedClock,
        mut fields: Map<String, Value>,
    ) -> LogEntry {
        let mut labels = Map::new();
        labels.insert("app_version".into(), Value::from(ctx.app_version.clone()));
        labels.insert("device_id".into(), Value::from(ctx.device_id.clone()));
        labels.insert("site".into(), Value::from(ctx.site.clone()));

        fields.insert("event".into(), Value::from(event.name()));
        // The raw device clock is preserved even when it is wrong — it is the
        // evidence that tells an operator the device's clock is broken.
        fields.insert(
            "device_ts_raw".into(),
            Value::from(chrono::Utc::now().to_rfc3339()),
        );

        LogEntry {
            log_name: log_name(&ctx.project_id),
            resource: Resource {
                r#type: "generic_node".into(),
                labels: ResourceLabels {
                    project_id: ctx.project_id.clone(),
                    node_id: ctx.device_id.clone(),
                    namespace: ctx.site.clone(),
                    location: ctx.site.clone(),
                },
            },
            labels,
            severity: event.severity(),
            timestamp: clock.trusted_utc().map(|t| t.to_rfc3339()),
            insert_id: format!("{}-{}", ctx.device_id, seq),
            json_payload: fields,
        }
    }
}

/// The server of a URL, for the log, and a hash of the whole (spec TEL-08). Tokens and names are in
/// the rest of it, and `nav.blocked` fires exactly when a URL is most likely to carry one. The hash
/// tells repeated blocks of the same URL apart.
pub fn redact_url(raw: &str) -> (String, String) {
    use sha2::{Digest, Sha256};

    let hash = hex8(&Sha256::digest(raw.as_bytes()));
    let server = url::Url::parse(raw)
        .ok()
        .and_then(|u| Some(format!("{}://{}", u.scheme(), u.host_str()?)));
    (server.unwrap_or_else(|| "<unparseable>".into()), hash)
}

fn hex8(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take(4)
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> EntryContext {
        EntryContext {
            project_id: "proj".into(),
            device_id: "lobby-01".into(),
            site: "hq".into(),
            app_version: "0.1.0+abc1234".into(),
        }
    }

    fn established_clock() -> TrustedClock {
        let c = TrustedClock::new();
        c.observe_http_date("Sun, 12 Jul 2026 08:30:00 GMT")
            .unwrap();
        c
    }

    #[test]
    fn entry_carries_the_generic_node_resource_with_schema_keys_only() {
        let e = LogEntry::new(Event::AppStart, &ctx(), 1, &established_clock(), Map::new());
        assert_eq!(e.log_name, "projects/proj/logs/kiosk");
        assert_eq!(e.resource.r#type, "generic_node");
        assert_eq!(e.resource.labels.project_id, "proj");
        assert_eq!(e.resource.labels.node_id, "lobby-01");
        assert_eq!(e.resource.labels.namespace, "hq");
        assert_eq!(e.resource.labels.location, "hq");
    }

    #[test]
    fn non_schema_identity_goes_in_entry_labels() {
        let e = LogEntry::new(Event::AppStart, &ctx(), 1, &established_clock(), Map::new());
        assert_eq!(e.labels.get("app_version").unwrap(), "0.1.0+abc1234");
        assert_eq!(e.labels.get("device_id").unwrap(), "lobby-01");
        assert_eq!(e.labels.get("site").unwrap(), "hq");
    }

    #[test]
    fn insert_id_is_device_id_and_seq() {
        let e = LogEntry::new(Event::AppStart, &ctx(), 7, &established_clock(), Map::new());
        assert_eq!(e.insert_id, "lobby-01-7");
    }

    #[test]
    fn severity_and_event_name_come_from_the_taxonomy() {
        let e = LogEntry::new(
            Event::WatchdogSafeMode,
            &ctx(),
            1,
            &established_clock(),
            Map::new(),
        );
        assert_eq!(e.severity, Severity::Critical);
        assert_eq!(e.json_payload.get("event").unwrap(), "watchdog.safe_mode");
    }

    #[test]
    fn timestamp_is_omitted_when_trusted_time_is_not_established() {
        // spec TEL-02: do not guess. Logging assigns receive time instead.
        let e = LogEntry::new(Event::AppStart, &ctx(), 1, &TrustedClock::new(), Map::new());
        assert_eq!(e.timestamp, None);
    }

    #[test]
    fn timestamp_is_rfc3339_when_trusted_time_is_established() {
        let e = LogEntry::new(Event::AppStart, &ctx(), 1, &established_clock(), Map::new());
        let ts = e.timestamp.expect("established clock => timestamp");
        chrono::DateTime::parse_from_rfc3339(&ts).expect("must be RFC3339");
    }

    #[test]
    fn raw_device_clock_is_preserved_for_forensics() {
        let e = LogEntry::new(Event::AppStart, &ctx(), 1, &established_clock(), Map::new());
        let raw = e
            .json_payload
            .get("device_ts_raw")
            .unwrap()
            .as_str()
            .unwrap();
        chrono::DateTime::parse_from_rfc3339(raw).expect("device_ts_raw must be RFC3339");
    }

    #[test]
    fn custom_fields_land_in_the_json_payload() {
        let mut f = Map::new();
        f.insert("exit_code".into(), Value::from(86));
        let e = LogEntry::new(Event::WatchdogRestart, &ctx(), 1, &established_clock(), f);
        assert_eq!(e.json_payload.get("exit_code").unwrap(), 86);
    }

    #[test]
    fn entry_round_trips_through_json_for_the_spool() {
        let e = LogEntry::new(Event::AppStart, &ctx(), 3, &established_clock(), Map::new());
        let text = serde_json::to_string(&e).unwrap();
        let back: LogEntry = serde_json::from_str(&text).unwrap();
        assert_eq!(
            back.insert_id, e.insert_id,
            "insertId MUST survive the spool byte-identically (TEL-03)"
        );
        assert_eq!(back.severity, e.severity);
        assert_eq!(back.timestamp, e.timestamp);
    }

    /// The wire shape is the CANONICAL lowerCamelCase, asserted exactly.
    ///
    /// This used to be checked with an "either spelling is fine" assertion, which
    /// is a tell that nobody was sure which one Cloud Logging accepts. It is also
    /// the spool's on-disk format, and `spool.rs::max_seq_on_disk` scans raw lines
    /// for `insertId` by name — so a rename that silently slipped past would take
    /// the seq self-heal down with it.
    #[test]
    fn the_wire_shape_uses_canonical_lower_camel_case_proto_field_names() {
        let e = LogEntry::new(Event::AppStart, &ctx(), 3, &established_clock(), Map::new());
        let v: Value = serde_json::to_value(&e).unwrap();

        for key in ["logName", "insertId", "jsonPayload"] {
            assert!(v.get(key).is_some(), "missing canonical field `{key}`: {v}");
        }
        for legacy in ["log_name", "insert_id", "json_payload"] {
            assert!(
                v.get(legacy).is_none(),
                "the snake_case spelling `{legacy}` must NOT be on the wire: {v}"
            );
        }
        assert_eq!(v["insertId"], "lobby-01-3");
        assert_eq!(v["logName"], "projects/proj/logs/kiosk");

        // `resource.labels` keys are literal monitored-resource map keys, NOT
        // proto fields — they must stay snake_case.
        let labels = &v["resource"]["labels"];
        for key in ["project_id", "node_id", "namespace", "location"] {
            assert!(
                labels.get(key).is_some(),
                "resource label `{key}` must stay snake_case: {labels}"
            );
        }
        assert_eq!(v["resource"]["type"], "generic_node");
    }

    // --- URL redaction (TEL-08) ---

    #[test]
    fn only_the_server_of_an_address_reaches_the_log() {
        for (raw, shown) in [
            ("https://a.test/k?token=SECRET#frag", "https://a.test"),
            ("https://user:hunter2@a.test/p?x=1", "https://a.test"),
            ("::: not a url :::", "<unparseable>"),
            ("javascript:alert(document.cookie)", "<unparseable>"),
            ("data:text/html,<script></script>", "<unparseable>"),
            ("file:///etc/shadow", "<unparseable>"),
        ] {
            let (server, hash) = redact_url(raw);
            assert_eq!(server, shown, "{raw}");
            assert_eq!(hash.len(), 8);
        }
    }

    #[test]
    fn different_addresses_on_one_server_have_different_hashes() {
        assert_ne!(
            redact_url("https://a.test/p?token=A").1,
            redact_url("https://a.test/p?token=B").1
        );
    }
}
