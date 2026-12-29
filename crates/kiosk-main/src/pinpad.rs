//! The PIN pad's command: checks the PIN and, when it is right, ends the app with code 86.

pub use kiosk_runtime::pinpad::PinPadState;
use kiosk_runtime::pinpad::{now_unix, PinResult};

/// The Tauri command `pinpad.html` invokes (`invoke('verify_pin', {pin})`).
#[tauri::command]
pub fn verify_pin(pin: String, state: tauri::State<PinPadState>) -> PinResult {
    let result = state.attempt(&pin, now_unix());

    // Exit AFTER the persist above: the success-reset lockout should be durable on
    // disk before the process that reset it goes away (spec exit-code-86 + SEC-05).
    if matches!(result, PinResult::Ok) {
        crate::selfwatch::end_process(86);
    }
    result
}
