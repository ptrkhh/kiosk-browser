//! The driver actor + `EffectSink` seam: executes the FSM's effects. Wired into
//! `main.rs` (Task 6): `TauriSink` is the production `EffectSink`, constructed there
//! together with a `Driver` and spawned via [`run`].

use kiosk_core::app::state::{Effect, Event as AppEvent, Machine};
use tokio::sync::mpsc;
use tokio::time::{sleep_until, Duration, Instant};
use tokio_util::sync::CancellationToken;

/// Executes the effects the FSM returns. The production impl (`TauriSink`, Task 6) drives
/// the webview; tests use a recording fake. Sync: the webview marshals internally.
pub trait EffectSink {
    fn dispatch(&mut self, effect: Effect);
}

/// Owns the single `Machine`. Not `Sync`; lives inside the driver task alone.
pub struct Driver {
    pub machine: Machine,
}

impl Driver {
    pub fn handle(&mut self, event: AppEvent, sink: &mut dyn EffectSink) {
        for effect in self.machine.on(event) {
            sink.dispatch(effect);
        }
    }
}

/// How long the site may take to appear. A server that takes the connection and never answers is
/// no failure for the browser. Less than the self-check gives the first page.
const SHOWN_WITHIN: Duration = Duration::from_secs(60);
/// A page that dies twice within this time would do it again.
const DIED_AGAIN: Duration = Duration::from_secs(60);

/// The driver task: drains the event channel until the channel closes or cancellation.
pub async fn run(
    mut rx: mpsc::Receiver<AppEvent>,
    mut driver: Driver,
    mut sink: Box<dyn EffectSink + Send>,
    cancel: CancellationToken,
) {
    let mut waiting: Option<Instant> = None;
    let mut died: Option<Instant> = None;
    loop {
        let now = Instant::now();
        waiting = driver.machine.is_waiting().then(|| waiting.unwrap_or(now));
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = sleep_until(waiting.unwrap_or(now) + SHOWN_WITHIN), if waiting.is_some() => {
                driver.handle(AppEvent::NavigationFailed, sink.as_mut());
            }
            maybe = rx.recv() => match maybe {
                Some(event @ (AppEvent::PageDied | AppEvent::FrameDied)) => {
                    let last = died.replace(Instant::now());
                    let again = last.is_some_and(|at| at.elapsed() < DIED_AGAIN);
                    let event = match (again, event) {
                        (false, _) => AppEvent::PageDied,
                        (true, AppEvent::FrameDied) => continue, // the rest of the page still works
                        (true, _) => AppEvent::PageDiedAgain,
                    };
                    driver.handle(event, sink.as_mut());
                }
                Some(event) => driver.handle(event, sink.as_mut()),
                None => break,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiosk_core::app::state::{Effect, Event as AppEvent, Machine, MachineConfig};

    #[derive(Default)]
    struct RecordingSink {
        effects: Vec<Effect>,
    }
    impl EffectSink for RecordingSink {
        fn dispatch(&mut self, effect: Effect) {
            self.effects.push(effect);
        }
    }

    fn cfg() -> MachineConfig {
        MachineConfig { idle_clear: false }
    }

    #[test]
    fn boot_with_config_navigates_home() {
        let mut d = Driver {
            machine: Machine::new(cfg()),
        };
        let mut sink = RecordingSink::default();
        d.handle(
            AppEvent::ConfigApplied {
                url: "https://home.test/".into(),
            },
            &mut sink,
        );
        assert_eq!(
            sink.effects,
            vec![Effect::Navigate("https://home.test/".into())]
        );
    }

    /// Sends what the driver does to the test.
    struct Seen(mpsc::UnboundedSender<Effect>);
    impl EffectSink for Seen {
        fn dispatch(&mut self, effect: Effect) {
            let _ = self.0.send(effect);
        }
    }

    const HOME: &str = "https://home.test/";

    fn running() -> (mpsc::Sender<AppEvent>, mpsc::UnboundedReceiver<Effect>) {
        let (tx, rx) = mpsc::channel(8);
        let (seen, effects) = mpsc::unbounded_channel();
        let machine = Machine::new(cfg());
        tokio::spawn(run(
            rx,
            Driver { machine },
            Box::new(Seen(seen)),
            CancellationToken::new(),
        ));
        tx.try_send(AppEvent::ConfigApplied { url: HOME.into() })
            .unwrap();
        (tx, effects)
    }

    async fn after(seconds: u64) {
        tokio::time::sleep(Duration::from_secs(seconds)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_that_never_answers_gives_the_offline_video() {
        let (tx, mut effects) = running();
        after(59).await;
        assert_eq!(effects.try_recv(), Ok(Effect::Navigate(HOME.into())));
        tx.try_send(AppEvent::ConfigApplied { url: HOME.into() })
            .unwrap(); // no new chance
        assert!(effects.try_recv().is_err());
        after(2).await;
        assert_eq!(effects.try_recv(), Ok(Effect::ShowVideo));
        after(600).await;
        assert!(effects.try_recv().is_err(), "once");
    }

    #[tokio::test(start_paused = true)]
    async fn a_site_on_the_screen_has_no_time_limit() {
        let (tx, mut effects) = running();
        after(59).await;
        tx.try_send(AppEvent::SiteShown).unwrap();
        after(3600).await;
        assert_eq!(effects.try_recv(), Ok(Effect::Navigate(HOME.into())));
        assert!(effects.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_that_dies_twice_in_a_minute_gives_the_offline_video() {
        let (tx, mut effects) = running();
        for wait in [0, 61] {
            after(wait).await;
            tx.try_send(AppEvent::PageDied).unwrap();
            tx.try_send(AppEvent::SiteShown).unwrap();
        }
        after(1).await;
        for _ in 0..3 {
            assert_eq!(effects.try_recv(), Ok(Effect::Navigate(HOME.into())));
        }
        tx.try_send(AppEvent::PageDied).unwrap();
        after(1).await;
        assert_eq!(effects.try_recv(), Ok(Effect::ShowVideo));
    }

    #[tokio::test(start_paused = true)]
    async fn a_frame_that_keeps_dying_does_not_take_the_site_away() {
        let (tx, mut effects) = running();
        for _ in 0..3 {
            tx.try_send(AppEvent::SiteShown).unwrap();
            tx.try_send(AppEvent::FrameDied).unwrap();
            after(5).await;
        }
        for _ in 0..2 {
            assert_eq!(effects.try_recv(), Ok(Effect::Navigate(HOME.into())));
        }
        assert!(effects.try_recv().is_err(), "opened again once");
    }
}
