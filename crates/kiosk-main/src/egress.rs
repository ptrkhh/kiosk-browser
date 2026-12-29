//! Subresource egress containment (P1-D2b Task 4, spec §7 / SEC-10, Windows).
//!
//! `crate::nav`'s `NavigationStarting` guard covers top-level (main-frame) navigations
//! only. A loaded page can still exfiltrate data without ever navigating: an `<img
//! src=https://evil/a>`, a CSS `url(https://evil/a)`, a `fetch()`, or a beacon are all
//! subresource loads, not navigations, and none of them ever reaches `NavigationStarting`
//! (confirmed against `nav.rs`'s own doc comment on that event). This module closes that
//! hole by subscribing WebView2's `WebResourceRequested` with an ALL-contexts filter and
//! substituting a synthetic 403 for anything `NavPolicy::resource_allowed` denies.
//!
//! `WebResourceRequested`'s args have **no `Cancel`/`SetCancel`** (unlike every other
//! guard in this crate) — the only way to stop the load is to set `args.Response` to a
//! response object built via the owning `ICoreWebView2Environment::CreateWebResourceResponse`.
//! See `windows_impl::install` for the exact bindings.rs call sites.

use std::path::PathBuf;

use crate::nav_policy::SharedNavPolicy;
use crate::telemetry::Telemetry;

/// Stable, greppable `nav.blocked` reason label for this module's block class (plan-
/// defined, same convention as `scheme_guard::REASON_DOWNLOAD` — no
/// `kiosk_core::nav::BlockReason` variant exists for it, and adding one is out of scope).
const REASON_EGRESS: &str = "egress";

#[cfg(windows)]
pub fn install(
    window: &tauri::WebviewWindow,
    telem: Telemetry,
    nav_policy: SharedNavPolicy,
    _data_dir: PathBuf,
) {
    windows_impl::install(window, telem, nav_policy);
}

#[cfg(not(windows))]
pub fn install(
    window: &tauri::WebviewWindow,
    telem: Telemetry,
    nav_policy: SharedNavPolicy,
    data_dir: PathBuf,
) {
    linux_impl::install(window, telem, nav_policy, data_dir);
}

#[cfg(windows)]
mod windows_impl {
    use windows::core::{Interface, HSTRING};

    use crate::nav_policy::SharedNavPolicy;
    use crate::telemetry::Telemetry;

    pub fn install(window: &tauri::WebviewWindow, telem: Telemetry, nav_policy: SharedNavPolicy) {
        let result = window.with_webview(move |platform_webview| unsafe {
            use webview2_com::Microsoft::Web::WebView2::Win32::{
                ICoreWebView2WebResourceRequestedEventArgs, ICoreWebView2_2, ICoreWebView2_22,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            };
            use webview2_com::WebResourceRequestedEventHandler;

            let controller = platform_webview.controller();
            let webview2 = match controller.CoreWebView2() {
                Ok(w) => w,
                Err(e) => {
                    eprintln!(
                        "egress: CoreWebView2() unavailable, subresource egress will never be blocked: {e}"
                    );
                    return;
                }
            };

            // `Environment()` — needed to synthesize the blocked `Response` below — lives
            // on `ICoreWebView2_2` (webview2-com-sys 0.38.2's bindings.rs:41053, inside
            // `impl ICoreWebView2_2` starting at bindings.rs:40975), not the base
            // `ICoreWebView2`, so the base interface obtained from the controller must be
            // cast up first (same idiom as `scheme_guard`'s `ICoreWebView2_18`/`_4` casts).
            let webview2_2 = match webview2.cast::<ICoreWebView2_2>() {
                Ok(w) => w,
                Err(e) => {
                    eprintln!(
                        "egress: CoreWebView2 does not implement ICoreWebView2_2, subresource egress will never be blocked: {e}"
                    );
                    return;
                }
            };
            let environment = match webview2_2.Environment() {
                Ok(env) => env,
                Err(e) => {
                    eprintln!(
                        "egress: Environment() failed, subresource egress will never be blocked: {e}"
                    );
                    return;
                }
            };

            // A filter is required before `WebResourceRequested` fires for anything — an
            // unfiltered subscription sees no events at all. Only the source-kinds call
            // (`ICoreWebView2_22`) covers frames from another site, service workers and
            // shared workers; the original call sees the main page and same-site frames.
            // On a WebView2 too old for it, the original call is still better than nothing.
            let all = HSTRING::from("*");
            let full_filter = webview2.cast::<ICoreWebView2_22>().and_then(|w| {
                w.AddWebResourceRequestedFilterWithRequestSourceKinds(
                    &all,
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                )
            });
            if let Err(e) = full_filter {
                telem.config_warn(
                    "egress.filter_partial",
                    &format!("WebView2 too old; frames from other sites and workers are not filtered: {e}"),
                );
                if let Err(e) = webview2
                    .AddWebResourceRequestedFilter(&all, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)
                {
                    eprintln!(
                        "egress: AddWebResourceRequestedFilter failed, subresource egress will never be blocked: {e}"
                    );
                    return;
                }
            }

            let handler = WebResourceRequestedEventHandler::create(Box::new(
                move |_sender, args: Option<ICoreWebView2WebResourceRequestedEventArgs>| -> windows::core::Result<()> {
                    let Some(args) = args else { return Ok(()) };
                    let request = args.Request()?;
                    let mut uri_pw = windows::core::PWSTR::null();
                    request.Uri(&mut uri_pw)?;
                    let uri = webview2_com::take_pwstr(uri_pw);

                    if nav_policy.resource_allowed(&uri) {
                        return Ok(());
                    }

                    // No `Cancel` on this args type (bindings.rs:37812-37866): the load is
                    // stopped by substituting a synthetic 403 `Response` instead of letting
                    // the real (possibly data-carrying) request go out.
                    //
                    // Telemetry-flood note: a single hostile page can issue 100+ off-list
                    // requests (every pixel of a tracking pixel farm, say). We deliberately
                    // do NOT add a second limiter here — `Telemetry::nav_blocked` already
                    // feeds the Logger's `nav.blocked` bucket, which coalesces at 20/burst
                    // then emits a suppressed-summary (shared with `nav.rs`/`scheme_guard`'s
                    // own blocked events); a second bucket would just double-count the same
                    // burst under a different key.
                    // Emit `nav.blocked{egress}` ONLY when the substitution actually
                    // took — a failed 403 substitution is fail-open (the data egressed),
                    // so logging "blocked" there would make the dashboard lie.
                    match environment.CreateWebResourceResponse(
                        None::<&windows::Win32::System::Com::IStream>,
                        403,
                        &HSTRING::from("Forbidden"),
                        &HSTRING::from(""),
                    ) {
                        Ok(response) => match args.SetResponse(&response) {
                            Ok(()) => telem.nav_blocked(super::REASON_EGRESS, &uri),
                            Err(e) => eprintln!(
                                "egress: SetResponse failed, request left un-substituted (fail-open): {e}"
                            ),
                        },
                        Err(e) => eprintln!(
                            "egress: CreateWebResourceResponse failed, request left un-substituted (fail-open): {e}"
                        ),
                    }
                    Ok(())
                },
            ));
            let mut token: i64 = 0;
            if let Err(e) = webview2.add_WebResourceRequested(&handler, &mut token) {
                eprintln!(
                    "egress: add_WebResourceRequested failed, subresource egress will never be blocked: {e}"
                );
            }
        });
        if let Err(e) = result {
            eprintln!("egress: with_webview failed, subresource egress will never be blocked: {e}");
        }
    }
}

#[cfg(not(windows))]
mod linux_impl {
    //! WebKitGTK 2.24 exposes the content-filter store in C but the safe
    //! `webkit2gtk` bindings comment out `add_filter`/`remove_filter`. The small
    //! FFI island below uses only those generated functions and keeps every raw
    //! pointer alive until the async callback completes. Enforcement belongs to
    //! the native filter; resource-load signals are observation only.

    use std::ffi::CString;
    use std::path::{Path, PathBuf};
    use std::ptr;

    use webkit2gtk::glib::translate::{from_glib_full, ToGlibPtr};
    use webkit2gtk::{gio, glib};
    use webkit2gtk::{URIRequestExt, WebResourceExt, WebViewExt};

    use crate::nav_policy::{NavPolicy, SharedNavPolicy};
    use crate::telemetry::Telemetry;

    /// One name for every start, so the store replaces the last start's file.
    const FILTER_ID: &str = "kiosk";

    struct SaveState {
        manager: webkit2gtk::UserContentManager,
        store: *mut webkit2gtk_sys::WebKitUserContentFilterStore,
        source: glib::Bytes,
        identifier: CString,
        telem: Telemetry,
    }

    pub fn install(
        window: &tauri::WebviewWindow,
        telem: Telemetry,
        nav_policy: SharedNavPolicy,
        data_dir: PathBuf,
    ) {
        let telem_for_webview = telem.clone();
        let result = window.with_webview(move |platform_webview| {
            let telem = telem_for_webview;
            let webview = platform_webview.inner();
            let Some(manager) = webview.user_content_manager() else {
                telem.config_error("egress.filter_absent");
                eprintln!("egress: WebKit user-content-manager unavailable");
                return;
            };

            // Layer 1: the native filter that does the blocking.
            let storage_path = data_dir.join("content-filters");
            if let Err(error) = save_filter(&manager, &storage_path, &telem, &nav_policy) {
                telem.config_error("egress.filter_absent");
                eprintln!("egress: {}: {error}", storage_path.display());
            }

            // Layer 2 companion: record only failed off-policy resources. The
            // filter remains the enforcement authority, so this callback never
            // cancels, rewrites, or otherwise changes a request.
            webview.connect_resource_load_started(move |_wv, resource, request| {
                let Some(uri) = request.uri() else { return };
                let uri = uri.to_string();
                let policy = nav_policy.clone();
                let telem = telem.clone();
                resource.connect_failed(move |_resource, _error| {
                    if !policy.resource_allowed(&uri) {
                        telem.nav_blocked(super::REASON_EGRESS, &uri);
                    }
                });
            });
        });
        if let Err(e) = result {
            eprintln!("egress: with_webview failed, Linux filter was not installed: {e}");
            telem.config_error("egress.filter_absent");
        }
    }

    /// Compiles the policy into the store; `save_finished` then adds it to the webview.
    fn save_filter(
        manager: &webkit2gtk::UserContentManager,
        storage_path: &Path,
        telem: &Telemetry,
        policy: &NavPolicy,
    ) -> Result<(), String> {
        let output = policy.egress_filter();
        for pattern in &output.refused {
            telem.config_warn("egress.filter_pattern", pattern);
        }
        std::fs::create_dir_all(storage_path).map_err(|e| format!("cannot create it: {e}"))?;
        let storage =
            CString::new(storage_path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let store =
            unsafe { webkit2gtk_sys::webkit_user_content_filter_store_new(storage.as_ptr()) };
        if store.is_null() {
            return Err("WebKit gave no filter store".into());
        }
        let state = Box::new(SaveState {
            manager: manager.clone(),
            store,
            source: glib::Bytes::from(output.json.as_bytes()),
            identifier: CString::new(FILTER_ID).expect("no NUL in it"),
            telem: telem.clone(),
        });
        let source_ptr = state.source.to_glib_none().0;
        let id_ptr = state.identifier.as_ptr();
        let raw_state = Box::into_raw(state);
        // Safety: `raw_state` owns everything passed here until `save_finished` takes it back.
        unsafe {
            webkit2gtk_sys::webkit_user_content_filter_store_save(
                store,
                id_ptr,
                source_ptr,
                ptr::null_mut(),
                Some(save_finished),
                raw_state as glib::ffi::gpointer,
            );
        }
        Ok(())
    }

    unsafe extern "C" fn save_finished(
        _source_object: *mut glib::gobject_ffi::GObject,
        result: *mut gio::ffi::GAsyncResult,
        user_data: glib::ffi::gpointer,
    ) {
        let state = Box::from_raw(user_data as *mut SaveState);
        let mut error = ptr::null_mut();
        let filter = webkit2gtk_sys::webkit_user_content_filter_store_save_finish(
            state.store,
            result,
            &mut error,
        );
        if !error.is_null() {
            let error: glib::Error = from_glib_full(error);
            eprintln!("egress: content-filter save failed: {error}");
        }
        if filter.is_null() {
            state.telem.config_error("egress.filter_absent");
        } else {
            webkit2gtk_sys::webkit_user_content_manager_add_filter(
                state.manager.to_glib_none().0,
                filter,
            );
            webkit2gtk_sys::webkit_user_content_filter_unref(filter);
        }
        glib::gobject_ffi::g_object_unref(state.store as *mut glib::gobject_ffi::GObject);
    }
}

#[cfg(test)]
mod tests {
    /// `REASON_EGRESS`'s stable label is pinned here so a future refactor cannot silently
    /// drift from the plan's literal `"egress"`.
    #[test]
    fn the_stable_egress_block_reason_label_is_pinned() {
        assert_eq!(super::REASON_EGRESS, "egress");
    }
}
