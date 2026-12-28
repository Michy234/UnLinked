use serde::{Deserialize, Serialize};

pub const APP_TITLE: &str = "UnLinked";
pub const APP_VERSION: &str = "5.2.1";

pub const REMOTE_HEADSET_KEY: &str = r"Software\Oculus\RemoteHeadset";
pub const OCULUS_HKLM_KEY: &str = r"Software\Oculus";
pub const OCULUS_INSTALL_KEY: &str = r"SOFTWARE\Oculus VR, LLC\Oculus";

pub const Q1_DISCORD_URL: &str = "https://discord.gg/6JSH88u2Rd";
pub const Q1_DISCORD_CHANNEL: &str = "#community-methods";
pub const MONTEREY_CLUB_NAME: &str = "Monterey Club";
pub const QUESTSTACK_REPO_URL: &str = "https://github.com/starseed12345/QuestStack";
pub const QUESTSTACK_RELEASES_API: &str =
    "https://api.github.com/repos/starseed12345/QuestStack/releases/latest";
pub const QPRO_OC_URL: &str = "https://github.com/CreoleVR/quest-pro-display-overclock";
pub const REPO_URL: &str = "https://github.com/Michy234/UnLinked";
pub const REPO_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/Michy234/UnLinked/releases/latest";

pub const Q1_EXTRA_RATES: &[u32] = &[72, 90, 104];
pub const Q3_EXTRA_RATES: &[u32] = &[144, 165, 200, 207, 240];
pub const Q3_SCALING_THRESHOLD_HZ: u32 = 207;
pub const Q3_MIN_HZ: u32 = 60;
pub const Q3_MAX_HZ: u32 = 240;

pub const HOOK_DLL_NAME: &str = "ovr_timing_hook.dll";

pub const ICON_DARK_PNG: &[u8] = include_bytes!("../assets/icon_dark.png");
pub const ICON_LIGHT_PNG: &[u8] = include_bytes!("../assets/icon_light.png");
pub const QUEST1_PNG: &[u8] = include_bytes!("../assets/quest1.png");
pub const QUESTPRO_PNG: &[u8] = include_bytes!("../assets/questpro.png");
pub const QUEST3_PNG: &[u8] = include_bytes!("../assets/quest3.png");
pub const Q1_MODULE_ZIP: &[u8] = include_bytes!("../quest1_module/q1_link_104hz.zip");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetMode {
    Quest1,
    QuestPro,
    Quest3,
}

impl TargetMode {
    pub fn as_family(self) -> &'static str {
        match self {
            TargetMode::Quest1 => "quest1",
            TargetMode::QuestPro => "questpro",
            TargetMode::Quest3 => "quest3",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            TargetMode::Quest1 => "Meta Quest 1",
            TargetMode::QuestPro => "Meta Quest Pro",
            TargetMode::Quest3 => "Meta Quest 3",
        }
    }

    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "quest1" | "q1" | "monterey" => Some(TargetMode::Quest1),
            "questpro" | "qpro" | "qp" | "seacliff" => Some(TargetMode::QuestPro),
            "quest3" | "q3" | "eureka" => Some(TargetMode::Quest3),
            _ => None,
        }
    }

    pub fn from_device_code(code: &str) -> Option<Self> {
        match code.to_ascii_lowercase().as_str() {
            "monterey" => Some(TargetMode::Quest1),
            "seacliff" => Some(TargetMode::QuestPro),
            "eureka" => Some(TargetMode::Quest3),
            _ => None,
        }
    }
}

pub fn supported_headset_info(device_code: &str) -> Option<(&'static str, &'static str, u32, u32)> {
    match device_code.to_ascii_lowercase().as_str() {
        "monterey" => Some(("quest1", "Meta Quest 1", 60, 104)),
        "seacliff" => Some(("questpro", "Meta Quest Pro", 60, 180)),
        "eureka" => Some(("quest3", "Meta Quest 3", 60, 240)),
        _ => None,
    }
}

pub fn unsupported_headset_name(device_code: &str) -> Option<&'static str> {
    match device_code.to_ascii_lowercase().as_str() {
        "hollywood" => Some("Meta Quest 2"),
        "panther" => Some("Meta Quest 3S"),
        _ => None,
    }
}
