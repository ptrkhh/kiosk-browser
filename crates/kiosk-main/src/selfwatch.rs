//! The app checks itself. A thread of its own ends the process when no page ever comes up or
//! when the screen stops answering, with an exit code that tells the launcher why
//! (`kiosk_core::watchdog`). The launcher then starts the app again.
//!
//! shortcut: a process that is frozen as a whole (suspended, say) freezes this thread too, and
//! nothing notices. Add a check from outside if that ever happens on a device.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use kiosk_core::watchdog::{EXIT_HANG, EXIT_NO_READY, EXIT_SAFE_RETRY, SAFE_RETRY_S};
use tauri::WebviewWindow;

/// Set by `nav::install` once the first page is up, whichever page that is: a device that
/// boots offline shows the offline page and is fine.
pub type Ready = Arc<OnceLock<WebviewWindow>>;

/// How long the first page may take.
const STARTUP_GRACE: Duration = Duration::from_secs(90);
const CHECK_EVERY: Duration = Duration::from_secs(5);
const ANSWER_WITHIN: Duration = Duration::from_secs(3);
/// Misses are counted, not seconds: waking up from sleep must not look like a hang.
const MISS_LIMIT: u32 = 3;

/// `safe` is the launcher's `--safe`: the safe page gives way to the site after a while.
pub fn spawn(ready: Ready, safe: bool) {
    std::thread::spawn(move || {
        let code = watch(
            STARTUP_GRACE,
            safe.then_some(Duration::from_secs(SAFE_RETRY_S)),
            CHECK_EVERY,
            || ready.get().is_some(),
            || ready.get().is_some_and(answers),
        );
        // No message here: a stderr that is closed or locked would stop this thread for good.
        // The launcher logs the code.
        end_process(code)
    });
}

/// Returns the code to exit with, once there is a reason to.
fn watch(
    startup_grace: Duration,
    safe_retry: Option<Duration>,
    check_every: Duration,
    ready: impl Fn() -> bool,
    mut answers: impl FnMut() -> bool,
) -> i32 {
    let started = Instant::now();
    while !ready() {
        if started.elapsed() >= startup_grace {
            return EXIT_NO_READY;
        }
        std::thread::sleep(check_every);
    }
    let mut misses = 0;
    while misses < MISS_LIMIT {
        std::thread::sleep(check_every);
        if safe_retry.is_some_and(|after| started.elapsed() >= after) {
            return EXIT_SAFE_RETRY;
        }
        misses = if answers() { 0 } else { misses + 1 };
    }
    EXIT_HANG
}

/// One round trip through the UI thread and the page's own process. WebView2 also reports a page
/// that hangs, but only after somebody touches it, and `Reload()` does not help then.
fn answers(window: &WebviewWindow) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    let webview = window.clone();
    let asked = window.run_on_main_thread(move || {
        let _ = webview.with_webview(move |platform_webview| {
            #[cfg(windows)]
            // Safety: plain COM calls on the thread that owns the web view.
            unsafe {
                use webview2_com::ExecuteScriptCompletedHandler;

                let answer = ExecuteScriptCompletedHandler::create(Box::new(move |result, _| {
                    let _ = tx.send(result.is_ok());
                    Ok(())
                }));
                if let Ok(webview2) = platform_webview.controller().CoreWebView2() {
                    let _ = webview2.ExecuteScript(windows::core::w!("0"), &answer);
                }
            }
            #[cfg(not(windows))]
            {
                use webkit2gtk::WebViewExt;

                #[allow(deprecated)]
                platform_webview.inner().run_javascript(
                    "0",
                    None::<&webkit2gtk::gio::Cancellable>,
                    move |result| {
                        let _ = tx.send(result.is_ok());
                    },
                );
            }
        });
    });
    asked.is_ok() && rx.recv_timeout(ANSWER_WITHIN).unwrap_or(false)
}

/// Ends the process without any clean-up, which could wait forever for a lock that another
/// thread held. The launcher waits for this process, so every planned exit must go through here.
pub(crate) fn end_process(code: i32) -> ! {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        // Safety: a plain Win32 call on this process's own pseudo handle.
        let _ = unsafe { TerminateProcess(GetCurrentProcess(), code as u32) };
        std::process::abort()
    }
    #[cfg(not(windows))]
    {
        extern "C" {
            fn _exit(code: i32) -> !;
        }
        // Safety: libc's `_exit` takes any code and never returns.
        unsafe { _exit(code) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = Duration::from_millis(5);
    const LONG: Duration = Duration::from_secs(60);

    #[test]
    fn no_page_within_the_grace_period_ends_the_app() {
        let started = Instant::now();
        let grace = Duration::from_millis(50);
        assert_eq!(watch(grace, None, TICK, || false, || true), EXIT_NO_READY);
        assert!(started.elapsed() >= grace);
    }

    #[test]
    fn three_missed_answers_in_a_row_are_a_hang() {
        let mut answers = [true, false, false, true, false, false, false]
            .into_iter()
            .fuse();
        let mut asked = 0;
        let code = watch(
            LONG,
            None,
            TICK,
            || true,
            || {
                asked += 1;
                answers.next().expect("must have ended by now")
            },
        );
        assert_eq!(code, EXIT_HANG);
        assert_eq!(asked, 7, "an answer in between starts the count again");
    }

    #[test]
    fn the_safe_page_ends_itself_after_a_while() {
        let retry = Some(Duration::from_millis(50));
        assert_eq!(watch(LONG, retry, TICK, || true, || true), EXIT_SAFE_RETRY);
    }
}
