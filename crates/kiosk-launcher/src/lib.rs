//! kiosk-launcher as a library, for one reason: RT-13, the integration test, drives the real
//! [`supervisor`] against a real child process, and a Rust integration test can only link a
//! lib target. `main.rs` is the only production entry point.

mod clock;
pub mod credential_acl;
pub mod job;
mod machine_id;
pub mod supervisor;
