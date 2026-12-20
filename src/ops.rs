use serde::Serialize;
use std::path::Path;

use crate::adb::{
    apply_headset_refresh_props, clear_q3_refresh_props, deploy_q1_timing_module,
    deploy_qpro_timing_module, detect_adb_headset, enable_all_refresh_rates_adb,
    reboot_headset_adb, remove_headset_timing_module_if_connected, AdbStatus,
};
use crate::asar::{
    check_asar_status, read_ui_hook_config, remove_ui_hook_files, write_ui_hook_files_full,
    AsarStatus, UiHookConfig,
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

pub fn get_full_status(asar_path: &Path, adb_path: Option<&str>) -> FullStatus {
    let asar = check_asar_status(asar_path);
    let ui_hook = read_ui_hook_config();
    let patch_installed = asar.version == "v2" && ui_hook.hook_exists;
    FullStatus {
        registry: read_hkcu_remote_headset(),
        asw_disabled: read_asw_disabled(),
        ovr_service: get_service_status("OVRService"),
        asar,
        ui_hook,
        adb: detect_adb_headset(adb_path),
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
        "  UI hook ({}): extraRates={:?}, q3ExtraRates={:?}, activeHz={}",
        if st.ui_hook.hook_exists { "present" } else { "missing" },
        st.ui_hook.extra_rates,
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
            let boot_str = match st.adb.retimed_boot_detected {
                Some(true) => "retimed (>72 Hz)",
                Some(false) => "STOCK (72 Hz max - retimed boot image required)",
                None => "unknown",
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
                if adb_info.retimed_boot_detected == Some(false) && !force {
                    let msg = format!(
                        "Stock Quest 1 boot image detected (72 Hz max). You must flash a 90 Hz / 104 Hz retimed boot image first. Get it on Discord in {Q1_DISCORD_CHANNEL}: {Q1_DISCORD_URL}"
                    );
                    logger::log_event("INSTALL", &msg);
                    return (false, vec![msg]);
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
        if let Err(e) = write_ui_hook_files_full(
            Q1_EXTRA_RATES,
            Q3_EXTRA_RATES,
            prev_hook.custom_hz,
            active_hz,
            Some("quest3"),
            resolved_adb_path,
        ) {
            logs.push(e);
            logger::log_lines("INSTALL", &logs);
            return (false, logs);
        }
        logs.push(format!(
            "Installed Meta Horizon Client refresh rate hook (Quest 3 presets {Q3_EXTRA_RATES:?} Hz + Custom Hz)."
        ));

        match hook::extract_hook_dll() {
            Ok(p) => logs.push(format!("Extracted PC hook DLL to {}.", p.display())),
            Err(e) => {
                logs.push(e);
                logger::log_lines("INSTALL", &logs);
                return (false, logs);
            }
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
                    let _ = write_ui_hook_files_full(
                        &prev_hook.extra_rates,
                        &prev_hook.q3_extra_rates,
                        prev_hook.custom_hz,
                        prev_hook.active_hz,
                        prev_hook.headset_family.as_deref(),
                        prev_hook.adb_path.as_deref(),
                    );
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
                ("quest1", quest1_extra_rates(adb_info.panel_max_fps))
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

    if let Err(e) = write_ui_hook_files_full(
        &extra_rates,
        &prev_hook.q3_extra_rates,
        prev_hook.custom_hz,
        active_hz,
        Some(family),
        resolved_adb_path,
    ) {
        logs.push(e);
        logger::log_lines("INSTALL", &logs);
        return (false, logs);
    }
    logs.push(format!(
        "Installed Meta Horizon Client refresh rate hook ({extra_rates:?} Hz)."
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
                    let _ = write_ui_hook_files_full(
                        &prev_hook.extra_rates,
                        &prev_hook.q3_extra_rates,
                        prev_hook.custom_hz,
                        prev_hook.active_hz,
                        prev_hook.headset_family.as_deref(),
                        prev_hook.adb_path.as_deref(),
                    );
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

pub fn remove_patch(
    asar_path: &Path,
    adb_path: Option<&str>,
    restart_service: bool,
) -> (bool, Vec<String>) {
    logger::log_event(
        "REMOVE",
        &format!(
            "Starting remove_patch (asar={}, restart={restart_service})",
            asar_path.display()
        ),
    );
    let mut logs = Vec::new();
    let prev_reg = read_hkcu_remote_headset();
    let prev_hook = read_ui_hook_config();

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
                    let _ = write_ui_hook_files_full(
                        &prev_hook.extra_rates,
                        &prev_hook.q3_extra_rates,
                        prev_hook.custom_hz,
                        prev_hook.active_hz,
                        prev_hook.headset_family.as_deref(),
                        prev_hook.adb_path.as_deref(),
                    );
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

    if let Some(msg) = clear_q3_refresh_props(adb_path) {
        logs.push(msg);
    }

    if let Some(msg) = remove_headset_timing_module_if_connected(adb_path) {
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
    if let Err(e) = write_hkcu_remote_headset(&reg) {
        return (false, vec![e]);
    }
    logs.push(format!("Set HKCU\\Software\\Oculus\\RemoteHeadset\\RefreshRate = {hz} Hz."));

    let prev = read_ui_hook_config();
    let custom_hz = if Q3_EXTRA_RATES.contains(&hz) {
        prev.custom_hz
    } else {
        Some(hz)
    };
    if let Err(e) = write_ui_hook_files_full(
        &prev.extra_rates,
        &prev.q3_extra_rates,
        custom_hz,
        Some(hz),
        prev.headset_family.as_deref(),
        prev.adb_path.as_deref(),
    ) {
        logs.push(format!("Warning updating UI hook config: {e}"));
    }

    let adb_info = detect_adb_headset(adb_path);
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
    fn quest1_extra_rates_caps_to_90hz_when_panel_max_is_90() {
        assert_eq!(quest1_extra_rates(Some(90)), vec![72, 90]);
        assert_eq!(quest1_extra_rates(Some(102)), vec![72, 90]);
        assert_eq!(quest1_extra_rates(Some(104)), vec![72, 90, 104]);
        assert_eq!(quest1_extra_rates(Some(120)), vec![72, 90, 104]);
        assert_eq!(quest1_extra_rates(None), vec![72, 90, 104]);
    }
}
