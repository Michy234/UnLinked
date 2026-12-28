use serde::Serialize;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

use crate::adb::{
    apply_headset_refresh_props, clear_q3_refresh_props, deploy_q1_timing_module,
    deploy_qpro_timing_module, detect_adb_headset, enable_all_refresh_rates_adb,
    reboot_headset_adb, remove_headset_timing_module_if_connected, AdbStatus,
};
use crate::asar::{
    check_asar_status, read_ui_hook_config, remove_ui_hook_files, save_ui_hook_config,
    AsarStatus, StreamOverrides, UiHookConfig,
};
use crate::config::{
    TargetMode, Q1_DISCORD_CHANNEL, Q1_DISCORD_URL, Q1_EXTRA_RATES, Q3_EXTRA_RATES, Q3_MAX_HZ,
    Q3_MIN_HZ, Q3_SCALING_THRESHOLD_HZ, QPRO_OC_URL,
};
use crate::hook::{self, HookStatus};
use crate::logger;
use crate::win32::{
    delete_hkcu_refresh_rate, get_service_status, is_admin, kill_horizon_client_processes,
    read_asw_disabled, read_hkcu_remote_headset, run_elevated_ops, write_hkcu_remote_headset,
    ElevatedOps, RemoteHeadsetReg,
};

#[derive(Debug, Clone, Serialize)]
pub struct FullStatus {
    pub registry: RemoteHeadsetReg,
    pub asw_disabled: Option<u32>,
    pub ovr_service: String,
    pub asar: AsarStatus,
    pub ui_hook: UiHookConfig,
    pub adb: AdbStatus,
    pub hook: HookStatus,
    pub patch_installed: bool,
}

impl FullStatus {
    pub fn is_mode_installed(&self, mode: TargetMode) -> bool {
        self.asar.version == "v2"
            && self.ui_hook.hook_exists
            && self
                .ui_hook
                .enabled_headsets
                .iter()
                .any(|h| h == mode.as_family())
    }
}

pub fn max_hz_for_mode(mode: TargetMode) -> u32 {
    match mode {
        TargetMode::Quest1 => 104,
        TargetMode::QuestPro => 180,
        TargetMode::Quest3 => Q3_MAX_HZ,
    }
}

pub fn stream_overrides_from_reg(reg: &RemoteHeadsetReg) -> StreamOverrides {
    StreamOverrides {
        bitrate_mbps: reg.bitrate_mbps,
        dbr: reg.dbr,
        dbr_max: reg.dbr_max,
        encode_width: reg.encode_width,
        app_width: reg.app_width,
        hevc: reg.hevc,
        num_slices: reg.num_slices,
    }
}

pub fn apply_stream_overrides_to_reg(reg: &mut RemoteHeadsetReg, ov: &StreamOverrides) {
    reg.bitrate_mbps = ov.bitrate_mbps;
    reg.dbr = ov.dbr;
    reg.dbr_max = ov.dbr_max;
    reg.encode_width = ov.encode_width;
    reg.app_width = ov.app_width;
    reg.hevc = ov.hevc;
    reg.num_slices = ov.num_slices;
}

pub const Q1_DEFAULT_ENCODE_WIDTH: u32 = 2064;
pub const Q1_DEFAULT_BITRATE_MBPS: u32 = 120;
pub const Q1_DEFAULT_DBR_MAX_MBPS: u32 = 250;
pub const Q1_DEFAULT_NUM_SLICES: u32 = 5;

/// Verified SD835-safe Quest 1 default stream profile for locked 104 Hz PCVR
/// (~7.0 ms decode p50 / ~9.0 ms p95 under the 9.615 ms frame budget).
pub fn quest1_default_stream_overrides() -> StreamOverrides {
    StreamOverrides {
        bitrate_mbps: Some(Q1_DEFAULT_BITRATE_MBPS),
        dbr: Some(0),
        dbr_max: Some(Q1_DEFAULT_DBR_MAX_MBPS),
        encode_width: Some(Q1_DEFAULT_ENCODE_WIDTH),
        app_width: None,
        hevc: Some(0),
        num_slices: Some(Q1_DEFAULT_NUM_SLICES),
    }
}

/// Core per-headset swap logic (pure for unit testing): saves the previous owner's
/// stream overrides into `cfg.stream_map[prev_fam]` (or `"quest3"` if unowned but
/// Quest 3-shaped) and applies the target headset's own overrides (Quest 1 defaults
/// to the verified 104 Hz SD835 profile when unset; Quest Pro stays clean/stock).
pub fn swap_stream_profile_in_config(
    cfg: &mut UiHookConfig,
    cur_reg: &mut RemoteHeadsetReg,
    target_fam: &str,
) -> bool {
    let prev_fam = cfg
        .active_stream_family
        .as_deref()
        .map(|s| s.to_ascii_lowercase());
    if prev_fam.as_deref() == Some(target_fam) {
        return false;
    }
    let cur_ov = stream_overrides_from_reg(cur_reg);
    match prev_fam.as_deref() {
        Some(pf @ ("quest1" | "questpro" | "quest3")) => {
            if cur_ov.is_empty() {
                cfg.stream_map.remove(pf);
            } else {
                cfg.stream_map.insert(pf.to_string(), cur_ov);
            }
        }
        _ => {
            if cur_ov.is_likely_quest3() {
                cfg.stream_map.insert("quest3".to_string(), cur_ov);
            }
        }
    }
    let target_ov = if target_fam == "quest1" {
        match cfg.stream_map.get("quest1").cloned() {
            Some(ov) if !ov.is_empty() => ov,
            _ => {
                let d = quest1_default_stream_overrides();
                cfg.stream_map.insert("quest1".to_string(), d.clone());
                d
            }
        }
    } else {
        cfg.stream_map.get(target_fam).cloned().unwrap_or_default()
    };
    apply_stream_overrides_to_reg(cur_reg, &target_ov);
    cfg.active_stream_family = Some(target_fam.to_string());
    true
}

/// Ensures `HKCU\Software\Oculus\RemoteHeadset` matches the currently connected headset:
/// - `RefreshRate` never exceeds the headset's supported maximum (restoring `activeHzMap[fam]`).
/// - Stream overrides (`BitrateMbps`, `DBR`, `DBRMax`, `EncodeWidth`, `AppWidth`, `HEVC`, `NumSlices`)
///   are strictly per-headset via `streamMap[fam]`, so Quest 3's 5-slice / 3104 / 250 Mbps overrides
///   never leak onto Quest 1 or Quest Pro.
pub fn sync_registry_hz_for_connected_headset(adb: &AdbStatus) -> Option<String> {
    if !adb.connected || !adb.supported {
        return None;
    }
    let dev_code = adb.device_code.as_deref()?;
    let mode = TargetMode::from_device_code(dev_code)?;
    let fam = mode.as_family();
    let max_hz = max_hz_for_mode(mode);

    let mut reg = read_hkcu_remote_headset();
    let mut cfg = read_ui_hook_config();
    let mut notes = Vec::new();
    let mut reg_dirty = false;
    let mut cfg_dirty = false;

    let prev_stream_fam = cfg.active_stream_family.clone();
    if swap_stream_profile_in_config(&mut cfg, &mut reg, fam) {
        reg_dirty = true;
        cfg_dirty = true;
        let target_is_empty = cfg.stream_map.get(fam).is_none_or(|o| o.is_empty());
        notes.push(if target_is_empty {
            format!(
                "Stream profile swap ({} -> {fam}): cleared overrides for stock {}.",
                prev_stream_fam.as_deref().unwrap_or("none"),
                mode.display_name()
            )
        } else {
            format!(
                "Stream profile swap ({} -> {fam}): restored saved {} overrides.",
                prev_stream_fam.as_deref().unwrap_or("none"),
                mode.display_name()
            )
        });
    } else if fam == "quest1"
        && cfg.stream_map.get("quest1").is_none_or(|o| o.is_empty())
        && stream_overrides_from_reg(&reg).is_empty()
    {
        let d = quest1_default_stream_overrides();
        apply_stream_overrides_to_reg(&mut reg, &d);
        cfg.stream_map.insert("quest1".to_string(), d);
        cfg.active_stream_family = Some("quest1".to_string());
        reg_dirty = true;
        cfg_dirty = true;
        notes.push(format!(
            "Applied default Quest 1 stream profile ({Q1_DEFAULT_ENCODE_WIDTH}, {Q1_DEFAULT_BITRATE_MBPS} Mbps, DBR off, H.264 {Q1_DEFAULT_NUM_SLICES}-slice)."
        ));
    }

    let saved_for_fam = cfg
        .active_hz_map
        .get(fam)
        .copied()
        .filter(|&h| (60..=max_hz).contains(&h));

    if let Some(cur_hz) = reg.refresh_rate {
        if cur_hz > max_hz {
            match saved_for_fam {
                Some(target_hz) => {
                    reg.refresh_rate = Some(target_hz);
                    reg_dirty = true;
                    cfg.active_hz = Some(target_hz);
                    cfg.headset_family = Some(fam.to_string());
                    cfg_dirty = true;
                    notes.push(format!(
                        "Switched RefreshRate {cur_hz} -> {target_hz} Hz for {} (avoiding -6100).",
                        mode.display_name()
                    ));
                }
                None => {
                    reg.refresh_rate = None;
                    reg_dirty = true;
                    cfg.active_hz = None;
                    cfg.headset_family = Some(fam.to_string());
                    cfg_dirty = true;
                    notes.push(format!(
                        "Cleared out-of-range RefreshRate ({cur_hz} Hz > {max_hz} Hz) for {}.",
                        mode.display_name()
                    ));
                }
            }
        } else if cfg.headset_family.as_deref() != Some(fam) {
            if let Some(target_hz) = saved_for_fam {
                if cur_hz != target_hz {
                    reg.refresh_rate = Some(target_hz);
                    reg_dirty = true;
                    notes.push(format!(
                        "Switched RefreshRate {cur_hz} -> {target_hz} Hz for {} (restored saved rate).",
                        mode.display_name()
                    ));
                }
                cfg.active_hz = Some(target_hz);
            }
            cfg.headset_family = Some(fam.to_string());
            cfg_dirty = true;
        }
    } else if cfg.headset_family.as_deref() != Some(fam) {
        if let Some(target_hz) = saved_for_fam {
            reg.refresh_rate = Some(target_hz);
            reg_dirty = true;
            cfg.active_hz = Some(target_hz);
            notes.push(format!(
                "Restored RefreshRate = {target_hz} Hz for {}.",
                mode.display_name()
            ));
        }
        cfg.headset_family = Some(fam.to_string());
        cfg_dirty = true;
    }

    if !reg_dirty && !cfg_dirty {
        return None;
    }
    if reg_dirty {
        if let Err(e) = write_hkcu_remote_headset(&reg) {
            logger::log_event("SYNC", &format!("Failed to sync RemoteHeadset for {fam}: {e}"));
            return None;
        }
    }
    if cfg_dirty {
        let _ = save_ui_hook_config(&cfg);
    }
    let msg = notes.join(" ");
    logger::log_event("SYNC", &msg);
    Some(msg)
}

pub fn download_adb_action() -> (bool, Vec<String>) {
    match crate::adb::ensure_adb_downloaded() {
        Ok(adb_path) => {
            if let Err(e) = crate::asar::save_adb_path_in_config(&adb_path) {
                logger::log_event("ADB", &format!("Warning saving adbPath to config: {e}"));
            }
            let msg = format!(
                "Downloaded official Android platform-tools (adb.exe) to {}.",
                adb_path.display()
            );
            logger::log_event("ADB", &msg);
            (true, vec![msg])
        }
        Err(e) => {
            logger::log_event("ADB", &e);
            (false, vec![e])
        }
    }
}

pub fn get_full_status(asar_path: &Path, adb_path: Option<&str>) -> FullStatus {
    let asar = check_asar_status(asar_path);
    let adb = detect_adb_headset(adb_path);
    let _ = sync_registry_hz_for_connected_headset(&adb);
    let ui_hook = read_ui_hook_config();
    let patch_installed =
        asar.version == "v2" && ui_hook.hook_exists && !ui_hook.enabled_headsets.is_empty();
    FullStatus {
        registry: read_hkcu_remote_headset(),
        asw_disabled: read_asw_disabled(),
        ovr_service: get_service_status("OVRService"),
        asar,
        ui_hook,
        adb,
        hook: hook::query_hook_status(),
        patch_installed,
    }
}

pub fn format_status_report(asar_path: &Path, adb_path: Option<&str>) -> String {
    let st = get_full_status(asar_path, adb_path);
    let r = &st.registry;
    let opt = |v: Option<u32>| v.map(|x| x.to_string()).unwrap_or_else(|| "None".to_string());

    let mut lines = vec![
        format!(
            "Patch status: {}",
            if st.patch_installed { "INSTALLED" } else { "NOT INSTALLED" }
        ),
        format!("OVRService State: {}", st.ovr_service),
        format!(
            "HKCU\\Software\\Oculus\\RemoteHeadset\\RefreshRate = {}",
            opt(r.refresh_rate)
        ),
        format!("HKLM\\Software\\Oculus\\AswDisabled = {}", opt(st.asw_disabled)),
        String::new(),
        "=== Meta Horizon Client UI (app.asar + Hook) ===".to_string(),
        format!("  Path: {}", st.asar.path),
    ];

    if let Some(err) = &st.asar.error {
        lines.push(format!("  Error: {err}"));
    } else {
        lines.push(format!(
            "  Patch version: {} ({}/{} ok, {} pending, {} unknown) | Backup: {}",
            st.asar.version,
            st.asar.patched,
            st.asar.total,
            st.asar.pending,
            st.asar.unknown,
            st.asar.backup_exists
        ));
    }
    lines.push(format!(
        "  UI hook ({}): enabled={:?}, q1Rates={:?}, qproRates={:?}, q3Rates={:?}, activeHz={}",
        if st.ui_hook.hook_exists { "present" } else { "missing" },
        st.ui_hook.enabled_headsets,
        st.ui_hook.extra_rates,
        st.ui_hook.qpro_extra_rates,
        st.ui_hook.q3_extra_rates,
        opt(st.ui_hook.active_hz)
    ));
    lines.push(String::new());
    lines.push("=== Quest 3 PC Hook (ovr_timing_hook.dll) ===".to_string());
    let loaded_str = match st.hook.hook_loaded {
        Some(true) => "YES",
        Some(false) => "NO",
        None => "unknown (run as Admin or OVRServer stopped)",
    };
    lines.push(format!(
        "  DLL present: {} | OVRServer running: {} (PID {}) | Hook loaded: {} | Watcher running: {}",
        st.hook.dll_exists,
        st.hook.ovr_running,
        opt(st.hook.ovr_pid),
        loaded_str,
        st.hook.watcher_running
    ));
    lines.push(String::new());
    lines.push("=== Connected Headset (ADB) ===".to_string());
    if st.adb.connected {
        let sup = if st.adb.supported { "supported" } else { "UNSUPPORTED" };
        lines.push(format!(
            "  {} ({}, serial {}, {})",
            st.adb.device_name.as_deref().unwrap_or("Unknown"),
            st.adb.device_code.as_deref().unwrap_or("unknown"),
            st.adb.serial.as_deref().unwrap_or("?"),
            sup
        ));
        lines.push(format!(
            "  panel_max_fps={}, xrs_hmdconfig_size={}, debug.oculus.refreshRate={}",
            opt(st.adb.panel_max_fps),
            st.adb
                .xrs_hmdconfig_size
                .map(|s| format!("{s} B"))
                .unwrap_or_else(|| "unknown".to_string()),
            if st.adb.refresh_rate.is_empty() { "(unset)" } else { &st.adb.refresh_rate }
        ));
        if st.adb.device_code.as_deref() == Some("monterey") {
            let boot_str = match st.adb.q1_boot_kind {
                crate::adb::Quest1BootKind::Hz104 => "104 Hz retimed",
                crate::adb::Quest1BootKind::Hz90 => "90 Hz retimed",
                crate::adb::Quest1BootKind::Stock => {
                    "STOCK (72 Hz max - retimed boot image required)"
                }
                crate::adb::Quest1BootKind::Unknown => "unknown",
            };
            let mod_str = if st.adb.timing_module_pending_reboot {
                "installed (REBOOT HEADSET to activate)"
            } else {
                match st.adb.timing_module_installed {
                    Some(true) => "active",
                    Some(false) => "NOT active (install q1_link_104hz before >72 Hz)",
                    None => "unknown (root needed)",
                }
            };
            lines.push(format!("  Quest 1 boot image: {boot_str} | Timing module: {mod_str}"));
            if st.adb.retimed_boot_detected == Some(false) {
                lines.push(format!(
                    "  Get the 90/104 Hz boot patch on Discord in {Q1_DISCORD_CHANNEL}: {Q1_DISCORD_URL}"
                ));
            }
        }
        if st.adb.device_code.as_deref() == Some("seacliff") {
            let oc_str = match st.adb.oc_module.as_deref() {
                Some(m) => format!("{m} (panel max {} Hz)", st.adb.panel_max_fps.unwrap_or(120)),
                None => format!("stock ({} Hz max)", st.adb.panel_max_fps.unwrap_or(90)),
            };
            let mod_str = if st.adb.timing_module_pending_reboot {
                "installed (REBOOT HEADSET to activate)"
            } else {
                match st.adb.timing_module_installed {
                    Some(true) => "active",
                    Some(false) => "NOT active (install qpro_link_oc before >90 Hz)",
                    None => "unknown (root needed)",
                }
            };
            let cac = if st.adb.cac_mode.is_empty() { "default" } else { &st.adb.cac_mode };
            lines.push(format!("  Quest Pro display OC: {oc_str} | cac_mode={cac} | Timing module: {mod_str}"));
        }
        if st.adb.device_code.as_deref() == Some("eureka") {
            let fs_str = if st.adb.force_display_scaling.is_empty() {
                "0"
            } else {
                &st.adb.force_display_scaling
            };
            let mode_str = if fs_str == "1" {
                "scaled 3104x1664 (>207 Hz)"
            } else {
                "native 4128x2208 (<=207 Hz)"
            };
            lines.push(format!(
                "  Quest 3 scaling: forceDisplayScaling={fs_str} ({mode_str}) | No root required"
            ));
        }
        if let Some(reason) = &st.adb.unsupported_reason {
            lines.push(format!("  Warning: {reason}"));
        }
    } else {
        lines.push(format!(
            "  {}",
            st.adb.error.as_deref().unwrap_or("Not connected")
        ));
    }

    lines.join("\n")
}

pub fn install_headset_timing_module(adb_path: Option<&str>) -> (bool, Vec<String>) {
    logger::log_event("MODULE", "Starting standalone headset timing module install");
    let mut logs = Vec::new();
    let adb_info = detect_adb_headset(adb_path);

    if !adb_info.connected {
        let msg = adb_info
            .error
            .unwrap_or_else(|| "No headset connected over ADB.".to_string());
        logger::log_event("MODULE", &msg);
        return (false, vec![msg]);
    }
    if !adb_info.supported {
        let msg = adb_info.unsupported_reason.unwrap_or_else(|| {
            "Unsupported headset connected. UnLinked supports Meta Quest 1, Meta Quest Pro, and Meta Quest 3.".to_string()
        });
        logger::log_event("MODULE", &msg);
        return (false, vec![msg]);
    }

    let dev_code = adb_info.device_code.as_deref().unwrap_or("");
    let res = match dev_code {
        "monterey" => {
            if adb_info.retimed_boot_detected == Some(false) {
                let msg = format!(
                    "Stock Quest 1 boot image detected (72 Hz max). Flash a 90/104 Hz retimed boot image first from Discord in {Q1_DISCORD_CHANNEL}: {Q1_DISCORD_URL}"
                );
                logger::log_event("MODULE", &msg);
                return (false, vec![msg]);
            }
            if adb_info.timing_module_installed == Some(true) {
                let msg = "Quest 1 timing module (q1_link_104hz) is already active on the headset.".to_string();
                logger::log_event("MODULE", &msg);
                return (true, vec![msg]);
            }
            if adb_info.timing_module_pending_reboot {
                logs.push("Timing module q1_link_104hz is staged in Magisk; rebooting headset automatically to activate it.".to_string());
                match reboot_headset_adb(adb_info.adb_path.as_deref(), adb_info.serial.as_deref()) {
                    Ok(m) => logs.push(m),
                    Err(e) => logs.push(format!("ACTION REQUIRED ON HEADSET: {e}")),
                }
                logger::log_lines("MODULE", &logs);
                return (true, logs);
            }
            deploy_q1_timing_module(adb_path)
        }
        "seacliff" => {
            let panel_max = adb_info.panel_max_fps.unwrap_or(90);
            if adb_info.oc_module.is_none() && panel_max <= 90 {
                let msg = format!(
                    "Stock Meta Quest Pro detected ({panel_max} Hz max). Install CreoleVR/quest-pro-display-overclock (qp_refresh120 or qp_refresh165) in Magisk first: {QPRO_OC_URL}"
                );
                logger::log_event("MODULE", &msg);
                return (false, vec![msg]);
            }
            if adb_info.timing_module_installed == Some(true) {
                let msg = "Quest Pro timing module (qpro_link_oc) is already active on the headset.".to_string();
                logger::log_event("MODULE", &msg);
                return (true, vec![msg]);
            }
            if adb_info.timing_module_pending_reboot {
                logs.push("Timing module qpro_link_oc is staged in Magisk; rebooting headset automatically to activate it.".to_string());
                match reboot_headset_adb(adb_info.adb_path.as_deref(), adb_info.serial.as_deref()) {
                    Ok(m) => logs.push(m),
                    Err(e) => logs.push(format!("ACTION REQUIRED ON HEADSET: {e}")),
                }
                logger::log_lines("MODULE", &logs);
                return (true, logs);
            }
            deploy_qpro_timing_module(adb_path)
        }
        "eureka" => {
            let msg = "Meta Quest 3 does NOT need root or a Magisk timing module. UnLinked unlocks 144-240 Hz via the PC hook (ovr_timing_hook.dll) and ADB debug.oculus.* properties.".to_string();
            logger::log_event("MODULE", &msg);
            return (true, vec![msg]);
        }
        other => {
            let msg = format!("Unsupported headset '{other}'.");
            logger::log_event("MODULE", &msg);
            return (false, vec![msg]);
        }
    };

    match res {
        Ok(deploy) => {
            logs.push(deploy.message);
            match enable_all_refresh_rates_adb(adb_path) {
                Ok(m) => logs.push(m),
                Err(e) => logs.push(format!("Warning: {e}")),
            }
            if deploy.installed_automatically {
                match reboot_headset_adb(adb_info.adb_path.as_deref(), adb_info.serial.as_deref()) {
                    Ok(m) => logs.push(m),
                    Err(e) => logs.push(format!("ACTION REQUIRED ON HEADSET: {e}")),
                }
            }
            logger::log_lines("MODULE", &logs);
            (true, logs)
        }
        Err(e) => {
            logs.push(e);
            logger::log_lines("MODULE", &logs);
            (false, logs)
        }
    }
}

pub fn quest1_extra_rates(panel_max_fps: Option<u32>) -> Vec<u32> {
    match panel_max_fps {
        Some(fps) if fps > 72 && fps < 104 => vec![72, 90],
        _ => vec![72, 90, 104],
    }
}

pub fn is_q1_root_missing(adb_info: &AdbStatus) -> bool {
    adb_info.connected
        && adb_info.device_code.as_deref() == Some("monterey")
        && !adb_info.root_available
}

pub fn is_allowed_queststack_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://github.com/starseed12345/queststack/releases/download/")
        || lower.starts_with("https://objects.githubusercontent.com/")
}

fn find_queststack_exe(dir: &Path) -> Option<PathBuf> {
    let preferred = dir.join("QuestStack.exe");
    if preferred.is_file() {
        return Some(preferred);
    }
    let mut stack = vec![dir.to_path_buf()];
    let mut fallback = None;
    while let Some(cur) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if name.contains("queststack") {
                    return Some(path);
                }
                if !name.contains("unins") && fallback.is_none() {
                    fallback = Some(path);
                }
            }
        }
    }
    fallback
}

fn launch_queststack_exe(exe: &Path) -> Result<String, String> {
    let parent = exe.parent().unwrap_or_else(|| Path::new("."));
    std::process::Command::new(exe)
        .current_dir(parent)
        .spawn()
        .map_err(|e| format!("Failed to launch QuestStack ({}): {e}", exe.display()))?;
    Ok(format!("Launched QuestStack ({}).", exe.display()))
}

pub fn download_and_launch_queststack_action() -> (bool, Vec<String>) {
    use crate::config::{QUESTSTACK_RELEASES_API, QUESTSTACK_REPO_URL};
    let install_dir = crate::win32::get_oculus_local_dir().join("QuestStack");
    if let Some(exe) = find_queststack_exe(&install_dir) {
        logger::log_event("QUESTSTACK", &format!("Launching cached {}", exe.display()));
        return match launch_queststack_exe(&exe) {
            Ok(m) => (true, vec![m]),
            Err(e) => (false, vec![e]),
        };
    }

    let curl = std::env::var("SystemRoot")
        .map(|r| std::path::PathBuf::from(r).join("System32").join("curl.exe"))
        .ok()
        .filter(|p| p.is_file())
        .unwrap_or_else(|| std::path::PathBuf::from("curl.exe"));
    let tar = std::env::var("SystemRoot")
        .map(|r| std::path::PathBuf::from(r).join("System32").join("tar.exe"))
        .ok()
        .filter(|p| p.is_file())
        .unwrap_or_else(|| std::path::PathBuf::from("tar.exe"));

    logger::log_event("QUESTSTACK", "Fetching latest QuestStack release metadata");
    let api_out = std::process::Command::new(&curl)
        .args([
            "--proto", "=https",
            "--proto-redir", "=https",
            "--tlsv1.2",
            "--fail", "--silent", "--show-error", "--location",
            "--max-time", "25",
            "-H", "Accept: application/vnd.github+json",
            "-H", "User-Agent: UnLinked",
            QUESTSTACK_RELEASES_API,
        ])
        .creation_flags(crate::win32::CREATE_NO_WINDOW)
        .output();
    let api_bytes = match api_out {
        Ok(o) if o.status.success() => o.stdout,
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            return (
                false,
                vec![format!(
                    "Failed to check QuestStack release ({err}). Download manually: {QUESTSTACK_REPO_URL}"
                )],
            );
        }
        Err(e) => {
            return (
                false,
                vec![format!(
                    "curl.exe error ({e}). Download QuestStack manually: {QUESTSTACK_REPO_URL}"
                )],
            );
        }
    };

    let json: serde_json::Value = match serde_json::from_slice(&api_bytes) {
        Ok(v) => v,
        Err(e) => {
            return (
                false,
                vec![format!(
                    "Invalid QuestStack release JSON ({e}). Download manually: {QUESTSTACK_REPO_URL}"
                )],
            );
        }
    };
    let dl_url = json
        .get("assets")
        .and_then(|a| a.as_array())
        .and_then(|arr| {
            arr.iter().find_map(|item| {
                let name = item.get("name")?.as_str()?.to_ascii_lowercase();
                if name.contains("windows") && name.ends_with(".zip") {
                    item.get("browser_download_url")?.as_str().map(String::from)
                } else {
                    None
                }
            })
        });
    let Some(dl_url) = dl_url else {
        return (
            false,
            vec![format!(
                "No Windows x64 zip found in latest QuestStack release. Download manually: {QUESTSTACK_REPO_URL}"
            )],
        );
    };
    if !is_allowed_queststack_url(&dl_url) {
        return (
            false,
            vec![format!(
                "Blocked unexpected QuestStack download URL: {dl_url}"
            )],
        );
    }

    let _ = std::fs::remove_dir_all(&install_dir);
    if let Err(e) = std::fs::create_dir_all(&install_dir) {
        return (false, vec![format!("Failed to create {}: {e}", install_dir.display())]);
    }
    let zip_path = install_dir.join("QuestStack-windows-x64.zip");
    logger::log_event("QUESTSTACK", &format!("Downloading {dl_url}"));
    let dl_out = std::process::Command::new(&curl)
        .args([
            "--proto", "=https",
            "--proto-redir", "=https",
            "--tlsv1.2",
            "--fail", "--silent", "--show-error", "--location",
            "--max-time", "180",
            "-o", &zip_path.to_string_lossy(),
            &dl_url,
        ])
        .creation_flags(crate::win32::CREATE_NO_WINDOW)
        .output();
    match dl_out {
        Ok(o) if o.status.success() => {}
        Ok(o) => {
            let _ = std::fs::remove_file(&zip_path);
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            return (false, vec![format!("QuestStack download failed: {err}")]);
        }
        Err(e) => {
            let _ = std::fs::remove_file(&zip_path);
            return (false, vec![format!("QuestStack download error: {e}")]);
        }
    }

    let tar_out = std::process::Command::new(&tar)
        .args([
            "-xf",
            &zip_path.to_string_lossy(),
            "-C",
            &install_dir.to_string_lossy(),
        ])
        .creation_flags(crate::win32::CREATE_NO_WINDOW)
        .output();
    let _ = std::fs::remove_file(&zip_path);
    match tar_out {
        Ok(o) if o.status.success() => {}
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            return (false, vec![format!("Failed to extract QuestStack zip: {err}")]);
        }
        Err(e) => {
            return (false, vec![format!("Failed to run tar.exe: {e}")]);
        }
    }

    let Some(exe) = find_queststack_exe(&install_dir) else {
        return (
            false,
            vec![format!(
                "Extracted QuestStack, but no executable was found in {}.",
                install_dir.display()
            )],
        );
    };
    logger::log_event("QUESTSTACK", &format!("Extracted and launching {}", exe.display()));
    match launch_queststack_exe(&exe) {
        Ok(m) => (true, vec![m]),
        Err(e) => (false, vec![e]),
    }
}

pub fn validate_q1_boot_for_target_hz(
    adb_info: &AdbStatus,
    desired_hz: Option<u32>,
) -> Result<(), String> {
    use crate::adb::Quest1BootKind;
    let wanted = match desired_hz {
        Some(90) => "90 Hz",
        Some(104) => "104 Hz",
        _ => "90 Hz / 104 Hz",
    };
    if adb_info.q1_boot_kind == Quest1BootKind::Stock || adb_info.retimed_boot_detected == Some(false)
    {
        return Err(format!(
            "Stock Quest 1 boot image detected (72 Hz max). You must flash the {wanted} retimed boot image first. Follow the guide on Discord in {Q1_DISCORD_CHANNEL}: {Q1_DISCORD_URL}"
        ));
    }
    match (desired_hz, adb_info.q1_boot_kind) {
        (Some(104), Quest1BootKind::Hz90) => Err(format!(
            "Boot image mismatch: you chose 104 Hz, but your Quest 1 currently has a 90 Hz boot image flashed. Refusing to flash the timing module. Download and flash the 104 Hz boot image first from Discord in {Q1_DISCORD_CHANNEL}: {Q1_DISCORD_URL}"
        )),
        (Some(90), Quest1BootKind::Hz104) => Err(format!(
            "Boot image mismatch: you chose 90 Hz, but your Quest 1 currently has a 104 Hz boot image flashed. Refusing to flash the timing module (selecting 90 Hz on a 104 Hz boot image can cause a black screen). Download and flash the 90 Hz boot image first from Discord in {Q1_DISCORD_CHANNEL}: {Q1_DISCORD_URL}"
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
pub fn install_patch(
    asar_path: &Path,
    adb_path: Option<&str>,
    force: bool,
    restart_service: bool,
) -> (bool, Vec<String>) {
    install_patch_for_target(asar_path, adb_path, None, force, restart_service)
}

pub fn install_patch_for_target(
    asar_path: &Path,
    adb_path: Option<&str>,
    target: Option<TargetMode>,
    force: bool,
    restart_service: bool,
) -> (bool, Vec<String>) {
    install_patch_for_target_with_q1_hz(asar_path, adb_path, target, None, force, restart_service)
}

pub fn install_patch_for_target_with_q1_hz(
    asar_path: &Path,
    adb_path: Option<&str>,
    target: Option<TargetMode>,
    q1_target_hz: Option<u32>,
    force: bool,
    restart_service: bool,
) -> (bool, Vec<String>) {
    logger::log_event(
        "INSTALL",
        &format!(
            "Starting install_patch (target={target:?}, asar={}, force={force}, restart={restart_service})",
            asar_path.display()
        ),
    );
    let mut logs = Vec::new();
    let adb_info = detect_adb_headset(adb_path);

    let effective_target = target.or_else(|| {
        if adb_info.connected && adb_info.supported {
            adb_info
                .device_code
                .as_deref()
                .and_then(TargetMode::from_device_code)
        } else {
            None
        }
    });

    if adb_info.connected {
        if !adb_info.supported {
            let msg = adb_info.unsupported_reason.unwrap_or_else(|| {
                "Unsupported headset connected. UnLinked supports Meta Quest 1, Meta Quest Pro, and Meta Quest 3.".to_string()
            });
            logger::log_event("INSTALL", &msg);
            return (false, vec![msg]);
        }

        let dev_code = adb_info.device_code.as_deref().unwrap_or("");
        if let Some(selected) = target {
            if TargetMode::from_device_code(dev_code) != Some(selected) && !force {
                let msg = format!(
                    "Connected headset is {} ({dev_code}), but {} mode is selected. Switch headset mode or disconnect the other headset.",
                    adb_info.device_name.as_deref().unwrap_or(dev_code),
                    selected.display_name()
                );
                logger::log_event("INSTALL", &msg);
                return (false, vec![msg]);
            }
        }

        match dev_code {
            "monterey" => {
                logger::log_event(
                    "INSTALL",
                    &format!(
                        "Quest 1 boot image detected: {} (panel_max_fps={:?}, target_hz={:?})",
                        adb_info.q1_boot_kind.label(),
                        adb_info.panel_max_fps,
                        q1_target_hz
                    ),
                );
                if !force {
                    if is_q1_root_missing(&adb_info) {
                        let msg = format!(
                            "Meta Quest 1 is not rooted yet. Root it first using QuestStack ({}), then re-check and flash the retimed boot image.",
                            crate::config::QUESTSTACK_REPO_URL
                        );
                        logger::log_event("INSTALL", &msg);
                        return (false, vec![msg]);
                    }
                    if let Err(msg) = validate_q1_boot_for_target_hz(&adb_info, q1_target_hz) {
                        logger::log_event("INSTALL", &msg);
                        return (false, vec![msg]);
                    }
                }
            }
            "seacliff" => {
                let panel_max = adb_info.panel_max_fps.unwrap_or(90);
                if adb_info.oc_module.is_none() && panel_max <= 90 && !force {
                    let msg = format!(
                        "Stock Meta Quest Pro detected ({panel_max} Hz max). Install CreoleVR/quest-pro-display-overclock (qp_refresh120 or qp_refresh165) in Magisk first: {QPRO_OC_URL}"
                    );
                    logger::log_event("INSTALL", &msg);
                    return (false, vec![msg]);
                }
            }
            "eureka" => {
                // Quest 3 needs no root, Magisk module, or retimed boot image.
            }
            other => {
                let msg = format!(
                    "Unsupported headset '{other}'. UnLinked supports Meta Quest 1, Meta Quest Pro, and Meta Quest 3."
                );
                logger::log_event("INSTALL", &msg);
                return (false, vec![msg]);
            }
        }
    }

    let asar_info = check_asar_status(asar_path);
    if !asar_info.exists {
        let msg = format!(
            "Meta Horizon Link app.asar not found at {}.",
            asar_path.display()
        );
        logger::log_event("INSTALL", &msg);
        return (false, vec![msg]);
    }
    if asar_info.unknown > 0 {
        let msg = format!(
            "Cannot patch app.asar: {}",
            asar_info
                .error
                .clone()
                .unwrap_or_else(|| "pattern mismatch in app.asar".to_string())
        );
        logger::log_event("INSTALL", &msg);
        return (false, vec![msg]);
    }

    let prev_hook = read_ui_hook_config();
    let current_reg = read_hkcu_remote_headset();
    let resolved_adb_path = adb_info.adb_path.as_deref();
    let is_q3 = effective_target == Some(TargetMode::Quest3);

    if is_q3 {
        if adb_info.connected && adb_info.device_code.as_deref() == Some("eureka") {
            let sync_res = if let Some(hz) = current_reg
                .refresh_rate
                .filter(|&h| (Q3_MIN_HZ..=Q3_MAX_HZ).contains(&h))
            {
                apply_headset_refresh_props(adb_path, hz)
            } else {
                enable_all_refresh_rates_adb(adb_path)
            };
            match sync_res {
                Ok(m) => logs.push(m),
                Err(e) => logs.push(format!("Warning: {e}")),
            }
        } else {
            logs.push(
                "IMPORTANT: Quest 3 is not connected over ADB. USB Debugging (ADB) is required to push debug.oculus.allRefreshRates, debug.oculus.refreshRate, and debug.oculus.forceDisplayScaling (0 for <=207 Hz native 4128x2208, 1 for >207 Hz scaled 3104x1664).".to_string(),
            );
        }

        let active_hz = current_reg
            .refresh_rate
            .filter(|&hz| (Q3_MIN_HZ..=Q3_MAX_HZ).contains(&hz));
        let mut new_cfg = prev_hook.clone();
        if !new_cfg.enabled_headsets.iter().any(|h| h == "quest3") {
            new_cfg.enabled_headsets.push("quest3".to_string());
        }
        new_cfg.q3_extra_rates = Q3_EXTRA_RATES.to_vec();
        if let Some(hz) = new_cfg.custom_hz {
            if !new_cfg.q3_extra_rates.contains(&hz) {
                new_cfg.q3_extra_rates.push(hz);
            }
        }
        if new_cfg.extra_rates.is_empty() {
            new_cfg.extra_rates = Q1_EXTRA_RATES.to_vec();
        }
        if let Some(hz) = active_hz {
            new_cfg.active_hz = Some(hz);
            new_cfg.active_hz_map.insert("quest3".to_string(), hz);
        }
        new_cfg.headset_family = Some("quest3".to_string());
        if resolved_adb_path.is_some() {
            new_cfg.adb_path = resolved_adb_path.map(|s| s.to_string());
        }
        if let Err(e) = save_ui_hook_config(&new_cfg) {
            logs.push(e);
            logger::log_lines("INSTALL", &logs);
            return (false, logs);
        }
        logs.push(format!(
            "Enabled Quest 3 in Meta Horizon Client UI ({Q3_EXTRA_RATES:?} Hz + Custom Hz). Active headsets: {:?}.",
            new_cfg.enabled_headsets
        ));

        match hook::extract_hook_dll() {
            Ok(p) => logs.push(format!("Extracted PC hook DLL to {}.", p.display())),
            Err(e) => {
                logs.push(e);
                logger::log_lines("INSTALL", &logs);
                return (false, logs);
            }
        }

        if let Ok(true) = ensure_forced_five_slices() {
            logs.push("Applied Quest 3 stream defaults (H.264 5-slice, 200 Mbps, 3664 Encode Width).".to_string());
        }

        let mut elev_ops = ElevatedOps::default();
        if asar_info.pending > 0 {
            elev_ops.asar_action = Some("patch".to_string());
            elev_ops.asar_path = Some(asar_path.to_string_lossy().to_string());
        } else {
            logs.push(format!(
                "Meta Horizon UI is already patched (V2 {}/{}).",
                asar_info.patched, asar_info.total
            ));
        }
        if restart_service {
            elev_ops.kill_client = true;
            elev_ops.restart_service = true;
        }
        elev_ops.inject_hook = true;

        match run_elevated_ops(&elev_ops) {
            Ok(msgs) => logs.extend(msgs),
            Err(err_msg) => {
                for line in err_msg.lines() {
                    logs.push(line.to_string());
                }
                if prev_hook.hook_exists {
                    let _ = save_ui_hook_config(&prev_hook);
                } else {
                    remove_ui_hook_files();
                }
                logs.push("Rolled back the UI hook because the elevated step did not finish.".to_string());
                logger::log_lines("INSTALL", &logs);
                return (false, logs);
            }
        }

        logs.push(
            "Done. Select 144, 165, 200, 207, 240, or Custom Hz inside Meta Horizon Link -> Devices -> Graphics Preferences. Start the auto-inject watcher if OVRService restarts later.".to_string(),
        );
        logger::log_lines("INSTALL", &logs);
        return (true, logs);
    }

    let mut needs_reboot = false;
    let mut manual_module_required = false;
    let mut offline_adb = false;
    let (family, extra_rates): (&str, Vec<u32>) = if !adb_info.connected {
        offline_adb = true;
        logs.push(
            "IMPORTANT: Headset timing module (q1_link_104hz on Quest 1, qpro_link_oc on Quest Pro) was NOT verified or installed because no headset was connected over ADB. Selecting a refresh rate above 72 Hz without the active timing module on the headset will crash OVRServer and cause Meta Horizon Link to bootloop.".to_string(),
        );
        let fam = effective_target.map(TargetMode::as_family).unwrap_or("quest1");
        (fam, Q1_EXTRA_RATES.to_vec())
    } else {
        let dev_code = adb_info.device_code.as_deref().unwrap_or("");
        let (fam, rates) = match dev_code {
            "monterey" => {
                if adb_info.timing_module_installed == Some(true) {
                    logs.push("Quest 1 timing module (q1_link_104hz) is already active.".to_string());
                } else if adb_info.timing_module_pending_reboot {
                    logs.push(
                        "Timing module q1_link_104hz is staged in Magisk and will be activated by rebooting the headset at the end of the patch.".to_string(),
                    );
                    needs_reboot = true;
                } else {
                    match deploy_q1_timing_module(adb_path) {
                        Ok(deploy) => {
                            logs.push(deploy.message);
                            if deploy.installed_automatically {
                                needs_reboot = true;
                            } else {
                                manual_module_required = true;
                            }
                        }
                        Err(e) => {
                            logs.push(e);
                            logger::log_lines("INSTALL", &logs);
                            return (false, logs);
                        }
                    }
                }
                let rates = match q1_target_hz {
                    Some(90) => vec![72, 90],
                    Some(104) => vec![72, 104],
                    _ => quest1_extra_rates(adb_info.panel_max_fps),
                };
                ("quest1", rates)
            }
            "seacliff" => {
                let panel_max = adb_info.panel_max_fps.unwrap_or(90);
                if adb_info.timing_module_installed == Some(true) {
                    logs.push("Quest Pro timing module (qpro_link_oc) is already active.".to_string());
                } else if adb_info.timing_module_pending_reboot {
                    logs.push(
                        "Timing module qpro_link_oc is staged in Magisk and will be activated by rebooting the headset at the end of the patch.".to_string(),
                    );
                    needs_reboot = true;
                } else {
                    match deploy_qpro_timing_module(adb_path) {
                        Ok(deploy) => {
                            logs.push(deploy.message);
                            if deploy.installed_automatically {
                                needs_reboot = true;
                            } else {
                                manual_module_required = true;
                            }
                        }
                        Err(e) => {
                            logs.push(e);
                            logger::log_lines("INSTALL", &logs);
                            return (false, logs);
                        }
                    }
                }
                let rates = if adb_info.oc_module.as_deref() == Some("qp_refresh165") || panel_max >= 165 {
                    vec![72, 90, 100, 110, 120, 144, 165, 180]
                } else {
                    vec![72, 90, 100, 110, 120]
                };
                ("questpro", rates)
            }
            _ => unreachable!("unsupported headset returned early"),
        };

        match enable_all_refresh_rates_adb(adb_path) {
            Ok(m) => logs.push(m),
            Err(e) => logs.push(format!("Warning: {e}")),
        }
        if let Some(hz) = current_reg.refresh_rate.filter(|&h| (Q3_MIN_HZ..=180).contains(&h)) {
            let is_non_std = (dev_code == "monterey" && hz > 72) || (dev_code == "seacliff" && hz > 90);
            if is_non_std {
                match apply_headset_refresh_props(adb_path, hz) {
                    Ok(m) => logs.push(m),
                    Err(e) => logs.push(format!("Warning: {e}")),
                }
            }
        }

        (fam, rates)
    };

    let active_hz = current_reg
        .refresh_rate
        .filter(|&hz| (60..=180).contains(&hz) && (!adb_info.connected || extra_rates.contains(&hz)));

    let mut new_cfg = prev_hook.clone();
    if !new_cfg.enabled_headsets.iter().any(|h| h == family) {
        new_cfg.enabled_headsets.push(family.to_string());
    }
    if family == "questpro" {
        new_cfg.qpro_extra_rates = extra_rates.clone();
    } else {
        new_cfg.extra_rates = extra_rates.clone();
    }
    if new_cfg.q3_extra_rates.is_empty() {
        new_cfg.q3_extra_rates = Q3_EXTRA_RATES.to_vec();
    }
    if let Some(hz) = active_hz {
        new_cfg.active_hz = Some(hz);
        new_cfg.active_hz_map.insert(family.to_string(), hz);
    }
    new_cfg.headset_family = Some(family.to_string());
    if resolved_adb_path.is_some() {
        new_cfg.adb_path = resolved_adb_path.map(|s| s.to_string());
    }

    if let Err(e) = save_ui_hook_config(&new_cfg) {
        logs.push(e);
        logger::log_lines("INSTALL", &logs);
        return (false, logs);
    }
    logs.push(format!(
        "Enabled {family} in Meta Horizon Client UI ({extra_rates:?} Hz). Active headsets: {:?}.",
        new_cfg.enabled_headsets
    ));

    match hook::extract_hook_dll() {
        Ok(p) => logs.push(format!("Extracted session hook DLL to {}.", p.display())),
        Err(e) => logs.push(format!("Warning extracting session hook DLL: {e}")),
    }

    let mut elev_ops = ElevatedOps {
        inject_hook: true,
        ..Default::default()
    };
    if asar_info.pending > 0 {
        elev_ops.asar_action = Some("patch".to_string());
        elev_ops.asar_path = Some(asar_path.to_string_lossy().to_string());
    } else {
        logs.push(format!(
            "Meta Horizon UI is already patched (V2 {}/{}).",
            asar_info.patched, asar_info.total
        ));
    }

    if restart_service {
        elev_ops.kill_client = true;
        elev_ops.restart_service = true;
    }

    {
        match run_elevated_ops(&elev_ops) {
            Ok(msgs) => logs.extend(msgs),
            Err(err_msg) => {
                for line in err_msg.lines() {
                    logs.push(line.to_string());
                }
                if prev_hook.hook_exists {
                    let _ = save_ui_hook_config(&prev_hook);
                } else {
                    remove_ui_hook_files();
                }
                logs.push("Rolled back the UI hook because the elevated step did not finish.".to_string());
                logger::log_lines("INSTALL", &logs);
                return (false, logs);
            }
        }
    }

    if manual_module_required {
        logs.push(
            "PC patch installed, but finish installing and rebooting the headset timing module in Magisk before selecting >72 Hz.".to_string(),
        );
    } else if needs_reboot {
        match reboot_headset_adb(adb_info.adb_path.as_deref(), adb_info.serial.as_deref()) {
            Ok(msg) => {
                logs.push(msg);
                logs.push(
                    "Done. Wait for your headset to finish rebooting, then open Meta Horizon Link -> Devices -> Graphics Preferences to pick your refresh rate.".to_string(),
                );
            }
            Err(err) => {
                logs.push(format!("ACTION REQUIRED ON HEADSET: {err}"));
                logs.push(
                    "PC patch installed. Reboot your headset manually BEFORE selecting a refresh rate above 72 Hz inside Meta Horizon Link -> Devices -> Graphics Preferences.".to_string(),
                );
            }
        }
    } else if offline_adb {
        logs.push(
            "PC patch installed. Connect your headset over USB and verify the timing module is active before selecting >72 Hz.".to_string(),
        );
    } else {
        logs.push(
            "Done. Open Meta Horizon Link -> Devices -> Graphics Preferences to pick your refresh rate.".to_string(),
        );
    }

    logger::log_lines("INSTALL", &logs);
    (true, logs)
}

fn should_clear_global_refresh_rate(
    reg_hz: Option<u32>,
    target: TargetMode,
    prev_cfg: &UiHookConfig,
    remaining: &[String],
) -> bool {
    let Some(hz) = reg_hz else { return false };
    if remaining.is_empty() {
        return true;
    }
    if let Some(&mapped) = prev_cfg.active_hz_map.get(target.as_family()) {
        if mapped == hz {
            let used_by_other = remaining
                .iter()
                .any(|other| prev_cfg.active_hz_map.get(other) == Some(&hz));
            return !used_by_other;
        }
        return false;
    }
    // Fallback when activeHzMap didn't record the selection: clear only rates exclusive to target.
    match target {
        TargetMode::Quest3 => hz > 180 || (hz > 104 && !remaining.iter().any(|h| h == "questpro")),
        TargetMode::QuestPro => (hz == 100 || hz == 110 || (120..=180).contains(&hz))
            && !remaining.iter().any(|h| h == "quest3"),
        TargetMode::Quest1 => hz == 104,
    }
}

pub fn remove_patch_for_target(
    asar_path: &Path,
    adb_path: Option<&str>,
    target: Option<TargetMode>,
    restart_service: bool,
) -> (bool, Vec<String>) {
    logger::log_event(
        "REMOVE",
        &format!(
            "Starting remove_patch (target={target:?}, asar={}, restart={restart_service})",
            asar_path.display()
        ),
    );
    let mut logs = Vec::new();
    let prev_reg = read_hkcu_remote_headset();
    let prev_hook = read_ui_hook_config();

    if let Some(mode) = target {
        let mut next_cfg = prev_hook.clone();
        next_cfg
            .enabled_headsets
            .retain(|h| h != mode.as_family());
        next_cfg.active_hz_map.remove(mode.as_family());
        next_cfg.stream_map.remove(mode.as_family());
        if next_cfg.active_stream_family.as_deref() == Some(mode.as_family()) {
            let mut reg = read_hkcu_remote_headset();
            apply_stream_overrides_to_reg(&mut reg, &StreamOverrides::default());
            let _ = write_hkcu_remote_headset(&reg);
            next_cfg.active_stream_family = None;
            logs.push(format!(
                "Cleared {} stream overrides from RemoteHeadset.",
                mode.display_name()
            ));
        }
        if mode == TargetMode::Quest3 {
            next_cfg.custom_hz = None;
        }

        // If other headsets are still enabled, uninstall ONLY this headset without touching the others!
        if !next_cfg.enabled_headsets.is_empty() && prev_hook.hook_exists {
            let clear_reg = should_clear_global_refresh_rate(
                prev_reg.refresh_rate,
                mode,
                &prev_hook,
                &next_cfg.enabled_headsets,
            );
            if clear_reg {
                match delete_hkcu_refresh_rate() {
                    Ok(Some(hz)) => {
                        logs.push(format!("Cleared RefreshRate override ({hz} Hz) for {}.", mode.display_name()));
                    }
                    Ok(None) => {}
                    Err(e) => logs.push(format!("Warning clearing RefreshRate: {e}")),
                }
                next_cfg.active_hz = next_cfg
                    .enabled_headsets
                    .iter()
                    .find_map(|h| next_cfg.active_hz_map.get(h).copied());
            } else {
                logs.push("Kept active RefreshRate override because it belongs to another installed headset.".to_string());
            }

            if next_cfg.headset_family.as_deref() == Some(mode.as_family()) {
                next_cfg.headset_family = next_cfg.enabled_headsets.first().cloned();
            }

            if let Err(e) = save_ui_hook_config(&next_cfg) {
                logs.push(e);
                logger::log_lines("REMOVE", &logs);
                return (false, logs);
            }
            logs.push(format!(
                "Disabled {} in Meta Horizon Link UI. Kept other headset patches active: {:?}.",
                mode.display_name(),
                next_cfg.enabled_headsets
            ));

            if mode == TargetMode::Quest3 {
                if hook::is_watcher_running() {
                    let (_, wlogs) = stop_watcher_action();
                    logs.extend(wlogs);
                }
                if let Some(msg) = clear_q3_refresh_props(adb_path) {
                    logs.push(msg);
                }
            } else if let Some(msg) = remove_headset_timing_module_if_connected(adb_path, Some(mode)) {
                logs.push(msg);
                match reboot_headset_adb(adb_path, None) {
                    Ok(rmsg) => logs.push(rmsg),
                    Err(err) => logs.push(format!("Warning: {err}")),
                }
            }

            logs.push(format!(
                "{} patch removed. app.asar and other installed headsets were left untouched.",
                mode.display_name()
            ));
            logger::log_lines("REMOVE", &logs);
            return (true, logs);
        }
    }

    // Full uninstall: either --remove (no target) or removing the last remaining headset.
    if hook::is_watcher_running() {
        let (_, wlogs) = stop_watcher_action();
        logs.extend(wlogs);
    }

    if let Err(e) = write_hkcu_remote_headset(&RemoteHeadsetReg::default()) {
        logger::log_event("REMOVE", &e);
        return (false, vec![e]);
    }
    logs.push("Removed custom overrides from HKCU\\Software\\Oculus\\RemoteHeadset.".to_string());

    let removed = remove_ui_hook_files();
    if !removed.is_empty() {
        logs.push("Removed the UI hook files in %LOCALAPPDATA%\\Oculus.".to_string());
    }
    let dll_removed = hook::remove_hook_dll();
    if dll_removed {
        logs.push("Removed ovr_timing_hook.dll from %LOCALAPPDATA%\\Oculus.".to_string());
    }

    let mut elev_ops = ElevatedOps::default();
    let mut needs_elev = false;

    let asar_info = check_asar_status(asar_path);
    if asar_info.backup_exists && asar_info.patched > 0 {
        elev_ops.asar_action = Some("revert".to_string());
        elev_ops.asar_path = Some(asar_path.to_string_lossy().to_string());
        needs_elev = true;
    } else if !asar_info.backup_exists {
        logs.push("UI restore skipped: app.asar.bak backup not found.".to_string());
    } else {
        logs.push("Meta Horizon UI is already in its original state.".to_string());
    }

    if read_asw_disabled().unwrap_or(0) != 0 {
        elev_ops.asw_disabled = Some(0);
        needs_elev = true;
    }

    if restart_service {
        elev_ops.kill_client = true;
        elev_ops.restart_service = true;
        needs_elev = true;
    }

    if needs_elev {
        match run_elevated_ops(&elev_ops) {
            Ok(msgs) => logs.extend(msgs),
            Err(err_msg) => {
                for line in err_msg.lines() {
                    logs.push(line.to_string());
                }
                let _ = write_hkcu_remote_headset(&prev_reg);
                if prev_hook.hook_exists {
                    let _ = save_ui_hook_config(&prev_hook);
                }
                logs.push("Rolled back registry and UI hook because the elevated step did not finish.".to_string());
                logger::log_lines("REMOVE", &logs);
                return (false, logs);
            }
        }
    }

    // Try removing DLL again in case OVRService previously held it locked before restart.
    if !dll_removed && hook::remove_hook_dll() {
        logs.push("Removed ovr_timing_hook.dll after OVRService restart.".to_string());
    }

    if target.is_none() || target == Some(TargetMode::Quest3) {
        if let Some(msg) = clear_q3_refresh_props(adb_path) {
            logs.push(msg);
        }
    }

    if let Some(msg) = remove_headset_timing_module_if_connected(adb_path, target) {
        logs.push(msg);
        match reboot_headset_adb(adb_path, None) {
            Ok(rmsg) => logs.push(rmsg),
            Err(err) => logs.push(format!("Warning: {err}")),
        }
    }

    logs.push("Patch removed. Meta Horizon Link is back to stock.".to_string());
    logger::log_lines("REMOVE", &logs);
    (true, logs)
}

pub fn link_bootloop_troubleshooting_steps() -> Vec<String> {
    vec![
        "Troubleshooting (why Meta Horizon Link bootloops or fails to launch):".to_string(),
        "1. Automatic Rendering Resolution crash (very common): Meta's RemoteHeadset_v55.dll (Quest 1) and RemoteHeadset.dll (Quest Pro) crash OVRServer when Rendering Resolution is set to Automatic (0) with a custom refresh rate (>72 Hz). Re-install the latest UnLinked patch (which automatically converts Automatic resolution to a fixed width when saving a custom Hz), or disable Automatic resolution in Meta Horizon Link -> Devices -> Graphics Preferences.".to_string(),
        "2. Headset timing module missing or inactive (most common): even with a 90/104 Hz retimed boot image, stock headset config only supports 72 Hz. Connect your headset over USB (ADB) and click 'Install Timing Module', or install /sdcard/Download/q1_link_104hz.zip (Quest 1) or /sdcard/Download/qpro_link_oc.zip (Quest Pro) manually in Magisk -> Modules -> Install from storage, then REBOOT the headset.".to_string(),
        "3. Headset not rebooted after Magisk install: Magisk modules only activate after a full reboot. Reconnect USB and verify UnLinked reports 'Timing module active' before selecting >72 Hz.".to_string(),
        "4. Stock boot image / missing display overclock: Quest 1 requires a 90/104 Hz retimed boot image (Discord #community-methods); Quest Pro requires qp_refresh120 or qp_refresh165.".to_string(),
        "5. Quest 3 >120 Hz hang or Unsupported headset with custom Hz active: Quest 3 requires ovr_timing_hook.dll loaded inside OVRServer_x64.exe (plus ADB debug.oculus.forceDisplayScaling=1 above 207 Hz). Connecting a Quest 2 / 3S (or Quest 3 without the PC hook loaded) while RefreshRate > 120 crashes OVRServer (-6100 No timing info).".to_string(),
        "6. Reinstalling Meta Horizon Link does not clear HKCU\\Software\\Oculus\\RemoteHeadset\\RefreshRate (this Repair step clears it).".to_string(),
        "7. Still bootlooping? Open 'Diagnostics & Log' -> click 'Save Support Log' (or run --export-log) and share the file on Discord (#community-methods).".to_string(),
    ]
}

pub fn fix_link_wont_launch(restart_service: bool) -> (bool, Vec<String>) {
    logger::log_event(
        "REPAIR",
        &format!("Starting fix_link_wont_launch (restart={restart_service})"),
    );
    let mut logs = Vec::new();

    match delete_hkcu_refresh_rate() {
        Ok(Some(prev_hz)) => logs.push(format!(
            "Deleted HKCU\\Software\\Oculus\\RemoteHeadset\\RefreshRate (was {prev_hz} Hz)."
        )),
        Ok(None) => logs.push(
            "HKCU\\Software\\Oculus\\RemoteHeadset\\RefreshRate was already unset.".to_string(),
        ),
        Err(e) => {
            logger::log_event("REPAIR", &e);
            return (false, vec![e]);
        }
    }

    match crate::asar::clear_ui_hook_active_hz() {
        Ok(true) => logs.push(
            "Cleared activeHz inside %LOCALAPPDATA%\\Oculus\\meta_link_hz_config.json.".to_string(),
        ),
        Ok(false) => {}
        Err(e) => logs.push(format!("Warning clearing UI hook activeHz: {e}")),
    }

    if restart_service {
        let ops = ElevatedOps {
            kill_client: true,
            restart_service: true,
            ..Default::default()
        };
        match run_elevated_ops(&ops) {
            Ok(msgs) => logs.extend(msgs),
            Err(err_msg) => {
                for line in err_msg.lines() {
                    logs.push(line.to_string());
                }
                logger::log_lines("REPAIR", &logs);
                return (false, logs);
            }
        }
    } else {
        logs.extend(kill_horizon_client_processes());
    }

    logs.push("Launch fix complete. You can now open Meta Horizon Link normally.".to_string());
    logs.extend(link_bootloop_troubleshooting_steps());
    logger::log_lines("REPAIR", &logs);
    (true, logs)
}

pub fn inject_hook_action() -> (bool, Vec<String>) {
    logger::log_event("HOOK", "Starting inject_hook_action");
    if is_admin() {
        match hook::inject_into_ovr_server() {
            Ok(m) => {
                logger::log_event("HOOK", &m);
                (true, vec![m])
            }
            Err(e) => {
                logger::log_event("HOOK", &e);
                (false, vec![e])
            }
        }
    } else {
        let ops = ElevatedOps {
            inject_hook: true,
            ..Default::default()
        };
        match run_elevated_ops(&ops) {
            Ok(msgs) => {
                logger::log_lines("HOOK", &msgs);
                (true, msgs)
            }
            Err(err_msg) => {
                let lines: Vec<String> = err_msg.lines().map(|s| s.to_string()).collect();
                logger::log_lines("HOOK", &lines);
                (false, lines)
            }
        }
    }
}

struct RestartLockGuard {
    path: std::path::PathBuf,
}

impl Drop for RestartLockGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn try_acquire_restart_lock() -> Option<RestartLockGuard> {
    let dir = crate::win32::get_oculus_local_dir();
    let path = dir.join("unlinked_restart.lock");
    if let Ok(meta) = std::fs::metadata(&path) {
        if let Ok(modified) = meta.modified() {
            if let Ok(age) = modified.elapsed() {
                if age >= std::time::Duration::from_secs(25) {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    }
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(mut f) => {
            use std::io::Write;
            let _ = write!(f, "{}", std::process::id());
            Some(RestartLockGuard { path })
        }
        Err(_) => None,
    }
}

pub fn restart_link_service_action() -> (bool, Vec<String>) {
    let Some(_guard) = try_acquire_restart_lock() else {
        let msg = "OVRService restart already in progress; skipping duplicate request.".to_string();
        logger::log_event("HOOK", &msg);
        return (true, vec![msg]);
    };
    logger::log_event("HOOK", "Starting safe OVRService restart + hook re-inject");
    let cfg = read_ui_hook_config();
    let adb = detect_adb_headset(cfg.adb_path.as_deref());
    let _ = sync_registry_hz_for_connected_headset(&adb);
    let connected_mode = adb
        .device_code
        .as_deref()
        .and_then(TargetMode::from_device_code);
    let should_enforce_q3 = matches!(connected_mode, Some(TargetMode::Quest3))
        || (connected_mode.is_none()
            && cfg.active_stream_family.as_deref() == Some("quest3"));
    if should_enforce_q3 {
        if let Err(e) = ensure_forced_five_slices() {
            logger::log_event("STREAM", &format!("Warning enforcing 5-slice H.264 before restart: {e}"));
        }
    }
    if is_admin() {
        match hook::restart_ovr_service_and_inject() {
            Ok(m) => {
                logger::log_event("HOOK", &m);
                (true, vec![m])
            }
            Err(e) => {
                logger::log_event("HOOK", &e);
                (false, vec![e])
            }
        }
    } else {
        let ops = ElevatedOps {
            restart_and_inject: true,
            ..Default::default()
        };
        match run_elevated_ops(&ops) {
            Ok(msgs) => {
                logger::log_lines("HOOK", &msgs);
                (true, msgs)
            }
            Err(err_msg) => {
                let lines: Vec<String> = err_msg.lines().map(|s| s.to_string()).collect();
                logger::log_lines("HOOK", &lines);
                (false, lines)
            }
        }
    }
}

pub fn start_watcher_action() -> (bool, Vec<String>) {
    logger::log_event("WATCH", "Starting auto-inject watcher");
    match hook::spawn_elevated_watcher() {
        Ok(m) => {
            logger::log_event("WATCH", &m);
            (true, vec![m])
        }
        Err(e) => {
            logger::log_event("WATCH", &e);
            (false, vec![e])
        }
    }
}

pub fn stop_watcher_action() -> (bool, Vec<String>) {
    logger::log_event("WATCH", "Stopping auto-inject watcher");
    if is_admin() {
        match hook::stop_watcher_direct() {
            Ok(m) => {
                logger::log_event("WATCH", &m);
                (true, vec![m])
            }
            Err(e) => {
                logger::log_event("WATCH", &e);
                (false, vec![e])
            }
        }
    } else {
        let ops = ElevatedOps {
            stop_watch: true,
            ..Default::default()
        };
        match run_elevated_ops(&ops) {
            Ok(msgs) => {
                logger::log_lines("WATCH", &msgs);
                (true, msgs)
            }
            Err(err_msg) => {
                let lines: Vec<String> = err_msg.lines().map(|s| s.to_string()).collect();
                logger::log_lines("WATCH", &lines);
                (false, lines)
            }
        }
    }
}

pub fn set_hz_action(hz: u32, adb_path: Option<&str>) -> (bool, Vec<String>) {
    if !(Q3_MIN_HZ..=Q3_MAX_HZ).contains(&hz) {
        return (
            false,
            vec![format!(
                "Refresh rate {hz} Hz is outside the valid range ({Q3_MIN_HZ}-{Q3_MAX_HZ} Hz)."
            )],
        );
    }
    let mut logs = Vec::new();
    let mut reg = read_hkcu_remote_headset();
    reg.refresh_rate = Some(hz);
    if hz > 120 {
        reg.num_slices = Some(Q3_FORCED_NUM_SLICES);
        reg.hevc = Some(0);
    }
    if let Err(e) = write_hkcu_remote_headset(&reg) {
        return (false, vec![e]);
    }
    logs.push(format!("Set HKCU\\Software\\Oculus\\RemoteHeadset\\RefreshRate = {hz} Hz."));
    if hz > 120 {
        logs.push(format!(
            "Enforced H.264 + {Q3_FORCED_NUM_SLICES}-slice encoding (NumSlices={Q3_FORCED_NUM_SLICES}, HEVC=0) for Quest 3 high-Hz decoding."
        ));
    }

    let mut cfg = read_ui_hook_config();
    cfg.active_hz = Some(hz);
    let adb_info = detect_adb_headset(adb_path);
    let fam_opt = if adb_info.connected && adb_info.supported {
        adb_info.device_code.as_deref().and_then(|c| TargetMode::from_device_code(c)).map(TargetMode::as_family)
    } else if hz > 180 {
        Some("quest3")
    } else {
        cfg.headset_family.as_deref()
    };
    if let Some(fam) = fam_opt {
        cfg.active_hz_map.insert(fam.to_string(), hz);
        if fam == "quest3" && !Q3_EXTRA_RATES.contains(&hz) {
            cfg.custom_hz = Some(hz);
        }
    }
    if let Err(e) = save_ui_hook_config(&cfg) {
        logs.push(format!("Warning updating UI hook config: {e}"));
    }

    if adb_info.connected && adb_info.supported {
        match apply_headset_refresh_props(adb_path, hz) {
            Ok(m) => logs.push(m),
            Err(e) => logs.push(format!("Warning: {e}")),
        }
    } else if hz > 72 {
        let scaling = if hz > Q3_SCALING_THRESHOLD_HZ { 1 } else { 0 };
        logs.push(format!(
            "Note: Connect headset over ADB to apply debug.oculus.refreshRate={hz} (and forceDisplayScaling={scaling} on Quest 3)."
        ));
    }

    if hz > 120 {
        let hk = hook::query_hook_status();
        if hk.hook_loaded != Some(true) {
            logs.push(
                "Note: ovr_timing_hook.dll is not confirmed loaded in OVRServer_x64.exe. Run --inject or --watch (as Admin) for >120 Hz on Quest 3.".to_string(),
            );
        }
    }

    logger::log_lines("SETHZ", &logs);
    (true, logs)
}

pub fn reset_hz_action(adb_path: Option<&str>) -> (bool, Vec<String>) {
    let mut logs = Vec::new();
    match delete_hkcu_refresh_rate() {
        Ok(Some(prev)) => logs.push(format!("Cleared RefreshRate (was {prev} Hz).")),
        Ok(None) => logs.push("RefreshRate was already unset.".to_string()),
        Err(e) => return (false, vec![e]),
    }
    match crate::asar::clear_ui_hook_active_hz() {
        Ok(true) => logs.push("Cleared activeHz in meta_link_hz_config.json.".to_string()),
        Ok(false) => {}
        Err(e) => logs.push(format!("Warning clearing activeHz: {e}")),
    }
    if let Some(m) = clear_q3_refresh_props(adb_path) {
        logs.push(m);
    }
    logger::log_lines("RESETHZ", &logs);
    (true, logs)
}

pub const BITRATE_MIN_MBPS: u32 = 100;
pub const BITRATE_MAX_MBPS: u32 = 300;
pub const BITRATE_DEFAULT_MBPS: u32 = 200;
pub const Q3_FORCED_NUM_SLICES: u32 = 5;
pub const Q3_SAFE_HZ_CEILING: u32 = 165;
pub const Q3_MAX_GHOST_FREE_HZ: u32 = 170;

// Meta Horizon Link Quest 3 combined dual-eye rendering resolution range.
pub const Q3_RENDER_WIDTH_MIN: u32 = 2784;
pub const Q3_RENDER_WIDTH_MAX: u32 = 5408;
pub const Q3_RENDER_WIDTH_NATIVE: u32 = 4128; // Physical Quest 3 panel width (2064 x 2)
pub const Q3_ENCODE_WIDTH_MIN: u32 = 2400;
pub const Q3_ENCODE_WIDTH_MAX: u32 = 4128;
pub const Q3_ENCODE_WIDTH_DEFAULT: u32 = 3664;

/// Forces `NumSlices = 5` and `HEVC = 0`, and initializes Quest 3 stream defaults
/// (`BitrateMbps = 200`, `EncodeWidth = 3664`) when unset.
/// Returns `Ok(true)` if the registry had to be updated (meaning Link service should be restarted).
pub fn ensure_forced_five_slices() -> Result<bool, String> {
    let mut cfg = read_ui_hook_config();
    let adb = detect_adb_headset(cfg.adb_path.as_deref());
    let connected_mode = adb
        .device_code
        .as_deref()
        .and_then(TargetMode::from_device_code);
    let non_q3_connected = matches!(connected_mode, Some(TargetMode::Quest1 | TargetMode::QuestPro));

    let mut q3_ov = cfg
        .stream_map
        .get("quest3")
        .cloned()
        .unwrap_or_else(|| {
            let cur = stream_overrides_from_reg(&read_hkcu_remote_headset());
            if cur.is_likely_quest3() {
                cur
            } else {
                StreamOverrides::default()
            }
        });
    let mut changed = false;
    if q3_ov.num_slices != Some(Q3_FORCED_NUM_SLICES) {
        q3_ov.num_slices = Some(Q3_FORCED_NUM_SLICES);
        changed = true;
    }
    if q3_ov.hevc != Some(0) {
        q3_ov.hevc = Some(0);
        changed = true;
    }
    if q3_ov.bitrate_mbps.is_none() || q3_ov.bitrate_mbps == Some(0) {
        q3_ov.bitrate_mbps = Some(BITRATE_DEFAULT_MBPS);
        q3_ov.dbr = Some(0);
        q3_ov.dbr_max = Some(BITRATE_MAX_MBPS);
        changed = true;
    }
    if q3_ov.encode_width.is_none() {
        q3_ov.encode_width = Some(Q3_ENCODE_WIDTH_DEFAULT);
        changed = true;
    }
    cfg.stream_map.insert("quest3".to_string(), q3_ov.clone());

    if non_q3_connected {
        let _ = save_ui_hook_config(&cfg);
        return Ok(false);
    }

    let mut reg = read_hkcu_remote_headset();
    let reg_differs = stream_overrides_from_reg(&reg) != q3_ov;
    if changed || reg_differs || cfg.active_stream_family.as_deref() != Some("quest3") {
        apply_stream_overrides_to_reg(&mut reg, &q3_ov);
        write_hkcu_remote_headset(&reg)?;
        cfg.active_stream_family = Some("quest3".to_string());
        let _ = save_ui_hook_config(&cfg);
        logger::log_event(
            "STREAM",
            &format!(
                "Enforced Quest 3 stream profile: NumSlices={Q3_FORCED_NUM_SLICES}, HEVC=0 (H.264), BitrateMbps={:?}, EncodeWidth={:?}.",
                q3_ov.bitrate_mbps, q3_ov.encode_width
            ),
        );
        return Ok(changed || reg_differs);
    }
    Ok(false)
}

/// Approximate combined height matching Meta Horizon Link's Quest 3 ~1.855:1 aspect ratio, rounded to multiple of 16.
pub fn quest3_render_height_for_width(width: u32) -> u32 {
    if width == Q3_RENDER_WIDTH_NATIVE {
        return 2208;
    }
    if width == 3104 {
        return 1664;
    }
    if width == 5408 {
        return 2912;
    }
    if width == 4864 {
        return 2624;
    }
    if width == 4096 {
        return 2208;
    }
    if width == 3744 {
        return 2016;
    }
    let h = ((width as f64) * (2208.0 / 4128.0)).round() as u32;
    ((h + 8) / 16) * 16
}

fn write_q3_stream_override<F>(mut mutate: F, msg: String) -> (bool, Vec<String>)
where
    F: FnMut(&mut StreamOverrides),
{
    let mut cfg = read_ui_hook_config();
    let adb = detect_adb_headset(cfg.adb_path.as_deref());
    let connected_mode = adb
        .device_code
        .as_deref()
        .and_then(TargetMode::from_device_code);
    let non_q3_connected = matches!(connected_mode, Some(TargetMode::Quest1 | TargetMode::QuestPro));

    let mut q3_ov = cfg
        .stream_map
        .get("quest3")
        .cloned()
        .unwrap_or_else(|| {
            if !non_q3_connected {
                stream_overrides_from_reg(&read_hkcu_remote_headset())
            } else {
                StreamOverrides::default()
            }
        });
    q3_ov.num_slices = Some(Q3_FORCED_NUM_SLICES);
    q3_ov.hevc = Some(0);
    mutate(&mut q3_ov);
    cfg.stream_map.insert("quest3".to_string(), q3_ov.clone());

    if non_q3_connected {
        return match save_ui_hook_config(&cfg) {
            Ok(()) => {
                let note = format!("{msg} (saved to Quest 3 profile; current non-Quest 3 headset left untouched)");
                logger::log_event("STREAM", &note);
                (true, vec![note])
            }
            Err(e) => {
                logger::log_event("STREAM", &e);
                (false, vec![e])
            }
        };
    }

    let mut reg = read_hkcu_remote_headset();
    apply_stream_overrides_to_reg(&mut reg, &q3_ov);
    match write_hkcu_remote_headset(&reg) {
        Ok(()) => {
            cfg.active_stream_family = Some("quest3".to_string());
            let _ = save_ui_hook_config(&cfg);
            logger::log_event("STREAM", &msg);
            (true, vec![msg])
        }
        Err(e) => {
            logger::log_event("STREAM", &e);
            (false, vec![e])
        }
    }
}

/// Sets `HKCU\Software\Oculus\RemoteHeadset\AppWidth` (None clears it back to Automatic) for Quest 3 only.
pub fn set_render_resolution_action(app_width: Option<u32>) -> (bool, Vec<String>) {
    let (new_val, msg) = match app_width {
        None | Some(0) => (
            None,
            "Rendering Resolution set to Automatic (Meta default). Click 'Restart Link to Apply'.".to_string(),
        ),
        Some(w) => {
            let snapped = (((w.clamp(Q3_RENDER_WIDTH_MIN, Q3_RENDER_WIDTH_MAX) + 16) / 32) * 32)
                .clamp(Q3_RENDER_WIDTH_MIN, Q3_RENDER_WIDTH_MAX);
            let h = quest3_render_height_for_width(snapped);
            let mult = (snapped as f64) / (Q3_RENDER_WIDTH_NATIVE as f64);
            (
                Some(snapped),
                format!("Rendering Resolution set to {snapped}x{h} ({mult:.2}x native). Click 'Restart Link to Apply'."),
            )
        }
    };
    write_q3_stream_override(|ov| ov.app_width = new_val, msg)
}

/// Sets `HKCU\Software\Oculus\RemoteHeadset\EncodeWidth` (None/0 writes 0 for explicit Auto) for Quest 3 only.
pub fn set_encode_width_action(encode_width: Option<u32>) -> (bool, Vec<String>) {
    let (new_val, msg) = match encode_width {
        None | Some(0) => (
            Some(0),
            "Encode Width set to Auto. Click 'Restart Link to Apply'.".to_string(),
        ),
        Some(w) => {
            let snapped = (((w.clamp(Q3_ENCODE_WIDTH_MIN, Q3_ENCODE_WIDTH_MAX) + 16) / 32) * 32)
                .clamp(Q3_ENCODE_WIDTH_MIN, Q3_ENCODE_WIDTH_MAX);
            let h = quest3_render_height_for_width(snapped);
            (
                Some(snapped),
                format!("Encode Width set to {snapped}x{h}. Click 'Restart Link to Apply'."),
            )
        }
    };
    write_q3_stream_override(|ov| ov.encode_width = new_val, msg)
}

/// Sets Link static encode bitrate (clamped 100..=300 Mbps) for Quest 3 only (DBR=0, H.264 + 5 slices).
pub fn set_bitrate_action(mbps: u32) -> (bool, Vec<String>) {
    let clamped = mbps.clamp(BITRATE_MIN_MBPS, BITRATE_MAX_MBPS);
    let msg = format!(
        "Set H.264 Link bitrate to {clamped} Mbps (DBR off, H.264 + 5 slices locked)."
    );
    write_q3_stream_override(
        |ov| {
            ov.bitrate_mbps = Some(clamped);
            ov.dbr = Some(0);
            ov.dbr_max = Some(BITRATE_MAX_MBPS);
        },
        msg,
    )
}

fn find_oculus_debug_tool_cli() -> Option<std::path::PathBuf> {
    if let Some(base) = crate::win32::find_oculus_base() {
        let p = base
            .join("Support")
            .join("oculus-diagnostics")
            .join("OculusDebugToolCLI.exe");
        if p.is_file() {
            return Some(p);
        }
    }
    for cand in [
        r"C:\Program Files\Oculus\Support\oculus-diagnostics\OculusDebugToolCLI.exe",
        r"C:\Program Files\Meta Horizon\Support\oculus-diagnostics\OculusDebugToolCLI.exe",
    ] {
        let p = std::path::PathBuf::from(cand);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Toggles Asynchronous Spacewarp (ASW) live via OculusDebugToolCLI.exe and persists preference.
/// Also writes HKLM\SOFTWARE\Oculus\AswDisabled when running elevated.
pub fn set_asw_action(enabled: bool) -> (bool, Vec<String>) {
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    let mut logs = Vec::new();
    let mut live_ok = false;

    if let Some(cli) = find_oculus_debug_tool_cli() {
        let cmd_line = if enabled {
            "server:asw.Auto\nexit\n"
        } else {
            "server:asw.Off\nexit\n"
        };
        if let Ok(mut child) = Command::new(&cli)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(crate::win32::CREATE_NO_WINDOW)
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(cmd_line.as_bytes());
            }
            if let Ok(status) = child.wait() {
                if status.success() {
                    live_ok = true;
                    logs.push(format!(
                        "ASW switched {} live via OculusDebugToolCLI.",
                        if enabled { "ON (Auto)" } else { "OFF" }
                    ));
                }
            }
        }
    }

    if is_admin() {
        let val = if enabled { 0u32 } else { 1u32 };
        match crate::win32::write_asw_disabled(val) {
            Ok(()) => logs.push(format!("Saved AswDisabled={val} in registry.")),
            Err(e) => logs.push(format!("Registry note: {e}")),
        }
    }

    if !live_ok {
        logs.push(format!(
            "Saved ASW preference ({}). Start Link or run as Admin to persist across restarts.",
            if enabled { "ON (Auto)" } else { "OFF" }
        ));
    }

    logger::log_lines("ASW", &logs);
    (true, logs)
}

pub fn query_asw_enabled() -> bool {
    read_asw_disabled().map(|d| d == 0).unwrap_or(false)
}

pub fn active_link_hz() -> u32 {
    if let Some(hz) = read_hkcu_remote_headset().refresh_rate {
        if (60..=240).contains(&hz) {
            return hz;
        }
    }
    let ui_cfg = read_ui_hook_config();
    if let Some(hz) = ui_cfg
        .active_hz_map
        .get("quest3")
        .copied()
        .or(ui_cfg.active_hz)
    {
        if (60..=240).contains(&hz) {
            return hz;
        }
    }
    120
}

pub fn cleanup_legacy_linkpred() {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|u| PathBuf::from(u).join("AppData").join("Local"))
        });
    let Some(base_dir) = base else { return };
    let dir = base_dir.join("LinkPred");
    if !dir.exists() {
        return;
    }
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => logger::log_event(
            "CLEANUP",
            &format!("Removed legacy LinkPred directory: {}", dir.display()),
        ),
        Err(err) => {
            // If a DLL inside is still loaded by a running VR client, remove all unlocked entries now.
            let mut removed = 0usize;
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    let ok = if p.is_dir() {
                        std::fs::remove_dir_all(&p).is_ok()
                    } else {
                        std::fs::remove_file(&p).is_ok()
                    };
                    if ok {
                        removed += 1;
                    }
                }
            }
            logger::log_event(
                "CLEANUP",
                &format!(
                    "Partial cleanup of legacy LinkPred directory ({removed} entries removed, remaining locked: {err}): {}",
                    dir.display()
                ),
            );
        }
    }
}

/// Automatically refreshes Meta Horizon Link's hook script, re-applies `app.asar` patches
/// if Meta Horizon Link or an update reset them, re-extracts/re-injects `ovr_timing_hook.dll`,
/// and restarts the background watcher after an OTA update.
/// Returns a short toast summary (if anything changed) plus detailed log lines.
pub fn auto_reinstall_after_update(
    asar_path: &Path,
    post_update: bool,
    restart_watcher: bool,
) -> (Option<(bool, String)>, Vec<String>) {
    let mut logs = Vec::new();
    let cfg = read_ui_hook_config();
    if cfg.enabled_headsets.is_empty() {
        return (None, logs);
    }

    let q3_enabled = cfg.enabled_headsets.iter().any(|h| h == "quest3");
    let mut toast: Option<(bool, String)> = None;

    // Always keep meta_link_hz_hook.js and unlinkedExePath synced to this exe.
    crate::asar::sync_unlinked_exe_path_if_installed();
    if q3_enabled {
        // Refresh embedded ovr_timing_hook.dll (locked DLL while OVRServer runs is fine).
        if let Err(e) = hook::extract_hook_dll() {
            logs.push(format!("Note refreshing hook DLL: {e}"));
        }
    }

    let asar_info = check_asar_status(asar_path);
    let need_asar_patch = asar_info.exists && asar_info.unknown == 0 && asar_info.pending > 0;
    let hk = hook::query_hook_status();
    let need_inject = post_update
        && q3_enabled
        && hk.ovr_running
        && hk.hook_loaded != Some(true);

    if need_asar_patch {
        logs.push(format!(
            "Detected unpatched Meta Horizon Link ({}/{} pending); auto-reinstalling patch.",
            asar_info.pending, asar_info.total
        ));
        let mut elev_ops = ElevatedOps {
            asar_action: Some("patch".to_string()),
            asar_path: Some(asar_path.to_string_lossy().to_string()),
            inject_hook: q3_enabled && hk.ovr_running,
            ..Default::default()
        };
        if !hk.ovr_running {
            elev_ops.inject_hook = false;
        }
        match run_elevated_ops(&elev_ops) {
            Ok(msgs) => {
                logs.extend(msgs);
                toast = Some((true, "Re-applied Meta Horizon Link patch".to_string()));
            }
            Err(e) => {
                logs.push(format!("Auto-reinstall failed: {e}"));
                toast = Some((false, "Could not auto-reinstall Link patch".to_string()));
            }
        }
    } else if need_inject {
        let (ok, msgs) = inject_hook_action();
        logs.extend(msgs);
        if ok && toast.is_none() {
            toast = Some((true, "Re-enabled Quest 3 High-Hz hook".to_string()));
        }
    }

    if restart_watcher && q3_enabled && !hook::is_watcher_running() {
        let (ok, msgs) = start_watcher_action();
        logs.extend(msgs);
        if ok && toast.is_none() {
            toast = Some((true, "Watcher restarted after update".to_string()));
        }
    }

    if !logs.is_empty() {
        logger::log_lines("AUTO_REINSTALL", &logs);
    }
    (toast, logs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_patch_allows_offline_adb_and_checks_asar() {
        let (ok, logs) = install_patch(
            Path::new(r"Z:\nonexistent_unlinked_test\app.asar"),
            Some(r"Z:\nonexistent_adb\adb.exe"),
            false,
            false,
        );
        assert!(!ok);
        let joined = logs.join("\n");
        assert!(
            joined.contains("app.asar not found"),
            "Expected missing app.asar error, got: {joined}"
        );
        assert!(
            !joined.contains("No headset connected over ADB"),
            "Should not block on missing ADB: {joined}"
        );
    }

    #[test]
    fn bootloop_troubleshooting_covers_module_and_causes() {
        let steps = link_bootloop_troubleshooting_steps();
        let joined = steps.join("\n");
        assert!(steps.len() == 8);
        assert!(joined.contains("Automatic"));
        assert!(joined.contains("RemoteHeadset_v55.dll"));
        assert!(joined.contains("q1_link_104hz.zip"));
        assert!(joined.contains("qpro_link_oc.zip"));
        assert!(joined.contains("Magisk"));
        assert!(joined.contains("REBOOT"));
        assert!(joined.contains("RefreshRate"));
        assert!(joined.contains("-6100 No timing info"));
        assert!(joined.contains("--export-log"));
    }

    #[test]
    fn uninstalling_quest3_keeps_quest1_active_rate() {
        let mut cfg = UiHookConfig {
            extra_rates: vec![72, 90, 104],
            qpro_extra_rates: vec![72, 90, 100, 110, 120],
            q3_extra_rates: vec![144, 165, 200, 207, 240],
            enabled_headsets: vec!["quest1".to_string(), "quest3".to_string()],
            custom_hz: Some(215),
            active_hz: Some(207),
            active_hz_map: std::collections::BTreeMap::new(),
            stream_map: std::collections::BTreeMap::new(),
            active_stream_family: None,
            headset_family: Some("quest3".to_string()),
            adb_path: None,
            ui_mode: None,
            unlinked_exe_path: None,
            hook_exists: true,
            hook_path: String::new(),
            config_path: String::new(),
        };
        cfg.active_hz_map.insert("quest1".to_string(), 104);
        cfg.active_hz_map.insert("quest3".to_string(), 207);

        let rem_q1 = vec!["quest1".to_string()];
        // If current reg Hz is Quest 1's 104 Hz, removing Quest 3 MUST NOT clear it!
        assert!(!should_clear_global_refresh_rate(Some(104), TargetMode::Quest3, &cfg, &rem_q1));
        // If current reg Hz is Quest 3's 207 Hz, removing Quest 3 clears it!
        assert!(should_clear_global_refresh_rate(Some(207), TargetMode::Quest3, &cfg, &rem_q1));
        // Removing Quest 1 when Quest 3 is active (207 Hz) MUST NOT clear 207 Hz!
        let rem_q3 = vec!["quest3".to_string()];
        assert!(!should_clear_global_refresh_rate(Some(207), TargetMode::Quest1, &cfg, &rem_q3));
        // Removing the last headset clears any rate.
        assert!(should_clear_global_refresh_rate(Some(104), TargetMode::Quest1, &cfg, &[]));
    }

    #[test]
    fn quest1_extra_rates_caps_to_90hz_when_panel_max_is_90() {
        assert_eq!(quest1_extra_rates(Some(90)), vec![72, 90]);
        assert_eq!(quest1_extra_rates(Some(102)), vec![72, 90]);
        assert_eq!(quest1_extra_rates(Some(104)), vec![72, 90, 104]);
        assert_eq!(quest1_extra_rates(Some(120)), vec![72, 90, 104]);
        assert_eq!(quest1_extra_rates(None), vec![72, 90, 104]);
    }

    #[test]
    fn validates_q1_boot_against_requested_hz() {
        use crate::adb::{AdbStatus, Quest1BootKind};
        let stock = AdbStatus {
            q1_boot_kind: Quest1BootKind::Stock,
            retimed_boot_detected: Some(false),
            panel_max_fps: Some(72),
            ..Default::default()
        };
        let err_stock_90 = validate_q1_boot_for_target_hz(&stock, Some(90)).unwrap_err();
        assert!(err_stock_90.contains("90 Hz"));
        assert!(err_stock_90.contains(Q1_DISCORD_CHANNEL));

        let hz90 = AdbStatus {
            q1_boot_kind: Quest1BootKind::Hz90,
            retimed_boot_detected: Some(true),
            panel_max_fps: Some(90),
            ..Default::default()
        };
        assert!(validate_q1_boot_for_target_hz(&hz90, Some(90)).is_ok());
        assert!(validate_q1_boot_for_target_hz(&hz90, Some(104)).is_err());

        let hz104 = AdbStatus {
            q1_boot_kind: Quest1BootKind::Hz104,
            retimed_boot_detected: Some(true),
            panel_max_fps: Some(104),
            ..Default::default()
        };
        assert!(validate_q1_boot_for_target_hz(&hz104, Some(104)).is_ok());
        assert!(validate_q1_boot_for_target_hz(&hz104, Some(90)).is_err());
    }

    #[test]
    fn quest3_stream_limits_and_resolution_aspect() {
        assert_eq!(BITRATE_MIN_MBPS, 100);
        assert_eq!(BITRATE_MAX_MBPS, 300);
        assert_eq!(Q3_FORCED_NUM_SLICES, 5);
        assert_eq!(Q3_SAFE_HZ_CEILING, 165);
        assert_eq!(Q3_MAX_GHOST_FREE_HZ, 170);
        assert_eq!(quest3_render_height_for_width(4128), 2208);
        assert_eq!(quest3_render_height_for_width(3104), 1664);
        assert_eq!(quest3_render_height_for_width(5408), 2912);
        assert_eq!(quest3_render_height_for_width(3664) % 16, 0);
    }

    #[test]
    fn per_headset_stream_overrides_isolate_quest1_and_questpro_from_quest3() {
        let mut cfg = UiHookConfig {
            extra_rates: vec![72, 90, 104],
            qpro_extra_rates: vec![72, 90, 100, 110, 120],
            q3_extra_rates: vec![144, 165, 200, 207, 240],
            enabled_headsets: vec!["quest1".into(), "questpro".into(), "quest3".into()],
            custom_hz: None,
            active_hz: None,
            active_hz_map: std::collections::BTreeMap::new(),
            stream_map: std::collections::BTreeMap::new(),
            active_stream_family: Some("quest3".into()),
            headset_family: Some("quest3".into()),
            adb_path: None,
            ui_mode: None,
            unlinked_exe_path: None,
            hook_exists: true,
            hook_path: String::new(),
            config_path: String::new(),
        };
        let mut reg = RemoteHeadsetReg {
            refresh_rate: Some(165),
            bitrate_mbps: Some(250),
            dbr: Some(0),
            dbr_max: Some(300),
            encode_width: Some(3104),
            app_width: None,
            hevc: Some(0),
            num_slices: Some(5),
        };

        // Switch Quest 3 -> Quest 1: Q3 overrides saved, Quest 1 gets verified 104 Hz defaults!
        assert!(swap_stream_profile_in_config(&mut cfg, &mut reg, "quest1"));
        assert_eq!(cfg.active_stream_family.as_deref(), Some("quest1"));
        assert_eq!(reg.bitrate_mbps, Some(Q1_DEFAULT_BITRATE_MBPS));
        assert_eq!(reg.encode_width, Some(Q1_DEFAULT_ENCODE_WIDTH));
        assert_eq!(reg.dbr, Some(0));
        assert_eq!(reg.dbr_max, Some(Q1_DEFAULT_DBR_MAX_MBPS));
        assert_eq!(reg.num_slices, Some(Q1_DEFAULT_NUM_SLICES));
        assert_eq!(reg.hevc, Some(0));
        assert_eq!(cfg.stream_map["quest3"].encode_width, Some(3104));
        assert_eq!(cfg.stream_map["quest3"].bitrate_mbps, Some(250));
        assert_eq!(cfg.stream_map["quest3"].num_slices, Some(5));

        // Switch Quest 1 -> Quest Pro: stays clean/stock!
        assert!(swap_stream_profile_in_config(&mut cfg, &mut reg, "questpro"));
        assert_eq!(reg.bitrate_mbps, None);
        assert_eq!(reg.num_slices, None);

        // Switch Quest Pro -> Quest 3: exact Q3 overrides restored!
        assert!(swap_stream_profile_in_config(&mut cfg, &mut reg, "quest3"));
        assert_eq!(reg.bitrate_mbps, Some(250));
        assert_eq!(reg.encode_width, Some(3104));
        assert_eq!(reg.num_slices, Some(5));
        assert_eq!(reg.hevc, Some(0));

        // Custom saved Quest 1 overrides must be preserved instead of reset to defaults.
        cfg.stream_map.insert(
            "quest1".into(),
            StreamOverrides {
                bitrate_mbps: Some(150),
                encode_width: Some(2352),
                hevc: Some(1),
                num_slices: Some(3),
                ..Default::default()
            },
        );
        assert!(swap_stream_profile_in_config(&mut cfg, &mut reg, "quest1"));
        assert_eq!(reg.bitrate_mbps, Some(150));
        assert_eq!(reg.encode_width, Some(2352));
        assert_eq!(reg.hevc, Some(1));
        assert_eq!(reg.num_slices, Some(3));
    }

    #[test]
    fn quest1_root_guard_and_queststack_url_allowlist() {
        use crate::adb::AdbStatus;
        let disconnected = AdbStatus::default();
        assert!(!is_q1_root_missing(&disconnected));

        let q1_unrooted = AdbStatus {
            connected: true,
            device_code: Some("monterey".to_string()),
            root_available: false,
            ..Default::default()
        };
        assert!(is_q1_root_missing(&q1_unrooted));

        let q1_rooted = AdbStatus {
            root_available: true,
            ..q1_unrooted.clone()
        };
        assert!(!is_q1_root_missing(&q1_rooted));

        let q3_unrooted = AdbStatus {
            connected: true,
            device_code: Some("eureka".to_string()),
            root_available: false,
            ..Default::default()
        };
        assert!(!is_q1_root_missing(&q3_unrooted));

        assert!(is_allowed_queststack_url(
            "https://github.com/starseed12345/QuestStack/releases/download/r5/QuestStack-windows-x64.zip"
        ));
        assert!(is_allowed_queststack_url(
            "https://objects.githubusercontent.com/github-production-release-asset/1234"
        ));
        assert!(!is_allowed_queststack_url(
            "http://github.com/starseed12345/QuestStack/releases/download/r5/QuestStack-windows-x64.zip"
        ));
        assert!(!is_allowed_queststack_url(
            "https://evil.example.com/QuestStack-windows-x64.zip"
        ));
    }
}
