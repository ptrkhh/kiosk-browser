//! The machine's own ID, used when `kiosk.ini` leaves `device_id` empty.
//!
//! A copy of the reader in kiosk-main's `main.rs`: both programs must log under the same
//! device id, and the design keeps operating system calls out of `kiosk-core`.

#[cfg(windows)]
pub fn machine_id() -> Option<String> {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

    let mut bytes = 0;
    // Safety: fixed registry paths; first call sizes the buffer, second writes only that size.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Cryptography"),
            w!("MachineGuid"),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut bytes),
        )
        .ok()
        .ok()?;
        let mut value = vec![0u16; bytes as usize / 2];
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Cryptography"),
            w!("MachineGuid"),
            RRF_RT_REG_SZ,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
        .ok()
        .ok()?;
        value.truncate(value.iter().position(|&c| c == 0).unwrap_or(value.len()));
        String::from_utf16(&value).ok()
    }
}

/// Pure, host-tested: the `/etc/machine-id` contents → a device id, or `None` when the
/// file is empty/whitespace. Split out of `machine_id` so the trimming rule is testable
/// without an `/etc` fixture.
#[cfg(not(windows))]
fn parse_machine_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// systemd's `/etc/machine-id` (spec §4). Absent or unreadable degrades exactly as the
/// Windows missing-MachineGuid path does — `None`, no panic, boot continues.
#[cfg(not(windows))]
pub fn machine_id() -> Option<String> {
    parse_machine_id(&std::fs::read_to_string("/etc/machine-id").ok()?)
}
