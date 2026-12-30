//! WebView2 settings flags + script-dialog and permission policy (P1-D2b Task 5,
//! spec §7 M3/M9, Windows).
//!
//! Three independent things live here, all reached the same `with_webview` way as
//! `nav`/`scheme_guard`/`egress`:
//!
//! 1. **Settings flags** (`apply_settings`): a batch of `ICoreWebView2Settings*`/
//!    `ICoreWebView2Controller*` setters that turn off browser chrome the kiosk never
//!    wants (context menu, devtools, zoom, autofill/password-save, default script
//!    dialogs). Best-effort like every other guard in this crate: a failed cast or
//!    setter logs and moves on rather than blocking boot.
//! 2. **Script dialogs** (`ScriptDialogOpening`, spec M3): `beforeunload` is always
//!    auto-accepted (never surfaced); `alert`/`confirm`/`prompt` are auto-dismissed.
//!    **This is defense-in-depth, not a security
//!    boundary** — a compromised page cannot exfiltrate anything through a script
//!    dialog; the goal is only to stop a hostile/broken page from wedging the kiosk
//!    behind an unbounded stack of native dialogs.
//! 3. **Permissions** (`PermissionRequested`, spec M9): every request is mapped to a
//!    local [`crate::nav_policy::PermissionKind`] and decided by
//!    [`crate::nav_policy::permission_allowed`] against the `NavPolicy` — default-
//!    deny, the one the navigation guard uses.
//!
//! ## The `SetAreDefaultScriptDialogsEnabled(false)` ↔ `ScriptDialogOpening` interaction
//!
//! `ICoreWebView2Settings::AreDefaultScriptDialogsEnabled` controls only whether
//! WebView2 shows its OWN built-in dialog chrome when a script dialog resolves with no
//! host intervention; per the WebView2 API contract, `ScriptDialogOpening` is raised
//! for every `alert`/`confirm`/`prompt`/`beforeunload` regardless of that flag — it is
//! the mechanism BY WHICH a host app replaces or suppresses the built-in UI, not
//! something the flag turns off. So disabling default dialogs here does not stop this
//! module's handler from running; it removes the fallback UI that would otherwise
//! appear for any dialog our handler declines to accept/take a deferral on. Net effect
//! with both in force: no native dialog chrome ever paints on this kiosk. This module's
//! `ScriptDialogOpening` handler takes no deferral on any path, so every dialog resolves
//! synchronously as an implicit dismiss (`confirm`->false, `prompt`->null,
//! `beforeunload`->leave-the-page) — belt (flag off) and suspenders (handler always
//! resolves synchronously) agree. The parts of the brief's Step 3 that assumed a visible
//! dialog to suppress or be lenient about are moot while the flag stays false; see the
//! per-branch comment and the hardware validation checklist.

use crate::nav_policy::{PermissionKind, SharedNavPolicy};
use crate::telemetry::Telemetry;

#[cfg(windows)]
pub fn apply(
    window: &tauri::WebviewWindow,
    nav_policy: SharedNavPolicy,
    zoom: f64,
    telem: Telemetry,
) {
    windows_impl::apply(window, nav_policy, zoom, telem);
}

#[cfg(not(windows))]
pub fn apply(
    window: &tauri::WebviewWindow,
    nav_policy: SharedNavPolicy,
    zoom: f64,
    telem: Telemetry,
) {
    linux_impl::apply(window, nav_policy, zoom, telem);
}

/// Maps a WebView2 `COREWEBVIEW2_PERMISSION_KIND` (via its raw `i32`, so this stays
/// callable from both the pure test below and the real cfg(windows) binding without
/// duplicating the match) onto the local, host-testable [`PermissionKind`] — every
/// value this crate does not explicitly recognize (autoplay, file-read-write,
/// local-fonts, MIDI-sysex, window-management, or a genuinely unknown future value)
/// falls into `Other`, which `permission_allowed` always denies.
#[cfg_attr(not(windows), allow(dead_code))]
fn classify_permission_kind(raw: i32) -> PermissionKind {
    // Values pinned against webview2-com-sys 0.38.2's `COREWEBVIEW2_PERMISSION_KIND_*`
    // constants (bindings.rs:571-597) rather than depending on the `windows`-generated
    // type outside `cfg(windows)`, so this classifier — and its test below — compiles
    // and runs on every host, not just Windows.
    match raw {
        1 => PermissionKind::Microphone,
        2 => PermissionKind::Camera,
        3 => PermissionKind::Geolocation,
        4 => PermissionKind::Notifications,
        6 => PermissionKind::ClipboardRead,
        _ => PermissionKind::Other,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Deny,
    Kind(PermissionKind),
    Both,
}

#[cfg_attr(windows, allow(dead_code))]
fn classify_user_media(audio: bool, video: bool) -> Verdict {
    match (audio, video) {
        (false, false) => Verdict::Deny,
        (true, false) => Verdict::Kind(PermissionKind::Microphone),
        (false, true) => Verdict::Kind(PermissionKind::Camera),
        (true, true) => Verdict::Both,
    }
}

#[cfg(windows)]
mod windows_impl {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2DevToolsProtocolEventReceivedEventArgs, ICoreWebView2_11,
    };
    use webview2_com::{
        take_pwstr, CallDevToolsProtocolMethodCompletedHandler,
        DevToolsProtocolEventReceivedEventHandler,
    };
    use windows::core::{w, Interface, HSTRING, PWSTR};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Storage::EnhancedStorage::PKEY_EdgeGesture_DisableTouchWhenFullscreen;
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::UI::Shell::PropertiesSystem::{
        IPropertyStore, SHGetPropertyStoreForWindow,
    };

    use crate::nav_policy::{permission_allowed, SharedNavPolicy};
    use crate::telemetry::Telemetry;

    /// The system's file window shows every file, also the settings and the Google key. WebView2 has
    /// no setting for it; this is how test tools keep it closed. A frame from another site has a
    /// session of its own, and so has a frame in it.
    unsafe fn no_file_windows(
        webview2: &ICoreWebView2,
        telem: &Telemetry,
    ) -> windows::core::Result<()> {
        let webview2 = webview2.cast::<ICoreWebView2_11>()?;
        let attached = webview2.GetDevToolsProtocolEventReceiver(w!("Target.attachedToTarget"))?;
        let (page, warn) = (webview2.clone(), telem.clone());
        let handler = DevToolsProtocolEventReceivedEventHandler::create(Box::new(
            move |_sender, args: Option<ICoreWebView2DevToolsProtocolEventReceivedEventArgs>| {
                let Some(args) = args else { return Ok(()) };
                let mut json = PWSTR::null();
                args.ParameterObjectAsJson(&mut json)?;
                let target: serde_json::Value =
                    serde_json::from_str(&take_pwstr(json)).unwrap_or_default();
                if target["targetInfo"]["type"] == "iframe" {
                    let session = target["sessionId"].as_str().unwrap_or_default();
                    no_file_window_in(&page, session, &warn);
                }
                Ok(())
            },
        ));
        attached.add_DevToolsProtocolEventReceived(&handler, &mut 0)?;
        std::mem::forget(attached); // it must stay as long as the window
        no_file_window_in(&webview2, "", telem);
        Ok(())
    }

    /// An empty `session` is the page itself.
    unsafe fn no_file_window_in(webview2: &ICoreWebView2_11, session: &str, telem: &Telemetry) {
        for (method, parameters) in [
            ("Page.enable", "{}"),
            (
                "Page.setInterceptFileChooserDialog",
                r#"{"enabled":true,"cancel":true}"#,
            ),
            (
                "Target.setAutoAttach",
                r#"{"autoAttach":true,"waitForDebuggerOnStart":false,"flatten":true}"#,
            ),
        ] {
            let warn = telem.clone();
            let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                move |result, _json| {
                    if let Err(e) = result {
                        warn.config_warn("hardening.file_window", &format!("{method}: {e}"));
                    }
                    Ok(())
                },
            ));
            if let Err(e) = webview2.CallDevToolsProtocolMethodForSession(
                &HSTRING::from(session),
                &HSTRING::from(method),
                &HSTRING::from(parameters),
                &done,
            ) {
                telem.config_warn("hardening.file_window", &format!("{method}: {e}"));
            }
        }
    }

    pub fn apply(
        window: &tauri::WebviewWindow,
        nav_policy: SharedNavPolicy,
        zoom: f64,
        telem: Telemetry,
    ) {
        if let Err(e) = window
            .hwnd()
            .map_err(|e| e.to_string())
            .and_then(|hwnd| block_edge_swipes(hwnd).map_err(|e| e.to_string()))
        {
            telem.config_warn("hardening.edge_swipes", &e);
        }

        let result = window.with_webview(move |platform_webview| unsafe {
            use webview2_com::Microsoft::Web::WebView2::Win32::{
                ICoreWebView2PermissionRequestedEventArgs, ICoreWebView2ScriptDialogOpeningEventArgs,
                ICoreWebView2Settings4, ICoreWebView2Settings5, COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                COREWEBVIEW2_PERMISSION_STATE_DENY, COREWEBVIEW2_SCRIPT_DIALOG_KIND_BEFOREUNLOAD,
            };
            use webview2_com::{
                PermissionRequestedEventHandler, ScriptDialogOpeningEventHandler,
            };

            let controller = platform_webview.controller();

            // ---- Task 6 Step 3: fixed zoom factor ---------------------------------
            //
            // `SetZoomFactor` lives on `ICoreWebView2Controller` itself (confirmed
            // against webview2-com-sys 0.38.2 bindings.rs:8920 `impl
            // ICoreWebView2Controller`, method at bindings.rs:8972) — not on
            // `Settings`/`Settings4`/`Settings5`. `SetIsZoomControlEnabled(false)`
            // above (Task 5) only stops the OPERATOR from changing zoom (ctrl+wheel,
            // pinch, ctrl+/-); it does not touch this fixed factor, which is why both
            // can coexist: one fixes the value, the other locks it from being moved.
            if let Err(e) = controller.SetZoomFactor(zoom) {
                eprintln!("hardening: SetZoomFactor({zoom}) failed: {e}");
            }

            let webview2 = match controller.CoreWebView2() {
                Ok(w) => w,
                Err(e) => {
                    eprintln!(
                        "hardening: CoreWebView2() unavailable, settings/script-dialog/permission policy will never apply: {e}"
                    );
                    return;
                }
            };

            // ---- Step 2: settings flags -------------------------------------------
            //
            // Every setter below is confirmed against webview2-com-sys 0.38.2's
            // bindings.rs; see the module doc for the interaction with
            // `ScriptDialogOpening`.
            match webview2.Settings() {
                Ok(settings) => {
                    // Base `ICoreWebView2Settings` (bindings.rs:34885-35223, all four
                    // setters declared directly in that `impl` block).
                    if let Err(e) = settings.SetAreDefaultContextMenusEnabled(false) {
                        eprintln!("hardening: SetAreDefaultContextMenusEnabled failed: {e}");
                    }
                    if let Err(e) = settings.SetAreDevToolsEnabled(false) {
                        eprintln!("hardening: SetAreDevToolsEnabled failed: {e}");
                    }
                    if let Err(e) = settings.SetIsZoomControlEnabled(false) {
                        eprintln!("hardening: SetIsZoomControlEnabled failed: {e}");
                    }
                    if let Err(e) = settings.SetAreDefaultScriptDialogsEnabled(false) {
                        eprintln!("hardening: SetAreDefaultScriptDialogsEnabled failed: {e}");
                    }

                    // `ICoreWebView2Settings4` (bindings.rs:35792-35864): password
                    // autosave + general (form-field) autofill. 0.38.2 exposes no
                    // separate "password autofill" setter distinct from autosave —
                    // `SetIsPasswordAutofillEnabled` does not exist anywhere in this
                    // bindings.rs (grepped: zero matches); only
                    // `SetIsPasswordAutosaveEnabled` (here) and the identically-named
                    // pair on `ICoreWebView2Profile6` (a profile-scoped, not
                    // per-webview, surface this module does not reach). Reported as a
                    // brief-requested-but-absent flag rather than guessed.
                    // Settings4/5 are interfaces on the SETTINGS object, not on
                    // `ICoreWebView2` — QI'ing the webview returns E_NOINTERFACE on
                    // every runtime version, which is what the 2026-07-27/28 smokes
                    // saw (evergreen 150.0.4078.99 included). Cast `settings`.
                    match settings.cast::<ICoreWebView2Settings4>() {
                        Ok(settings4) => {
                            if let Err(e) = settings4.SetIsPasswordAutosaveEnabled(false) {
                                eprintln!("hardening: SetIsPasswordAutosaveEnabled failed: {e}");
                            }
                            if let Err(e) = settings4.SetIsGeneralAutofillEnabled(false) {
                                eprintln!("hardening: SetIsGeneralAutofillEnabled failed: {e}");
                            }
                        }
                        Err(e) => {
                            eprintln!(
                                "hardening: CoreWebView2Settings does not implement Settings4, autofill/password-autosave will stay on: {e}"
                            );
                            telem.config_warn(
                                "hardening.autofill",
                                "Settings4 unavailable; autofill/password-save stay on",
                            );
                        }
                    }

                    // `ICoreWebView2Settings5` (bindings.rs:35969-36009): pinch zoom.
                    // The brief cites WebView2Feedback #459 for "pinch zoom lives on
                    // the CONTROLLER, not Settings" — that described an OLDER SDK
                    // surface. In webview2-com-sys 0.38.2, `SetIsPinchZoomEnabled` is
                    // declared only in `impl ICoreWebView2Settings5` (no such setter
                    // exists anywhere on `ICoreWebView2Controller*` — grepped: zero
                    // matches). Verified against bindings.rs rather than the brief's
                    // (superseded) note; used here as actually generated.
                    match settings.cast::<ICoreWebView2Settings5>() {
                        Ok(settings5) => {
                            if let Err(e) = settings5.SetIsPinchZoomEnabled(false) {
                                eprintln!("hardening: SetIsPinchZoomEnabled failed: {e}");
                            }
                        }
                        Err(e) => {
                            eprintln!(
                                "hardening: CoreWebView2Settings does not implement Settings5, pinch zoom will stay on: {e}"
                            );
                            telem.config_warn(
                                "hardening.pinch_zoom",
                                "Settings5 unavailable; pinch zoom stays on",
                            );
                        }
                    }
                }
                Err(e) => eprintln!(
                    "hardening: Settings() unavailable, no settings flags applied: {e}"
                ),
            }

            // ---- The system's file window ------------------------------------------
            if let Err(e) = no_file_windows(&webview2, &telem) {
                telem.config_warn("hardening.file_window", &e.to_string());
            }

            // ---- Step 3: script dialogs (M3) --------------------------------------
            let dialog_handler = ScriptDialogOpeningEventHandler::create(Box::new(
                move |_sender, args: Option<ICoreWebView2ScriptDialogOpeningEventArgs>| -> windows::core::Result<()> {
                    let Some(args) = args else { return Ok(()) };
                    let mut kind = COREWEBVIEW2_SCRIPT_DIALOG_KIND_BEFOREUNLOAD;
                    args.Kind(&mut kind)?;

                    if kind == COREWEBVIEW2_SCRIPT_DIALOG_KIND_BEFOREUNLOAD {
                        // Leave the page. Without `Accept` the visitor's form would stay on
                        // the screen after an idle reset.
                        return args.Accept();
                    }

                    // Every `alert`/`confirm`/`prompt` also just returns here: no
                    // `Accept()`, no `GetDeferral`, so it resolves synchronously as an
                    // implicit cancel/dismiss (`confirm`->false, `prompt`->null), and
                    // Step 2's `AreDefaultScriptDialogsEnabled(false)` guarantees no
                    // native chrome ever paints. Descoped from the brief's Step 3 (all
                    // MOOT while default dialogs stay disabled — there is nothing to
                    // surface and nothing to be lenient about; re-implementing either
                    // would require re-enabling the very chrome this task disables):
                    //   * "never surface a dialog on a blocked navigation" — no dialog
                    //     is ever surfaced, blocked-nav or not.
                    //   * app-origin-vs-remote (`is_remote_origin`) leniency — there is
                    //     no leniency to grant when nothing is shown. `args.Uri()` is
                    //     therefore deliberately not read.
                    // See the hardware validation checklist for the remaining floor work.
                    Ok(())
                },
            ));
            let mut dialog_token: i64 = 0;
            if let Err(e) = webview2.add_ScriptDialogOpening(&dialog_handler, &mut dialog_token) {
                eprintln!(
                    "hardening: add_ScriptDialogOpening failed, script dialogs will never be dismissed: {e}"
                );
            }

            // ---- Step 4: permissions (M9) -----------------------------------------
            let permission_handler = PermissionRequestedEventHandler::create(Box::new(
                move |_sender, args: Option<ICoreWebView2PermissionRequestedEventArgs>| -> windows::core::Result<()> {
                    let Some(args) = args else { return Ok(()) };
                    let mut raw_kind = webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION;
                    args.PermissionKind(&mut raw_kind)?;
                    let kind = super::classify_permission_kind(raw_kind.0);
                    let allowed = permission_allowed(kind, nav_policy.permissions());
                    args.SetState(if allowed {
                        COREWEBVIEW2_PERMISSION_STATE_ALLOW
                    } else {
                        COREWEBVIEW2_PERMISSION_STATE_DENY
                    })?;
                    Ok(())
                },
            ));
            let mut permission_token: i64 = 0;
            if let Err(e) = webview2.add_PermissionRequested(&permission_handler, &mut permission_token) {
                eprintln!(
                    "hardening: add_PermissionRequested failed, every permission request will use WebView2's own default prompt: {e}"
                );
            }
        });
        if let Err(e) = result {
            eprintln!(
                "hardening: with_webview failed, settings/script-dialog/permission policy will never apply: {e}"
            );
        }
    }

    /// Asks Windows to ignore touch swipes from the screen edges while this window is full
    /// screen and in front. Microsoft documents it up to Windows 10 only, so lockdown.md §3
    /// still has to switch them off in Windows too.
    fn block_edge_swipes(hwnd: HWND) -> windows::core::Result<()> {
        // Safety: plain COM calls; Windows checks the window handle itself.
        unsafe {
            let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd)?;
            store.SetValue(
                &PKEY_EdgeGesture_DisableTouchWhenFullscreen,
                &PROPVARIANT::from(true),
            )
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::core::w;
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WS_POPUP};

        #[test]
        fn edge_swipes_are_blocked_for_the_window() {
            unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED).unwrap();
                let (class, name) = (w!("STATIC"), w!("edge swipe test"));
                let hwnd = CreateWindowExW(
                    Default::default(),
                    class,
                    name,
                    WS_POPUP,
                    0,
                    0,
                    10,
                    10,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                let blocked = || {
                    let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).unwrap();
                    let value = store.GetValue(&PKEY_EdgeGesture_DisableTouchWhenFullscreen);
                    bool::try_from(&value.unwrap())
                };
                assert!(!matches!(blocked(), Ok(true)), "on before the call");
                block_edge_swipes(hwnd).unwrap();
                assert!(blocked().unwrap());
            }
        }
    }
}

#[cfg(not(windows))]
mod linux_impl {
    //! Linux/WebKitGTK hardening is installed on the GTK main thread. The signal
    //! return values below are intentionally the WebKit convention: returning
    //! `true` stops the default handler. The exact suppression semantics and the
    //! meaning of `confirm_set_confirmed(true)` for BeforeUnload are pinned by the
    //! Linux smoke scenarios; the generated bindings expose signatures, not the
    //! default-handler prose.

    use webkit2gtk::glib::{prelude::Cast, translate::ToGlibPtr};
    use webkit2gtk::{
        FileChooserRequestExt, PermissionRequestExt, SecurityManagerExt, SettingsExt,
        UserMediaPermissionRequestExt, WebContextExt, WebViewExt,
    };

    use super::{classify_user_media, Verdict};
    use crate::nav_policy::{permission_allowed, PermissionKind, SharedNavPolicy};
    use crate::telemetry::Telemetry;

    pub fn apply(
        window: &tauri::WebviewWindow,
        nav_policy: SharedNavPolicy,
        zoom: f64,
        telem: Telemetry,
    ) {
        let result = window.with_webview(move |platform_webview| {
            let webview = platform_webview.inner();

            if let Some(settings) = webview.settings() {
                settings.set_enable_developer_extras(false);
                settings.set_zoom_text_only(false);
            } else {
                telem.config_warn(
                    "hardening.settings",
                    "WebKitGTK settings object unavailable; developer extras and zoom mode were not changed",
                );
            }
            webview.set_zoom_level(zoom);

            // Lets the bundled pages open `file://`, which offline.html needs for its video.
            // The site gets no such right, and cannot load `tauri://` pages any more either.
            if let Some(security) = webview.context().and_then(|c| c.security_manager()) {
                security.register_uri_scheme_as_local("tauri");
            }

            // Returning true consumes the context-menu signal, so no GTK/WebKit
            // context menu (and consequently no inspect/copy/download chrome) is
            // offered by the page.
            webview.connect_context_menu(|_, _, _, _| true);

            // WebKit has no Windows-style default-dialog setting. Returning true
            // shows nothing, and WebKit then dismisses the dialog itself; calling
            // `dialog.close()` here crashes the app (WebKitGTK 2.50). BeforeUnload is
            // accepted so navigation leaves the page.
            webview.connect_script_dialog(|_, dialog| {
                if matches!(
                    dialog.dialog_type(),
                    webkit2gtk::ScriptDialogType::BeforeUnloadConfirm
                ) {
                    dialog.confirm_set_confirmed(true);
                }
                true
            });

            // B14: the print signal is the only native print entry point exposed by
            // this WebKitGTK version. Consuming it denies the operation.
            webview.connect_print(|_, _| true);

            // The system's file window shows every file, also the settings and the Google key.
            webview.connect_run_file_chooser(|_, request| {
                request.cancel();
                true
            });

            // WebKit keeps such a log-in for every later visitor until the app ends, and has no
            // way to delete it. Without one the server's own "not allowed" page opens.
            webview.connect_authenticate(|_, request| {
                // The Rust binding lacks this call. `cancel` would stop the whole load.
                // SAFETY: `request` is alive during its signal, and null means "without a log-in".
                unsafe {
                    webkit2gtk_sys::webkit_authentication_request_authenticate(
                        request.to_glib_none().0,
                        std::ptr::null_mut(),
                    )
                };
                true
            });

            let policy = nav_policy.clone();
            webview.connect_permission_request(move |_, request| {
                let verdict = if request
                    .downcast_ref::<webkit2gtk::GeolocationPermissionRequest>()
                    .is_some()
                {
                    Verdict::Kind(PermissionKind::Geolocation)
                } else if request
                    .downcast_ref::<webkit2gtk::NotificationPermissionRequest>()
                    .is_some()
                {
                    Verdict::Kind(PermissionKind::Notifications)
                } else if let Some(media) = request
                    .downcast_ref::<webkit2gtk::UserMediaPermissionRequest>()
                {
                    classify_user_media(
                        media.is_for_audio_device(),
                        media.is_for_video_device(),
                    )
                } else {
                    // Clipboard and every future/unknown WebKit request are
                    // deliberately not guessed from a runtime class name.
                    Verdict::Deny
                };

                let allowed = match verdict {
                    Verdict::Deny => false,
                    Verdict::Kind(kind) => permission_allowed(kind, policy.permissions()),
                    Verdict::Both => {
                        let permissions = &policy;
                        permission_allowed(PermissionKind::Camera, permissions.permissions())
                            && permission_allowed(
                                PermissionKind::Microphone,
                                permissions.permissions(),
                            )
                    }
                };
                if allowed {
                    request.allow();
                } else {
                    request.deny();
                }
                true
            });
        });
        if let Err(e) = result {
            eprintln!(
                "hardening: with_webview failed, Linux settings/dialog/permission policy will never apply: {e}"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiosk_core::config::schema::Permissions;

    use crate::nav_policy::permission_allowed;

    #[test]
    fn known_permission_kinds_classify_correctly() {
        assert_eq!(classify_permission_kind(2), PermissionKind::Camera);
        assert_eq!(classify_permission_kind(1), PermissionKind::Microphone);
        assert_eq!(classify_permission_kind(3), PermissionKind::Geolocation);
        assert_eq!(classify_permission_kind(4), PermissionKind::Notifications);
        assert_eq!(classify_permission_kind(6), PermissionKind::ClipboardRead);
    }

    #[test]
    fn unmapped_kinds_classify_as_other_and_are_denied() {
        // 9 == COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY, 0 == _UNKNOWN_PERMISSION: neither
        // has a `Permissions` field, so both must fall into `Other` and be denied.
        assert_eq!(classify_permission_kind(9), PermissionKind::Other);
        assert_eq!(classify_permission_kind(0), PermissionKind::Other);
        assert!(!permission_allowed(
            classify_permission_kind(9),
            &Permissions {
                camera: true,
                microphone: true,
                geolocation: true,
                notifications: true,
                clipboard_read: true,
            }
        ));
    }

    #[test]
    fn user_media_with_neither_flag_denies_outright() {
        assert_eq!(classify_user_media(false, false), Verdict::Deny);
    }

    #[test]
    fn audio_only_is_microphone_and_video_only_is_camera() {
        assert_eq!(
            classify_user_media(true, false),
            Verdict::Kind(PermissionKind::Microphone)
        );
        assert_eq!(
            classify_user_media(false, true),
            Verdict::Kind(PermissionKind::Camera)
        );
    }

    #[test]
    fn audio_and_video_requires_both_permissions() {
        assert_eq!(classify_user_media(true, true), Verdict::Both);
    }
}
