//! The bundled offline page's video: serving the file, and bounded failure telemetry.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use tauri::http::{header, Response, StatusCode};

use crate::telemetry::Telemetry;

/// Most bytes one range request gets back. WebView2 asks again for the rest; WebKit takes
/// the end of a short answer for the end of the video, so there it gets all it asked for.
const PART_BYTES: u64 = if cfg!(windows) { 1024 * 1024 } else { u64::MAX };

/// Answers one request for the offline video. `range` is the request's `Range` header; the
/// whole file is only read for a player that sends none (or one we do not understand).
pub fn offline_video(path: &Path, range: Option<&str>) -> Response<Vec<u8>> {
    // Absent/unreadable -> 404; offline.html then falls back to its black background.
    read_part(path, range, PART_BYTES).unwrap_or_else(|_| empty(StatusCode::NOT_FOUND))
}

fn empty(status: StatusCode) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = status;
    response
}

fn read_part(path: &Path, range: Option<&str>, limit: u64) -> std::io::Result<Response<Vec<u8>>> {
    let mut file = std::fs::File::open(path)?;
    let total = file.metadata()?.len();
    let mut body = Vec::new();
    let response = Response::builder()
        .header(header::CONTENT_TYPE, "video/mp4")
        .header(header::ACCEPT_RANGES, "bytes");
    let response = match range.and_then(parse_range) {
        Some((start, _)) if start >= total => return Ok(empty(StatusCode::RANGE_NOT_SATISFIABLE)),
        Some((start, last)) => {
            let wanted = last.min(total - 1) - start + 1;
            file.seek(SeekFrom::Start(start))?;
            file.take(wanted.min(limit)).read_to_end(&mut body)?;
            let end = (start + body.len() as u64).saturating_sub(1);
            response.status(StatusCode::PARTIAL_CONTENT).header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{total}"),
            )
        }
        None => {
            file.read_to_end(&mut body)?;
            response
        }
    };
    Ok(response.body(body).expect("valid video response"))
}

/// `bytes=a-` or `bytes=a-b`, as (first, last). Players use no other form.
fn parse_range(range: &str) -> Option<(u64, u64)> {
    let (first, last) = range.strip_prefix("bytes=")?.split_once('-')?;
    let first = first.parse().ok()?;
    let last = match last {
        "" => u64::MAX,
        last => last.parse().ok()?,
    };
    (first <= last).then_some((first, last))
}

pub fn normalize_kind(kind: &str) -> Option<&'static str> {
    match kind {
        "error" => Some("error"),
        "stalled" => Some("stalled"),
        "emptied" => Some("emptied"),
        "play_rejected" => Some("play_rejected"),
        "no_progress" => Some("no_progress"),
        "stall" => Some("stall"),
        _ => None,
    }
}

pub fn sanitize_number(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && *value >= 0.0)
}

#[tauri::command]
pub fn media_error(
    kind: String,
    at: f64,
    ms_since_wrap: Option<f64>,
    telem: tauri::State<Telemetry>,
) {
    let Some(kind) = normalize_kind(&kind) else {
        return;
    };
    telem.media_error(
        kind,
        sanitize_number(Some(at)),
        sanitize_number(ms_since_wrap),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(r: &tauri::http::Response<Vec<u8>>, name: &str) -> String {
        r.headers()[name].to_str().unwrap().to_string()
    }

    #[test]
    fn a_range_request_gets_one_part_and_the_total_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.mp4");
        std::fs::write(&path, b"0123456789").unwrap();
        for (range, limit, body, content_range) in [
            ("bytes=0-", 4, "0123", "bytes 0-3/10"),
            ("bytes=8-", 4, "89", "bytes 8-9/10"),
            ("bytes=5-6", 4, "56", "bytes 5-6/10"),
            ("bytes=2-", u64::MAX, "23456789", "bytes 2-9/10"),
        ] {
            let r = read_part(&path, Some(range), limit).unwrap();
            assert_eq!(r.status(), 206);
            assert_eq!(r.body(), body.as_bytes(), "{range}");
            assert_eq!(header(&r, "content-range"), content_range);
        }
    }

    #[test]
    fn a_request_without_a_usable_range_gets_the_whole_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.mp4");
        std::fs::write(&path, b"0123456789").unwrap();
        for range in [None, Some("bytes=-3"), Some("bytes=7-2"), Some("lines=1-2")] {
            let r = offline_video(&path, range);
            assert_eq!(r.status(), 200, "{range:?}");
            assert_eq!(r.body(), b"0123456789");
            assert_eq!(header(&r, "accept-ranges"), "bytes");
        }
    }

    #[test]
    fn a_range_past_the_end_and_a_missing_file_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.mp4");
        assert_eq!(offline_video(&path, None).status(), 404);
        std::fs::write(&path, b"0123456789").unwrap();
        assert_eq!(offline_video(&path, Some("bytes=10-")).status(), 416);
    }

    #[test]
    fn only_the_enumerated_kinds_are_accepted() {
        for kind in [
            "error",
            "stalled",
            "emptied",
            "play_rejected",
            "no_progress",
            "stall",
        ] {
            assert!(normalize_kind(kind).is_some(), "{kind}");
        }
        assert_eq!(normalize_kind("engine detail"), None);
        assert_eq!(normalize_kind(""), None);
    }

    #[test]
    fn non_finite_or_negative_numbers_become_null() {
        assert_eq!(sanitize_number(Some(f64::NAN)), None);
        assert_eq!(sanitize_number(Some(f64::INFINITY)), None);
        assert_eq!(sanitize_number(Some(-1.0)), None);
        assert_eq!(sanitize_number(Some(12.5)), Some(12.5));
    }
}
