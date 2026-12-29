//! Brings the site back after a failed load. The prober only speaks up when the network goes
//! or returns, so a site that fails while the network is fine needs this timer.

use std::time::Duration;

use kiosk_core::app::state::Event as AppEvent;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub const EVERY: Duration = Duration::from_secs(300);

/// The state machine ignores this while the site is on screen.
pub async fn run(
    home_url: String,
    every: Duration,
    tx: mpsc::Sender<AppEvent>,
    cancel: CancellationToken,
) {
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep(every) => {}
        }
        let url = home_url.clone();
        let _ = tx.send(AppEvent::ConfigApplied { url }).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn the_site_is_retried_every_period() {
        let (tx, mut rx) = mpsc::channel(8);
        let cancel = CancellationToken::new();
        let task = tokio::spawn(run("https://a.test/".into(), EVERY, tx, cancel.clone()));
        let retry = AppEvent::ConfigApplied {
            url: "https://a.test/".into(),
        };

        tokio::time::sleep(EVERY - Duration::from_secs(1)).await;
        assert!(rx.try_recv().is_err(), "nothing before the first period");
        for _ in 0..2 {
            tokio::time::sleep(EVERY).await;
            assert_eq!(rx.try_recv(), Ok(retry.clone()));
            assert!(rx.try_recv().is_err(), "one retry per period");
        }

        cancel.cancel();
        task.await.unwrap();
    }
}
