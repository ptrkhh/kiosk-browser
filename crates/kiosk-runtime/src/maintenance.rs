//! Nightly-reload timer: reloads the site once a day at a local wall-clock "HH:MM" so long-running
//! page state resets. All the DST math lives in `kiosk_core::maintenance::next_fire`; this is just
//! the loop that sleeps until the next fire and calls back.

use chrono::{Local, Utc};
use kiosk_core::maintenance::next_fire;
use tokio_util::sync::CancellationToken;

/// Runs until `cancel` fires; `hhmm: None` means the feature is off.
///
/// `reload` is called once per fire — never twice for the same calendar day, because `next_fire`
/// always returns a strictly-future instant and this loop recomputes it after every fire.
pub async fn run(hhmm: Option<String>, reload: impl Fn() + Send, cancel: CancellationToken) {
    let Some(hhmm) = hhmm else { return };
    // The settings are checked before, so there is always a next time.
    while let Some(fire) = next_fire(&hhmm, Local, Utc::now()) {
        let wait = (fire - Utc::now()).to_std().unwrap_or_default();
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep(wait) => reload(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn off_or_cancelled_it_ends_without_a_reload() {
        let cancel = CancellationToken::new();
        run(None, || panic!("it is off"), cancel.clone()).await;
        cancel.cancel();
        run(Some("04:00".into()), || panic!("cancelled"), cancel).await;
    }

    /// The clock on the wall, not UTC.
    #[tokio::test(start_paused = true)]
    async fn it_reloads_at_the_local_time() {
        let started = tokio::time::Instant::now();
        let soon = Local::now() + chrono::Duration::minutes(2);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let reload = move || {
            let _ = tx.send(started.elapsed());
        };
        let time = soon.format("%H:%M").to_string();
        let timer = tokio::spawn(run(Some(time), reload, CancellationToken::new()));
        let waited = rx.recv().await.unwrap().as_secs();
        timer.abort();
        assert!((55..=121).contains(&waited), "{waited} s");
    }
}
