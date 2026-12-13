use serde::Serialize;

pub const APP_TITLE: &str = "UnLinked";
pub const APP_VERSION: &str = "3.0";

pub const REMOTE_HEADSET_KEY: &str = r"Software\Oculus\RemoteHeadset";
pub const OCULUS_HKLM_KEY: &str = r"Software\Oculus";
pub const OCULUS_INSTALL_KEY: &str = r"SOFTWARE\Oculus VR, LLC\Oculus";

pub const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");
pub const Q1_MODULE_ZIP: &[u8] = include_bytes!("../quest1_module/q1_link_104hz.zip");

#[derive(Debug, Clone, Serialize)]
pub struct Preset {
    pub key: &'static str,
    pub headset_family: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub hz: Option<u32>,
    pub bitrate: Option<u32>,
    pub dbr: Option<u32>,
    pub dbr_max: Option<u32>,
    pub encode_width: Option<u32>,
    pub hevc: Option<u32>,
    pub num_slices: Option<u32>,
    pub asw_disabled: Option<u32>,
    pub ui_rates: &'static [u32],
}

pub const PRESETS: &[Preset] = &[
    Preset {
        key: "q1-104-locked",
        headset_family: "quest1",
        label: "Quest 1 - 104 Hz low latency",
        description: "104 Hz balanced for SD835 decoder headroom (110 Mbps AVC, 2352px, DBR off)",
        hz: Some(104),
        bitrate: Some(110),
        dbr: Some(0),
        dbr_max: Some(0),
        encode_width: Some(2352),
        hevc: Some(0),
        num_slices: Some(5),
        asw_disabled: Some(1),
        ui_rates: &[90, 104],
    },
    Preset {
        key: "q1-104-hq",
        headset_family: "quest1",
        label: "Quest 1 - 104 Hz high quality",
        description: "104 Hz higher clarity (130 Mbps AVC, 2560px, DBR off)",
        hz: Some(104),
        bitrate: Some(130),
        dbr: Some(0),
        dbr_max: Some(0),
        encode_width: Some(2560),
        hevc: Some(0),
        num_slices: Some(5),
        asw_disabled: Some(1),
        ui_rates: &[90, 104],
    },
    Preset {
        key: "q1-90",
        headset_family: "quest1",
        label: "Quest 1 - 90 Hz native width",
        description: "90 Hz native encode width (150 Mbps AVC, 2880px, DBR off)",
        hz: Some(90),
        bitrate: Some(150),
        dbr: Some(0),
        dbr_max: Some(0),
        encode_width: Some(2880),
        hevc: Some(0),
        num_slices: Some(5),
        asw_disabled: Some(1),
        ui_rates: &[90, 104],
    },
    Preset {
        key: "qpro-90-locked",
        headset_family: "questpro",
        label: "Quest Pro - 90 Hz low latency",
        description: "90 Hz USB Link (300 Mbps AVC, 3664px, DBR off)",
        hz: Some(90),
        bitrate: Some(300),
        dbr: Some(0),
        dbr_max: Some(0),
        encode_width: Some(3664),
        hevc: Some(0),
        num_slices: Some(5),
        asw_disabled: Some(1),
        ui_rates: &[72, 90],
    },
    Preset {
        key: "qpro-120-locked",
        headset_family: "questpro",
        label: "Quest Pro - 120 Hz overclock",
        description: "120 Hz USB Link (300 Mbps AVC, 3664px, requires qp_refresh120/165 + timing module)",
        hz: Some(120),
        bitrate: Some(300),
        dbr: Some(0),
        dbr_max: Some(0),
        encode_width: Some(3664),
        hevc: Some(0),
        num_slices: Some(5),
        asw_disabled: Some(1),
        ui_rates: &[72, 90, 120],
    },
    Preset {
        key: "qpro-144-locked",
        headset_family: "questpro",
        label: "Quest Pro - 144 Hz overclock",
        description: "144 Hz USB Link (280 Mbps AVC, 3456px, requires qp_refresh165 + timing module)",
        hz: Some(144),
        bitrate: Some(280),
        dbr: Some(0),
        dbr_max: Some(0),
        encode_width: Some(3456),
        hevc: Some(0),
        num_slices: Some(5),
        asw_disabled: Some(1),
        ui_rates: &[72, 90, 120, 144],
    },
    Preset {
        key: "qpro-165-locked",
        headset_family: "questpro",
        label: "Quest Pro - 165 Hz overclock",
        description: "165 Hz USB Link (260 Mbps AVC, 3200px, requires qp_refresh165 + timing module)",
        hz: Some(165),
        bitrate: Some(260),
        dbr: Some(0),
        dbr_max: Some(0),
        encode_width: Some(3200),
        hevc: Some(0),
        num_slices: Some(5),
        asw_disabled: Some(1),
        ui_rates: &[72, 90, 120, 144, 165],
    },
    Preset {
        key: "qpro-180-locked",
        headset_family: "questpro",
        label: "Quest Pro - 180 Hz overclock",
        description: "180 Hz USB Link (240 Mbps AVC, 2944px, requires qp_refresh165 + timing module)",
        hz: Some(180),
        bitrate: Some(240),
        dbr: Some(0),
        dbr_max: Some(0),
        encode_width: Some(2944),
        hevc: Some(0),
        num_slices: Some(5),
        asw_disabled: Some(1),
        ui_rates: &[72, 90, 120, 144, 165, 180],
    },
    Preset {
        key: "qpro-90-hq",
        headset_family: "questpro",
        label: "Quest Pro - 90 Hz high quality",
        description: "90 Hz higher encode width & bitrate (450 Mbps AVC, 3968px, DBR off)",
        hz: Some(90),
        bitrate: Some(450),
        dbr: Some(0),
        dbr_max: Some(0),
        encode_width: Some(3968),
        hevc: Some(0),
        num_slices: Some(5),
        asw_disabled: Some(1),
        ui_rates: &[72, 90],
    },
    Preset {
        key: "qpro-72",
        headset_family: "questpro",
        label: "Quest Pro - 72 Hz clarity",
        description: "72 Hz USB Link (350 Mbps AVC, 3968px, DBR off)",
        hz: Some(72),
        bitrate: Some(350),
        dbr: Some(0),
        dbr_max: Some(0),
        encode_width: Some(3968),
        hevc: Some(0),
        num_slices: Some(5),
        asw_disabled: Some(1),
        ui_rates: &[72, 90],
    },
    Preset {
        key: "stock",
        headset_family: "quest1",
        label: "Stock - restore Meta Horizon Link defaults",
        description: "Removes custom registry overrides and restores defaults",
        hz: None,
        bitrate: None,
        dbr: None,
        dbr_max: None,
        encode_width: None,
        hevc: None,
        num_slices: None,
        asw_disabled: Some(0),
        ui_rates: &[],
    },
];

pub fn find_preset(key: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.key == key)
}

pub fn default_ui_rates(family: Option<&str>, hz: Option<u32>) -> Vec<u32> {
    let mut rates: Vec<u32> = match family {
        Some("quest1") => vec![90, 104],
        Some("questpro") => vec![72, 90, 120, 144, 165, 180],
        _ => match hz {
            Some(90 | 102 | 104) => vec![90, 104],
            Some(v) if v >= 60 => vec![v],
            _ => Vec::new(),
        },
    };
    if let Some(h) = hz {
        if (60..=180).contains(&h) && !rates.contains(&h) {
            rates.push(h);
        }
    }
    rates.sort_unstable();
    rates.dedup();
    rates
}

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
