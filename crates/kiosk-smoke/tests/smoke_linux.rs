//! Ignored Linux functional scenarios.
//!
//! The scenario assertions remain in the owning P2-A..D registers and the
//! release runner selected by KIOSK_SMOKE_DRIVER. Keeping the test bodies here
//! makes every ID visible to Cargo while refusing to turn missing compositor,
//! artifact, or fixture setup into a false pass.

use std::process::Command;

use kiosk_smoke::preflight::preflight_from_env;

fn run_scenario(id: &str) -> Result<(), String> {
    preflight_from_env().map_err(|error| format!("environment: {error:?}"))?;
    let driver = std::env::var_os("KIOSK_SMOKE_DRIVER")
        .ok_or_else(|| "environment: KIOSK_SMOKE_DRIVER is required".to_string())?;
    let status = Command::new(driver)
        .env("KIOSK_SCENARIO", id)
        .status()
        .map_err(|error| format!("scenario {id} runner: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("scenario {id} failed with {status}"))
    }
}

macro_rules! scenario {
    ($name:ident, $id:literal) => {
        #[test]
        #[ignore = "requires release artifacts and a real Linux compositor"]
        fn $name() -> Result<(), String> {
            run_scenario($id)
        }
    };
}

scenario!(scenario_1_boot_and_fullscreen, "1");
scenario!(scenario_2_navigation_block, "2");
scenario!(scenario_3_offline_fallback, "3");
scenario!(scenario_4_renderer_recovery, "4");
scenario!(scenario_5_iframe_scope, "5");
scenario!(scenario_6_profile_clear, "6");
scenario!(scenario_7_safe_boot, "7");
scenario!(scenario_8_linux_hardening, "8");
scenario!(scenario_9_egress_filter, "9");
scenario!(scenario_10_keyboard_and_print, "10");
scenario!(scenario_11_permissions, "11");
scenario!(scenario_12_systemd_inhibit_degrade, "12");
scenario!(scenario_16_idle_clear, "16");
