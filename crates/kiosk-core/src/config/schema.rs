//! Every setting, with its default. In `kiosk.ini` they are all on one level: the groups below only
//! exist in the code, so a name must not be used twice.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(flatten)]
    pub device: Device,
    #[serde(flatten)]
    pub content: Content,
    #[serde(flatten)]
    pub display: Display,
    #[serde(flatten)]
    pub input: Input,
    #[serde(flatten)]
    pub network: Network,
    #[serde(flatten)]
    pub maintenance: Maintenance,
    #[serde(flatten)]
    pub logging: Logging,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Device {
    /// The address of the site, the only required setting. `{device_id}` in it becomes the
    /// device's name.
    pub url: String,
    /// The device's name in the logs. `None`: the computer's own ID.
    pub device_id: Option<String>,
    /// Where the device stands, for the logs.
    pub site: String,
    /// The Google Cloud project. `None`: the one in the key file.
    pub project_id: Option<String>,
    /// How long the first page may take.
    pub startup_grace_s: u64,
    /// After this long the launcher forgets earlier crashes.
    pub healthy_run_s: u64,
}

impl Default for Device {
    fn default() -> Self {
        Device {
            url: String::new(),
            device_id: None,
            site: "kiosk".into(),
            project_id: None,
            startup_grace_s: 90,
            healthy_run_s: 120,
        }
    }
}

/// What the site may use, default-deny (spec §7 M9).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Permissions {
    pub camera: bool,
    pub microphone: bool,
    pub geolocation: bool,
    pub notifications: bool,
    pub clipboard_read: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Content {
    pub allowlist: Vec<String>,
    pub scheme_allowlist: Vec<String>,
    pub zoom: f64,
    pub idle_reset_seconds: u64,
    pub clear_data_on_reset: bool,
    #[serde(flatten)]
    pub permissions: Permissions,
}

impl Default for Content {
    fn default() -> Self {
        Content {
            allowlist: Vec::new(),
            scheme_allowlist: Vec::new(),
            zoom: 1.0,
            idle_reset_seconds: 180,
            clear_data_on_reset: true,
            permissions: Permissions::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Display {
    pub cursor_autohide_seconds: u64,
    pub monitor: u32,
    pub keep_awake: bool,
    /// Time without input until the screen saver plays. 0: never.
    pub screensaver_seconds: u64,
}

impl Default for Display {
    fn default() -> Self {
        Display {
            cursor_autohide_seconds: 5,
            monitor: 0,
            keep_awake: true,
            screensaver_seconds: 0,
        }
    }
}

/// Where the taps of the staff exit must land.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GestureRegion {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Center,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Input {
    pub allow_text_selection: bool,
    /// Without it there is no staff exit (spec cfg-12).
    pub pin_hash: Option<String>,
    pub exit_taps: u8,
    pub exit_corner: GestureRegion,
}

impl Default for Input {
    fn default() -> Self {
        Input {
            allow_text_selection: false,
            pin_hash: None,
            exit_taps: 7,
            exit_corner: GestureRegion::TopLeft,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Network {
    pub connectivity_check_url: String,
    pub probe_online_s: u64,
    pub probe_offline_s: u64,
}

impl Default for Network {
    fn default() -> Self {
        Network {
            connectivity_check_url: "https://www.gstatic.com/generate_204".into(),
            probe_online_s: 30,
            probe_offline_s: 10,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Maintenance {
    pub nightly_reload: Option<String>,
    pub restart_app: Option<String>,
    pub timezone: Option<String>,
    pub max_webview_mem_mb: u64,
}

impl Default for Maintenance {
    fn default() -> Self {
        Maintenance {
            nightly_reload: None,
            restart_app: None,
            timezone: None,
            max_webview_mem_mb: 1500,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UrlDetail {
    Path,
    Host,
    Full,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Logging {
    #[serde(rename = "log_level")]
    pub level: String,
    #[serde(rename = "log_max_mb")]
    pub max_mb: u64,
    #[serde(rename = "log_url_detail")]
    pub url_detail: UrlDetail,
    pub health_sample_s: u64,
}

impl Default for Logging {
    fn default() -> Self {
        Logging {
            level: "info".into(),
            max_mb: 50,
            url_detail: UrlDetail::Path,
            health_sample_s: 60,
        }
    }
}
