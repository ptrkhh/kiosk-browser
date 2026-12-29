//! What the desktop app and the Android app have in common around `kiosk-core`: the start from
//! the settings, the driver of the state machine, the timers, the connection check, the logs, the
//! staff PIN and the navigation rules. No Tauri and no calls of one operating system in here.

pub mod boot;
pub mod driver;
pub mod gesture;
pub mod health;
pub mod idle;
pub mod maintenance;
pub mod nav_policy;
pub mod pinpad;
pub mod probe;
pub mod retry;
pub mod telemetry;
