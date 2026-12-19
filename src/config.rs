pub const APP_TITLE: &str = "UnLinked";
pub const APP_VERSION: &str = "3.1";

pub const REMOTE_HEADSET_KEY: &str = r"Software\Oculus\RemoteHeadset";
pub const OCULUS_HKLM_KEY: &str = r"Software\Oculus";
pub const OCULUS_INSTALL_KEY: &str = r"SOFTWARE\Oculus VR, LLC\Oculus";

pub const Q1_DISCORD_URL: &str = "https://discord.gg/6JSH88u2Rd";
pub const Q1_DISCORD_CHANNEL: &str = "#community-methods";
pub const QPRO_OC_URL: &str = "https://github.com/CreoleVR/quest-pro-display-overclock";

pub const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");
pub const Q1_MODULE_ZIP: &[u8] = include_bytes!("../quest1_module/q1_link_104hz.zip");

pub fn supported_headset_info(device_code: &str) -> Option<(&'static str, &'static str, u32, u32)> {
    match device_code.to_ascii_lowercase().as_str() {
        "monterey" => Some(("quest1", "Meta Quest 1", 60, 104)),
        "seacliff" => Some(("questpro", "Meta Quest Pro", 60, 180)),
        _ => None,
    }
}

pub fn unsupported_headset_name(device_code: &str) -> Option<&'static str> {
    match device_code.to_ascii_lowercase().as_str() {
        "hollywood" => Some("Meta Quest 2"),
        "eureka" => Some("Meta Quest 3"),
        "panther" => Some("Meta Quest 3S"),
        _ => None,
    }
}
