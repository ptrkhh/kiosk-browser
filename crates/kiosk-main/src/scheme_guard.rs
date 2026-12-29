//! External-scheme and download blocking (P1-D2b Task 3, spec §3.6 H2 / §7).
//!
//! `NavigationStarting` (guarded by `crate::nav`) never fires for external URI
//! schemes (`mailto:`, `tel:`, `ms-settings:`, ...) — WebView2 raises
//! `LaunchingExternalUriScheme` instead, a wholly separate event on a wholly separate
//! args type with its own `Cancel`. Downloads are the other P1 block class that lives
//! outside the `NavigationStarting` guard's reach, so they are handled here rather than
//! bolted onto `nav.rs`, which is already large.
//!
//! Every pure decision below is a LOCAL policy helper (membership / a bool), never a
//! reimplementation of `kiosk_core::nav::decide` — that matcher owns main-frame
//! navigation verdicts exclusively; this module's business is the events `decide`
//! never sees.

use crate::nav_policy::SharedNavPolicy;
use crate::telemetry::Telemetry;

/// Bare scheme (no trailing colon — the caller strips it, matching the P1-C
/// carry-forward convention `kiosk_core::nav::scheme` already uses), ASCII-case-
/// insensitive membership in the operator's `scheme_allowlist`. `allow` defaults to
/// empty, so every external scheme is blocked unless explicitly listed.
pub fn scheme_allowed(scheme: &str, allow: &[String]) -> bool {
    allow.iter().any(|entry| entry.eq_ignore_ascii_case(scheme))
}

/// Stable, greppable `nav.blocked` reason label for the block class this module
/// owns that has no `kiosk_core::nav::BlockReason` variant (out of scope to add one
/// — see task brief). `scheme_not_allowed` (the external-scheme block) DOES
/// have a variant (`BlockReason::SchemeNotAllowed`) and is reused directly instead.
pub(crate) const REASON_DOWNLOAD: &str = "download";

#[cfg(windows)]
pub fn install(window: &tauri::WebviewWindow, telem: Telemetry, nav_policy: SharedNavPolicy) {
    windows_impl::install(window, telem, nav_policy);
}

/// Linux has no separate external-scheme signal in wry. The builder's navigation
/// callback calls [`navigation_block_reason`] for the hostless/cannot-be-a-base
/// schemes that the normal URLPattern matcher intentionally does not classify as
/// remote. Downloads are denied by that same builder hook; this install function is
/// therefore a Windows-only native-signal entry point.
#[cfg(not(windows))]
pub fn install(_window: &tauri::WebviewWindow, _telem: Telemetry, _nav_policy: SharedNavPolicy) {}

/// Returns the block reason for an external navigation that is outside the normal
/// host-bearing URLPattern decision. Bundled/local schemes are explicitly allowed;
/// every other non-network scheme must be present in the operator's scheme allowlist.
pub fn navigation_block_reason(
    url: &str,
    allow: &[String],
) -> Option<kiosk_core::nav::BlockReason> {
    let scheme = url.split(':').next().unwrap_or_default();
    if scheme.is_empty()
        || matches!(
            scheme.to_ascii_lowercase().as_str(),
            "http"
                | "https"
                | "ws"
                | "wss"
                | "tauri"
                | "kioskasset"
                | "ipc"
                | "about"
                | "data"
                | "blob"
        )
        || scheme_allowed(scheme, allow)
    {
        return None;
    }
    Some(kiosk_core::nav::BlockReason::SchemeNotAllowed)
}

#[cfg(windows)]
mod windows_impl {
    use kiosk_core::nav::BlockReason;
    use windows::core::Interface;

    use crate::nav_policy::SharedNavPolicy;
    use crate::telemetry::Telemetry;

    pub fn install(window: &tauri::WebviewWindow, telem: Telemetry, nav_policy: SharedNavPolicy) {
        let result = window.with_webview(move |platform_webview| unsafe {
            use webview2_com::Microsoft::Web::WebView2::Win32::{
                ICoreWebView2DownloadStartingEventArgs, ICoreWebView2LaunchingExternalUriSchemeEventArgs,
                ICoreWebView2_18, ICoreWebView2_4,
            };
            use webview2_com::{DownloadStartingEventHandler, LaunchingExternalUriSchemeEventHandler};

            let controller = platform_webview.controller();
            let webview2 = match controller.CoreWebView2() {
                Ok(w) => w,
                Err(e) => {
                    eprintln!(
                        "scheme_guard: CoreWebView2() unavailable, external schemes/downloads will never be blocked: {e}"
                    );
                    return;
                }
            };

            // `LaunchingExternalUriScheme` lives on `ICoreWebView2_18` (webview2-com-sys
            // 0.38.2's bindings.rs: `add_LaunchingExternalUriScheme` is declared in
            // `impl ICoreWebView2_18`, not the base `ICoreWebView2`), so the base
            // interface obtained from the controller must be cast up first.
            match webview2.cast::<ICoreWebView2_18>() {
                Ok(webview2_18) => {
                    let policy = nav_policy.clone();
                    let telem_scheme = telem.clone();
                    let handler = LaunchingExternalUriSchemeEventHandler::create(Box::new(
                        move |_sender, args: Option<ICoreWebView2LaunchingExternalUriSchemeEventArgs>| -> windows::core::Result<()> {
                            let Some(args) = args else { return Ok(()) };
                            let mut uri_pw = windows::core::PWSTR::null();
                            args.Uri(&mut uri_pw)?;
                            let uri = webview2_com::take_pwstr(uri_pw);
                            // The scheme is everything before the first `:` — bare, no
                            // colon, matching `scheme_allowed`'s own contract.
                            let scheme = uri.split(':').next().unwrap_or("");
                            if !super::scheme_allowed(scheme, policy.load().scheme_allowlist()) {
                                args.SetCancel(true)?;
                                telem_scheme.nav_blocked(BlockReason::SchemeNotAllowed.as_str(), &uri);
                            }
                            Ok(())
                        },
                    ));
                    let mut token: i64 = 0;
                    if let Err(e) = webview2_18.add_LaunchingExternalUriScheme(&handler, &mut token) {
                        eprintln!("scheme_guard: add_LaunchingExternalUriScheme failed, external schemes will never be blocked: {e}");
                    }
                }
                Err(e) => eprintln!(
                    "scheme_guard: CoreWebView2 does not implement ICoreWebView2_18, external schemes will never be blocked: {e}"
                ),
            }

            // `DownloadStarting` lives on `ICoreWebView2_4`.
            match webview2.cast::<ICoreWebView2_4>() {
                Ok(webview2_4) => {
                    let telem_dl = telem.clone();
                    let handler = DownloadStartingEventHandler::create(Box::new(
                        move |_sender, args: Option<ICoreWebView2DownloadStartingEventArgs>| -> windows::core::Result<()> {
                            let Some(args) = args else { return Ok(()) };
                            // Downloads are blocked outright in P1 — no allowlist, no
                            // per-type distinction. Best-effort source URI for the
                            // (already-redacting) telemetry call; if the download
                            // operation can't be read, still cancel and report with an
                            // empty URL rather than skip the cancel.
                            let uri = args
                                .DownloadOperation()
                                .and_then(|op| {
                                    let mut uri_pw = windows::core::PWSTR::null();
                                    op.Uri(&mut uri_pw)?;
                                    Ok(webview2_com::take_pwstr(uri_pw))
                                })
                                .unwrap_or_default();
                            args.SetCancel(true)?;
                            telem_dl.nav_blocked(super::REASON_DOWNLOAD, &uri);
                            Ok(())
                        },
                    ));
                    let mut token: i64 = 0;
                    if let Err(e) = webview2_4.add_DownloadStarting(&handler, &mut token) {
                        eprintln!("scheme_guard: add_DownloadStarting failed, downloads will never be blocked: {e}");
                    }
                }
                Err(e) => eprintln!(
                    "scheme_guard: CoreWebView2 does not implement ICoreWebView2_4, downloads will never be blocked: {e}"
                ),
            }
        });
        if let Err(e) = result {
            eprintln!("scheme_guard: with_webview failed, external schemes/downloads will never be blocked: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{navigation_block_reason, scheme_allowed};
    use kiosk_core::nav::BlockReason;

    #[test]
    fn unlisted_scheme_is_blocked() {
        assert!(!scheme_allowed("mailto", &[]));
    }

    #[test]
    fn allowlisted_scheme_is_allowed() {
        assert!(scheme_allowed("tel", &["tel".to_string()]));
    }

    #[test]
    fn scheme_allowlist_membership_is_ascii_case_insensitive() {
        assert!(scheme_allowed("TEL", &["tel".to_string()]));
        assert!(scheme_allowed("tel", &["TEL".to_string()]));
    }

    #[test]
    fn hostless_external_navigation_is_denied_by_default() {
        assert_eq!(
            navigation_block_reason("mailto:operator@example.test", &[]),
            Some(BlockReason::SchemeNotAllowed)
        );
        assert_eq!(
            navigation_block_reason("tel:+12025550123", &[]),
            Some(BlockReason::SchemeNotAllowed)
        );
    }

    #[test]
    fn local_and_explicitly_allowlisted_schemes_are_not_blocked() {
        assert_eq!(
            navigation_block_reason("tauri://localhost/safe.html", &[]),
            None
        );
        assert_eq!(
            navigation_block_reason("tel:+12025550123", &["tel".to_string()]),
            None
        );
    }
}
