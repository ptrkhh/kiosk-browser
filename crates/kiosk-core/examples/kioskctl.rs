//! Makes the `pin_hash` for the staff exit:
//!
//!   cargo run -p kiosk-core --example kioskctl -- hash-pin 4291
//!
//! Put the printed line in `kiosk.ini` under `[exit_gesture]`.

use argon2::password_hash::{PasswordHasher, SaltString};
use argon2::Argon2;

fn hash_pin(pin: &str) -> String {
    let salt = SaltString::generate(&mut argon2::password_hash::rand_core::OsRng);
    Argon2::default()
        .hash_password(pin.as_bytes(), &salt)
        .expect("argon2 hash")
        .to_string()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        // The PIN pad has only digits, so any other PIN could never be typed.
        ["hash-pin", pin] if !pin.is_empty() && pin.bytes().all(|b| b.is_ascii_digit()) => {
            println!("{}", hash_pin(pin));
        }
        _ => {
            eprintln!("usage: kioskctl hash-pin <PIN, digits only>");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_app_accepts_the_pin_that_was_hashed() {
        let hash = super::hash_pin("4291");
        assert!(kiosk_core::exit::verify_pin("4291", &hash));
        assert!(!kiosk_core::exit::verify_pin("4292", &hash));
    }
}
