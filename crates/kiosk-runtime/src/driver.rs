//! The driver actor + `EffectSink` seam: executes the FSM's effects. Wired into
//! `main.rs` (Task 6): `TauriSink` is the production `EffectSink`, constructed there
//! together with a `Driver` and spawned via [`run`].

use kiosk_core::app::state::{Effect, Event as AppEvent, Machine};
use tokio::sync::mpsc;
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

/// The driver task: drains the event channel until the channel closes or cancellation.
pub async fn run(
    mut rx: mpsc::Receiver<AppEvent>,
    mut driver: Driver,
    mut sink: Box<dyn EffectSink + Send>,
    cancel: CancellationToken,
) {
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            maybe = rx.recv() => match maybe {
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
}
