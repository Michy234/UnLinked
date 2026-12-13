use serde::Serialize;
use std::path::Path;

use crate::adb::{apply_adb_refresh_rate, detect_adb_headset, AdbStatus};
use crate::asar::{
    check_asar_status, clear_ui_hook_active_hz, read_ui_hook_config, remove_ui_hook_files,
    write_ui_hook_files, AsarStatus, UiHookConfig,
};
use crate::config::{default_ui_rates, PRESETS, Preset};
use crate::win32::{
    delete_hkcu_refresh_rate, get_service_status, kill_horizon_client_processes, read_asw_disabled,
    read_hkcu_remote_headset, run_elevated_ops, write_hkcu_remote_headset, ElevatedOps,
    RemoteHeadsetReg,
};

#[derive(Debug, Clone)]
pub struct ApplyRequest {
    pub hz: Option<u32>,
    pub bitrate: Option<u32>,
    pub dbr: Option<u32>,
    pub dbr_max: Option<u32>,
    pub encode_width: Option<u32>,
    pub hevc: Option<u32>,
    pub num_slices: Option<u32>,
    pub asw_disabled: Option<u32>,
    pub patch_ui: bool,
    pub apply_adb: bool,
    pub restart_service: bool,
    pub ui_rates: Option<Vec<u32>>,
    pub headset_family: Option<String>,
    pub allow_offline: bool,
    pub force: bool,
    pub adb_only: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FullStatus {
    pub registry: RemoteHeadsetReg,
    pub asw_disabled: Option<u32>,
    pub ovr_service: String,
    pub asar: AsarStatus,
    pub ui_hook: UiHookConfig,
    pub adb: AdbStatus,
    pub presets: &'static [Preset],
}

pub fn get_full_status(asar_path: &Path, adb_path: Option<&str>) -> FullStatus {
    FullStatus {
        registry: read_hkcu_remote_headset(),
        asw_disabled: read_asw_disabled(),
        ovr_service: get_service_status("OVRService"),
        asar: check_asar_status(asar_path),
        ui_hook: read_ui_hook_config(),
        adb: detect_adb_headset(adb_path),
        presets: PRESETS,
    }
}

pub fn format_status_report(asar_path: &Path, adb_path: Option<&str>) -> String {
    let st = get_full_status(asar_path, adb_path);
    let r = &st.registry;
    let opt = |v: Option<u32>| v.map(|x| x.to_string()).unwrap_or_else(|| "None".to_string());

    let mut lines = vec![
        "=== PC Registry (HKCU\\Software\\Oculus\\RemoteHeadset) ===".to_string(),
        format!(
            "  RefreshRate={}, BitrateMbps={}, DBR={}, DBRMax={}, EncodeWidth={}, HEVC={}, NumSlices={}",
            opt(r.refresh_rate),
            opt(r.bitrate_mbps),
            opt(r.dbr),
            opt(r.dbr_max),
            opt(r.encode_width),
            opt(r.hevc),
            opt(r.num_slices),
        ),
        format!("  HKLM\\Software\\Oculus\\AswDisabled = {}", opt(st.asw_disabled)),
        format!("  OVRService State = {}", st.ovr_service),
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
        "  UI hook ({}): extraRates={:?}, activeHz={}",
        if st.ui_hook.hook_exists { "present" } else { "missing" },
        st.ui_hook.extra_rates,
        opt(st.ui_hook.active_hz)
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
            "  debug.oculus.refreshRate={}, debug.sf.refresh_rate={}, panel_max_fps={}",
            if st.adb.refresh_rate.is_empty() { "(unset)" } else { &st.adb.refresh_rate },
            if st.adb.sf_refresh_rate.is_empty() { "(unset)" } else { &st.adb.sf_refresh_rate },
            opt(st.adb.panel_max_fps)
        ));
        if st.adb.device_code.as_deref() == Some("monterey") {
            let boot_str = match st.adb.retimed_boot_detected {
                Some(true) => "retimed (>72 Hz)",
                Some(false) => "STOCK (72 Hz max - retimed boot image required for 90/104 Hz)",
                None => "unknown",
            };
            let mod_str = match st.adb.timing_module_installed {
                Some(true) => "installed",
                Some(false) => "NOT installed (install q1_link_104hz.zip)",
                None => "unknown (grant su / check Magisk)",
            };
            lines.push(format!("  Quest 1 boot image: {boot_str} | Timing module: {mod_str}"));
        }
        if let Some(reason) = &st.adb.unsupported_reason {
            lines.push(format!("  Warning: {reason}"));
        }
        if st.adb.device_code.as_deref() == Some("seacliff") {
            let oc_str = match st.adb.oc_module.as_deref() {
                Some(m) => format!("{m} (panel max {} Hz)", st.adb.panel_max_fps.unwrap_or(120)),
                None => format!("stock ({} Hz max)", st.adb.panel_max_fps.unwrap_or(90)),
            };
            let mod_str = match st.adb.timing_module_installed {
                Some(true) => "installed",
                Some(false) => "NOT installed (run --install-qpro-module for >90 Hz)",
                None => "unknown (root needed for >90 Hz module)",
            };
            let cac = if st.adb.cac_mode.is_empty() { "default" } else { &st.adb.cac_mode };
            lines.push(format!("  Quest Pro display OC: {oc_str} | cac_mode={cac} | Timing module: {mod_str}"));
        }
    } else {
        lines.push(format!(
            "  {}",
            st.adb.error.as_deref().unwrap_or("Not connected")
        ));
    }

    lines.join("\n")
}

pub fn apply_configuration(
    mut req: ApplyRequest,
    asar_path: &Path,
    adb_path: Option<&str>,
) -> (bool, Vec<String>) {
    let mut logs = Vec::new();

    if let Some(w) = req.encode_width {
        if w > 0 && w % 16 != 0 {
            let rounded = (w / 16) * 16;
            req.encode_width = Some(rounded);
            logs.push(format!(
                "EncodeWidth rounded down to a multiple of 16: {rounded} px."
            ));
        }
    }

    if let Some(hz) = req.hz {
        if !(60..=180).contains(&hz) {
            return (
                false,
                vec![format!(
                    "Invalid refresh rate: {hz} Hz (supported range: 60..180 Hz)."
                )],
            );
        }
    }

    if req.adb_only {
        let Some(hz) = req.hz else {
            return (false, vec!["Target --hz is required for --adb-only.".to_string()]);
        };
        return match apply_adb_refresh_rate(hz, adb_path) {
            Ok(m) => (true, vec![m]),
            Err(e) => (false, vec![e]),
        };
    }

    // Mandatory ADB headset verification (unless explicitly overridden with --allow-offline)
    let adb_info = detect_adb_headset(adb_path);
    if !req.allow_offline {
        if !adb_info.connected {
            return (
                false,
                vec![format!(
                    "Headset connection required: {}. Connect your Meta Quest 1 or Meta Quest Pro over USB with ADB enabled before applying.",
                    adb_info.error.unwrap_or_else(|| "no ADB device found".to_string())
                )],
            );
        }
        if !adb_info.supported {
            return (
                false,
                vec![adb_info.unsupported_reason.unwrap_or_else(|| {
                    "Unsupported headset connected. UnLinked only supports Meta Quest 1 and Meta Quest Pro.".to_string()
                })],
            );
        }

        let detected_family = adb_info.headset_family.as_deref();
        if let (Some(req_fam), Some(det_fam)) = (req.headset_family.as_deref(), detected_family) {
            if req_fam != det_fam && !req.force {
                return (
                    false,
                    vec![format!(
                        "Selected profile is for {req_fam}, but the connected ADB headset is {} ({det_fam}). Switch to the matching headset profile first.",
                        adb_info.device_name.as_deref().unwrap_or("different")
                    )],
                );
            }
        }
        if req.headset_family.is_none() {
            req.headset_family = adb_info.headset_family.clone();
        }

        if adb_info.device_code.as_deref() == Some("monterey") {
            if let Some(hz) = req.hz {
                if hz > 104 && !req.force {
                    return (
                        false,
                        vec![format!(
                            "Meta Quest 1 supports up to 104 Hz ({hz} Hz requested). Lower the refresh rate to 104 Hz or less."
                        )],
                    );
                }
                if hz > 72 && !req.force {
                    if adb_info.retimed_boot_detected == Some(false) {
                        return (
                            false,
                            vec![format!(
                                "Stock Quest 1 boot image detected (display max: {} Hz). You must install a 90 Hz / 104 Hz retimed boot image on your Quest 1 before applying {hz} Hz. Modifying stock alone cannot exceed 72 Hz.",
                                adb_info.panel_max_fps.unwrap_or(72)
                            )],
                        );
                    }
                    if adb_info.timing_module_installed == Some(false) {
                        return (
                            false,
                            vec![
                                "Quest 1 timing module (q1_link_104hz) is not installed on the headset. Install the timing module first and reboot your Quest 1 so Meta Horizon Link receives 90/104 Hz timings.".to_string(),
                            ],
                        );
                    }
                }
            }
        }

        if adb_info.device_code.as_deref() == Some("seacliff") {
            if let Some(hz) = req.hz {
                if hz > 90 && !req.force {
                    let panel_max = adb_info.panel_max_fps.unwrap_or(90);
                    if adb_info.oc_module.is_none() && panel_max < hz {
                        return (
                            false,
                            vec![format!(
                                "Stock Meta Quest Pro detected ({panel_max} Hz max). Applying {hz} Hz requires CreoleVR/quest-pro-display-overclock (qp_refresh120 up to 120 Hz or qp_refresh165 up to 180 Hz) installed in Magisk."
                            )],
                        );
                    }
                    if adb_info.oc_module.as_deref() == Some("qp_refresh120") && hz > 120 {
                        return (
                            false,
                            vec![format!(
                                "Quest Pro module qp_refresh120 is capped at 120 Hz ({hz} Hz requested). Replace it with qp_refresh165 from CreoleVR/quest-pro-display-overclock and reboot."
                            )],
                        );
                    }
                    if panel_max < hz {
                        return (
                            false,
                            vec![format!(
                                "Connected Quest Pro reports max {panel_max} Hz, below requested {hz} Hz."
                            )],
                        );
                    }
                    if adb_info.timing_module_installed == Some(false) {
                        return (
                            false,
                            vec![
                                "Quest Pro Link timing module (qpro_link_oc) is not installed on the headset. Click 'Install Quest Pro Timing Module' (or run --install-qpro-module) and reboot so Meta Horizon Link does not crash with 'No timing info'.".to_string(),
                            ],
                        );
                    }
                }
            }
        }
    }

    let prev_reg = read_hkcu_remote_headset();
    let prev_hook = read_ui_hook_config();

    let next_reg = RemoteHeadsetReg {
        refresh_rate: req.hz,
        bitrate_mbps: req.bitrate,
        dbr: req.dbr,
        dbr_max: req.dbr_max,
        encode_width: req.encode_width,
        hevc: req.hevc,
        num_slices: req.num_slices,
    };
    if let Err(e) = write_hkcu_remote_headset(&next_reg) {
        return (false, vec![e]);
    }

    let mut summary_parts = Vec::new();
    if let Some(v) = next_reg.refresh_rate {
        summary_parts.push(format!("RefreshRate={v}"));
    }
    if let Some(v) = next_reg.bitrate_mbps {
        summary_parts.push(format!("BitrateMbps={v}"));
    }
    if let Some(v) = next_reg.dbr {
        summary_parts.push(format!("DBR={v}"));
    }
    if let Some(v) = next_reg.dbr_max {
        summary_parts.push(format!("DBRMax={v}"));
    }
    if let Some(v) = next_reg.encode_width {
        summary_parts.push(format!("EncodeWidth={v}"));
    }
    if let Some(v) = next_reg.hevc {
        summary_parts.push(format!("HEVC={v}"));
    }
    if let Some(v) = next_reg.num_slices {
        summary_parts.push(format!("NumSlices={v}"));
    }
    logs.push(format!("PC registry updated: {}", summary_parts.join(", ")));

    let resolved_rates = if let Some(ref explicit) = req.ui_rates {
        let mut r: Vec<u32> = explicit
            .iter()
            .copied()
            .filter(|&x| (60..=180).contains(&x))
            .collect();
        if let Some(hz) = req.hz {
            if (60..=180).contains(&hz) && !r.contains(&hz) {
                r.push(hz);
            }
        }
        r.sort_unstable();
        r.dedup();
        r
    } else {
        default_ui_rates(req.headset_family.as_deref(), req.hz)
    };

    if let Err(e) = write_ui_hook_files(&resolved_rates, req.hz) {
        let _ = write_hkcu_remote_headset(&prev_reg);
        logs.push(e);
        return (false, logs);
    }
    logs.push(format!(
        "Meta Horizon UI rate list updated: {:?} Hz (active: {:?} Hz).",
        resolved_rates, req.hz
    ));

    let mut elev_ops = ElevatedOps::default();
    let mut needs_elev = false;

    if req.patch_ui {
        let asar_info = check_asar_status(asar_path);
        if asar_info.unknown > 0 {
            logs.push(format!(
                "UI patch warning: {}",
                asar_info.error.unwrap_or_else(|| "pattern mismatch in app.asar".to_string())
            ));
        } else if asar_info.pending > 0 {
            elev_ops.asar_action = Some("patch".to_string());
            elev_ops.asar_path = Some(asar_path.to_string_lossy().to_string());
            needs_elev = true;
        } else {
            logs.push(format!(
                "Meta Horizon UI is already patched (V2 {}/{}).",
                asar_info.patched, asar_info.total
            ));
        }
    }

    if let Some(asw) = req.asw_disabled {
        if read_asw_disabled() != Some(asw) {
            elev_ops.asw_disabled = Some(asw);
            needs_elev = true;
        }
    }

    if req.restart_service {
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
                let mut rolled_back = write_hkcu_remote_headset(&prev_reg).is_ok();
                if prev_hook.hook_exists {
                    if write_ui_hook_files(&prev_hook.extra_rates, prev_hook.active_hz).is_err() {
                        rolled_back = false;
                    }
                } else {
                    remove_ui_hook_files();
                }
                if rolled_back {
                    logs.push("Rolled back the registry and UI hook because the elevated step did not finish.".to_string());
                } else {
                    logs.push("Rollback warning: could not restore previous registry/hook state.".to_string());
                }
                return (false, logs);
            }
        }
    }

    if req.apply_adb {
        match req.hz {
            Some(hz) => match apply_adb_refresh_rate(hz, adb_path) {
                Ok(msg) => logs.push(msg),
                Err(err_msg) => {
                    logs.push(err_msg);
                    return (false, logs);
                }
            },
            None => logs.push("ADB skipped: no refresh rate was selected.".to_string()),
        }
    }

    (true, logs)
}

pub fn reset_to_stock(
    revert_ui: bool,
    restart_service: bool,
    asw_disabled: u32,
    asar_path: &Path,
) -> (bool, Vec<String>) {
    let mut logs = Vec::new();
    let prev_reg = read_hkcu_remote_headset();
    let prev_hook = read_ui_hook_config();

    if let Err(e) = write_hkcu_remote_headset(&RemoteHeadsetReg::default()) {
        return (false, vec![e]);
    }
    logs.push("Removed all custom overrides from HKCU\\Software\\Oculus\\RemoteHeadset.".to_string());

    if revert_ui {
        let removed = remove_ui_hook_files();
        if !removed.is_empty() {
            logs.push("Removed the UI hook files in %LOCALAPPDATA%\\Oculus.".to_string());
        }
    } else if let Err(e) = write_ui_hook_files(&prev_hook.extra_rates, None) {
        logs.push(e);
    }

    let mut elev_ops = ElevatedOps::default();
    let mut needs_elev = false;

    if revert_ui {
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
    }

    if read_asw_disabled() != Some(asw_disabled) {
        elev_ops.asw_disabled = Some(asw_disabled);
        needs_elev = true;
    }

    if restart_service {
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
                    let _ = write_ui_hook_files(&prev_hook.extra_rates, prev_hook.active_hz);
                }
                logs.push("Rolled back the registry and UI hook because the elevated step did not finish.".to_string());
                return (false, logs);
            }
        }
    }

    (true, logs)
}

pub fn fix_link_wont_launch(restart_service: bool) -> (bool, Vec<String>) {
    let mut logs = Vec::new();

    match delete_hkcu_refresh_rate() {
        Ok(Some(prev_hz)) => logs.push(format!(
            "Deleted HKCU\\Software\\Oculus\\RemoteHeadset\\RefreshRate (was {prev_hz} Hz)."
        )),
        Ok(None) => logs.push(
            "HKCU\\Software\\Oculus\\RemoteHeadset\\RefreshRate was already unset.".to_string(),
        ),
        Err(e) => return (false, vec![e]),
    }

    match clear_ui_hook_active_hz() {
        Ok(true) => logs.push("Cleared activeHz inside %LOCALAPPDATA%\\Oculus\\meta_link_hz_config.json.".to_string()),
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
                return (false, logs);
            }
        }
    } else {
        logs.extend(kill_horizon_client_processes());
    }

    logs.push("Launch fix complete. You can now open Meta Horizon Link normally.".to_string());
    (true, logs)
}
