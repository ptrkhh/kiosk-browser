//! How long nobody has used the kiosk: Windows knows it, on Linux the app notes the input GTK
//! reports.

/// Idle seconds from two 32-bit tick samples (ms since boot), wrap-safe. Both
/// `GetLastInputInfo`'s `dwTime` AND `GetTickCount` are 32-bit `DWORD`s that wrap
/// every ~49.7 days, so `now.wrapping_sub(last)` cancels the wrap correctly as long as
/// the true idle interval is under 49.7 days (always true for any real reset
/// threshold). MUST stay same-width: subtracting the 32-bit `dwTime` from 64-bit
/// `GetTickCount64` inflates the result by k*2^32 ms permanently after the first
/// wraparound (~50 days uptime), wedging idle_secs at billions so the latch never
/// re-arms and idle reset silently dies for the rest of uptime.
#[cfg_attr(not(windows), allow(dead_code))]
fn idle_secs_from_ticks(now_tick_ms32: u32, last_input_tick_ms32: u32) -> u64 {
    (now_tick_ms32.wrapping_sub(last_input_tick_ms32) / 1000) as u64
}

#[cfg(not(windows))]
pub use kiosk_runtime::idle::{idle_secs, note_activity};

/// Seconds since the last system-wide keyboard/mouse input, via `GetLastInputInfo`
/// (`dwTime` = 32-bit tick count at last input) and `GetTickCount` (32-bit current
/// tick count) — same-width so [`idle_secs_from_ticks`]'s wrapping subtraction is
/// correct across the ~49.7-day `DWORD` wraparound. Falls back to "not idle" (0) if
/// the Win32 call fails, rather than risking a false idle-fire off garbage data.
#[cfg(windows)]
pub fn idle_secs() -> u64 {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if unsafe { GetLastInputInfo(&mut info) }.as_bool() {
        idle_secs_from_ticks(unsafe { GetTickCount() }, info.dwTime)
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::idle_secs_from_ticks;

    #[test]
    fn idle_secs_is_wrap_safe_across_the_32bit_tick_boundary() {
        // No wrap, ordinary case.
        assert_eq!(idle_secs_from_ticks(200_000, 20_000), 180); // 180 s idle

        // The wraparound the old 64-vs-32 subtraction got wrong: last input just
        // before the u32 boundary, `now` just past it. True idle is ~1 s (5 ms +
        // 995 ms), NOT billions. Fails against `GetTickCount64() - dwTime`, passes
        // with same-width wrapping arithmetic.
        assert_eq!(idle_secs_from_ticks(5, u32::MAX - 995), 1);
    }
}
