//! Full-profile clear execution (P1-D2c, spec §3.5 / M5 — makes the P1-D1 `Clearing`
//! privacy gate live).
//!
//! P1-D1's FSM parks in `Clearing` on idle reset with `clear_data_on_reset` set,
//! emitting exactly one `Effect::ClearProfile{full: true}` and holding the screen
//! there until an `Event::ProfileCleared` releases it (see
//! `kiosk_core::app::state`, rule 9). Before this module, `TauriSink` treated that
//! effect as a no-op, so the gate never actually cleared anything — this module is
//! the real clear.
//!
//! **Invariant: `ProfileCleared` is sent EXACTLY ONCE per call to [`clear`], on every
//! path** — cast/call failure or success — because a kiosk stranded on the
//! `Clearing` gate is worse than a best-effort (or entirely failed) clear. Every
//! branch below sends it and then returns; none of them can fall through to a
//! second send.

use kiosk_core::app::state::Event as AppEvent;
use tokio::sync::mpsc;

use crate::telemetry::Telemetry;

#[cfg(windows)]
pub fn clear(window: &tauri::WebviewWindow, tx: mpsc::Sender<AppEvent>, telem: Telemetry) {
    windows_impl::clear(window, tx, telem);
}

#[cfg(not(windows))]
pub fn clear(window: &tauri::WebviewWindow, tx: mpsc::Sender<AppEvent>, telem: Telemetry) {
    linux_impl::clear(window, tx, telem);
}

#[cfg(windows)]
mod windows_impl {
    use windows::core::Interface;

    use kiosk_core::app::state::Event as AppEvent;
    use tokio::sync::mpsc;

    use crate::telemetry::Telemetry;

    /// No dedicated `profile.clear.*` entry exists in the spec §6 taxonomy, and D2c's
    /// brief is explicit that adding one is out of scope for a single failure signal.
    /// `Telemetry::nav_error` is reused instead: it is already the generic "a WebView2
    /// operation failed, here's a short diagnostic reason" WARNING (see its doc
    /// comment in `telemetry.rs`), which is exactly this shape — reused deliberately,
    /// not confused with real navigation.
    fn report_failure(telem: &Telemetry, reason: &str) {
        eprintln!("clear: {reason}");
        telem.nav_error(reason);
    }

    fn clear_clipboard() -> windows::core::Result<()> {
        use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard};
        unsafe {
            OpenClipboard(None)?;
            let emptied = EmptyClipboard();
            CloseClipboard()?;
            emptied
        }
    }

    pub fn clear(window: &tauri::WebviewWindow, tx: mpsc::Sender<AppEvent>, telem: Telemetry) {
        if let Err(e) = clear_clipboard() {
            report_failure(
                &telem,
                &format!("clear_profile: clipboard not cleared: {e}"),
            );
        }
        // Cloned so the outer `with_webview`-failure branch below still has its own
        // handle after the inner closure (which needs its own `move`d copies) runs.
        let tx_outer = tx.clone();
        let telem_outer = telem.clone();
        let result = window.with_webview(move |platform_webview| unsafe {
            use webview2_com::Microsoft::Web::WebView2::Win32::{
                ICoreWebView2Profile2, ICoreWebView2_13,
                COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_PROFILE,
            };
            use webview2_com::ClearBrowsingDataCompletedHandler;

            let controller = platform_webview.controller();
            let webview2 = match controller.CoreWebView2() {
                Ok(w) => w,
                Err(e) => {
                    report_failure(&telem, &format!("clear_profile: CoreWebView2() unavailable, profile not cleared: {e}"));
                    let _ = tx.try_send(AppEvent::ProfileCleared);
                    return;
                }
            };

            // `Profile()` lives on `ICoreWebView2_13` (webview2-com-sys 0.38.2's
            // bindings.rs:39882, inside `impl ICoreWebView2_13`), not the base
            // `ICoreWebView2` — same cast-up idiom as `scheme_guard`'s `ICoreWebView2_18`
            // and `egress`'s `ICoreWebView2_2`.
            let webview2_13 = match webview2.cast::<ICoreWebView2_13>() {
                Ok(w) => w,
                Err(e) => {
                    report_failure(&telem, &format!("clear_profile: CoreWebView2 does not implement ICoreWebView2_13, profile not cleared: {e}"));
                    let _ = tx.try_send(AppEvent::ProfileCleared);
                    return;
                }
            };
            let profile = match webview2_13.Profile() {
                Ok(p) => p,
                Err(e) => {
                    report_failure(&telem, &format!("clear_profile: Profile() failed, profile not cleared: {e}"));
                    let _ = tx.try_send(AppEvent::ProfileCleared);
                    return;
                }
            };

            // `ClearBrowsingData` (NOT `...Async` — confirmed against webview2-com-sys
            // 0.38.2's bindings.rs:31372; the "Async" naming in the task brief was a
            // guess, the real method is synchronous-signature-but-callback-completed,
            // like every other WebView2 COM method here) lives on `ICoreWebView2Profile2`
            // (bindings.rs:31356), not the base `ICoreWebView2Profile`.
            let profile2 = match profile.cast::<ICoreWebView2Profile2>() {
                Ok(p) => p,
                Err(e) => {
                    report_failure(&telem, &format!("clear_profile: ICoreWebView2Profile does not implement ICoreWebView2Profile2, profile not cleared: {e}"));
                    let _ = tx.try_send(AppEvent::ProfileCleared);
                    return;
                }
            };

            // `COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_PROFILE` (bindings.rs:141, value
            // 16384) is the WebView2 "clear everything profile-scoped" bit — cookies,
            // DOM storage (local/session/indexedDB/webSQL/cacheStorage), autofill
            // (general + password), history, downloads history, settings and service
            // workers. That is the full clear P1-D1's `Clearing{full: true}` calls for.
            //
            // Built INLINE, per call, exactly here — never stored or subscribed once at
            // setup (as `scheme_guard`/`egress`'s handlers are for their long-lived
            // events) — because a fresh `Effect::ClearProfile` dispatch is a fresh call
            // to `clear`, and each one must send exactly one `ProfileCleared`. Storing a
            // handler across calls would either fire stale closures or require
            // unsubscribe bookkeeping this one-shot operation doesn't need.
            let telem_done = telem.clone();
            let tx_done = tx.clone();
            let handler = ClearBrowsingDataCompletedHandler::create(Box::new(
                move |result: windows::core::Result<()>| -> windows::core::Result<()> {
                    if let Err(e) = result {
                        report_failure(&telem_done, &format!("clear_profile: ClearBrowsingData completed with an error, best-effort clear only: {e}"));
                    }
                    // Success OR failure: the gate must release either way.
                    let _ = tx_done.try_send(AppEvent::ProfileCleared);
                    Ok(())
                },
            ));

            if let Err(e) = profile2.ClearBrowsingData(COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_PROFILE, &handler) {
                report_failure(&telem, &format!("clear_profile: ClearBrowsingData call failed, profile not cleared: {e}"));
                let _ = tx.try_send(AppEvent::ProfileCleared);
            }
            // else: the completion handler above owns the (exactly one) send from here.
        });
        if let Err(e) = result {
            report_failure(
                &telem_outer,
                &format!("clear_profile: with_webview failed, profile not cleared: {e}"),
            );
            let _ = tx_outer.try_send(AppEvent::ProfileCleared);
        }
    }
}

#[cfg(not(windows))]
mod linux_impl {
    use std::cell::OnceCell;

    use gtk::gdk;
    use kiosk_core::app::state::Event as AppEvent;
    use tokio::sync::mpsc;
    use webkit2gtk::{
        gio, glib, glib::prelude::ObjectExt, CookieManagerExt, WebContextExt, WebViewExt,
        WebViewSessionState, WebsiteDataManagerExt, WebsiteDataManagerExtManual, WebsiteDataTypes,
    };

    use crate::telemetry::Telemetry;

    thread_local! {
        /// The way back as it was at the first clear, which runs before the site opens.
        static NO_HISTORY: OnceCell<Option<WebViewSessionState>> = const { OnceCell::new() };
    }

    fn report_failure(telem: &Telemetry, reason: &str) {
        eprintln!("clear: {reason}");
        telem.nav_error(reason);
    }

    /// `WebviewWindow::clear_all_browsing_data()` already performs this clear; the
    /// hand-rolled version buys ONLY the completion callback — which is the entire point,
    /// since that callback is what releases the FSM's `Clearing` gate. Shape copied from
    /// `wry-0.55.1/src/webkitgtk/mod.rs:809-819` with a real callback in place of wry's
    /// `|_| {}`.
    pub fn clear(window: &tauri::WebviewWindow, tx: mpsc::Sender<AppEvent>, telem: Telemetry) {
        // Cloned so the outer `with_webview`-failure branch below still has its own
        // handle after the inner closure (which needs its own `move`d copies) runs —
        // same convention as `windows_impl::clear` above.
        let tx_outer = tx.clone();
        let telem_outer = telem.clone();
        let result = window.with_webview(move |platform_webview| {
            let webview = platform_webview.inner();
            // Without a keyboard, mouse or touch screen nobody copied anything, and GTK would crash.
            if gdk::Display::default().is_some_and(|d| d.default_seat().is_some()) {
                for clipboard in [gdk::SELECTION_CLIPBOARD, gdk::SELECTION_PRIMARY] {
                    gtk::Clipboard::get(&clipboard).set_text("");
                }
            }
            NO_HISTORY.with(|state| _ = state.get_or_init(|| webview.session_state()));
            let Some(manager) = webview.context().and_then(|c| c.website_data_manager()) else {
                report_failure(
                    &telem,
                    "clear_profile: no website data manager, profile not cleared",
                );
                let _ = tx.try_send(AppEvent::ProfileCleared);
                return;
            };
            // Keep the explicit cookie-store operation alongside the full data
            // clear. On WebKitGTK, an active WebProcess can retain a session
            // cookie view until the next navigation even after `clear` completes.
            if let Some(cookie_manager) = manager.cookie_manager() {
                #[allow(deprecated)]
                cookie_manager.delete_all_cookies();
            }
            let telem_done = telem.clone();
            let tx_done = tx.clone();
            let webview = glib::SendWeakRef::from(webview.downgrade());
            // `TimeSpan::from_seconds(0)` means *all data, all time* — it is not a
            // placeholder, do not "fix" it.
            manager.clear(
                WebsiteDataTypes::ALL,
                glib::TimeSpan::from_seconds(0),
                None::<&gio::Cancellable>,
                move |result| {
                    if let Err(e) = result {
                        report_failure(
                            &telem_done,
                            &format!(
                                "clear_profile: clear completed with an error, best-effort clear only: {e}"
                            ),
                        );
                    }
                    // Going back would open the last visitor's pages, addresses and all.
                    NO_HISTORY.with(|state| {
                        if let (Some(Some(state)), Some(webview)) = (state.get(), webview.upgrade()) {
                            webview.restore_session_state(state);
                        }
                    });
                    // Success OR failure: the gate must release either way.
                    let _ = tx_done.try_send(AppEvent::ProfileCleared);
                },
            );
        });
        if let Err(e) = result {
            report_failure(
                &telem_outer,
                &format!("clear_profile: with_webview failed, profile not cleared: {e}"),
            );
            let _ = tx_outer.try_send(AppEvent::ProfileCleared);
        }
    }
}
