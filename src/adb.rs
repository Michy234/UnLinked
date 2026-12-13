use serde::Serialize;
use std::env;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::{supported_headset_info, unsupported_headset_name, Q1_MODULE_ZIP};
use crate::win32::{get_oculus_local_dir, open_folder_in_explorer, random_hex_token, CREATE_NO_WINDOW};

#[derive(Debug, Clone, Serialize, Default)]
pub struct AdbStatus {
    pub adb_found: bool,
    pub adb_path: Option<String>,
    pub connected: bool,
    pub supported: bool,
    pub unsupported_reason: Option<String>,
    pub serial: Option<String>,
    pub device_code: Option<String>,
    pub headset_family: Option<String>,
    pub device_name: Option<String>,
    pub refresh_rate: String,
    pub all_refresh_rates: String,
    pub sf_refresh_rate: String,
    pub verified_boot_state: String,
    pub panel_max_fps: Option<u32>,
    pub retimed_boot_detected: Option<bool>,
    pub timing_module_installed: Option<bool>,
    pub root_available: bool,
    pub error: Option<String>,
}

pub fn find_adb(explicit: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            let pb = PathBuf::from(trimmed);
            return if pb.is_file() { Some(pb) } else { None };
        }
    }

    if let Ok(env_adb) = env::var("ADB_PATH") {
        let pb = PathBuf::from(env_adb.trim());
        if pb.is_file() {
            return Some(pb);
        }
    }

    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            for rel in ["adb.exe", r"platform-tools\adb.exe"] {
                let pb = dir.join(rel);
                if pb.is_file() {
                    return Some(pb);
                }
            }
        }
    }

    if let Ok(path_var) = env::var("PATH") {
        for dir in env::split_paths(&path_var) {
            let pb = dir.join("adb.exe");
            if pb.is_file() {
                return Some(pb);
            }
        }
    }

    let mut cands = Vec::new();
    if let Ok(local_app) = env::var("LOCALAPPDATA") {
        let la = PathBuf::from(local_app);
        cands.push(la.join("Android").join("Sdk").join("platform-tools").join("adb.exe"));
        cands.push(la.join("SideQuest").join("platform-tools").join("adb.exe"));
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        cands.push(PathBuf::from(profile).join("platform-tools").join("adb.exe"));
    }
    cands.push(PathBuf::from(r"C:\platform-tools\adb.exe"));

    cands.into_iter().find(|p| p.is_file())
}

fn run_adb(
    adb: &Path,
    args: &[&str],
    serial: Option<&str>,
    timeout_secs: u64,
) -> Result<(i32, String), String> {
    let tok = random_hex_token(8);
    let tmp = env::temp_dir();
    let out_path = tmp.join(format!("unlinked_adb_out_{tok}.tmp"));
    let err_path = tmp.join(format!("unlinked_adb_err_{tok}.tmp"));

    let out_file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&out_path)
        .map_err(|e| format!("Failed to open ADB stdout temp file: {e}"))?;
    let err_file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&err_path)
        .map_err(|e| {
            let _ = fs::remove_file(&out_path);
            format!("Failed to open ADB stderr temp file: {e}")
        })?;

    let mut cmd = Command::new(adb);
    if let Some(s) = serial {
        cmd.arg("-s").arg(s);
    }
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file))
        .creation_flags(CREATE_NO_WINDOW);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = fs::remove_file(&out_path);
            let _ = fs::remove_file(&err_path);
            return Err(format!("Failed to start adb.exe: {e}"));
        }
    };

    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = fs::remove_file(&out_path);
                let _ = fs::remove_file(&err_path);
                return Err(format!("Failed while waiting for adb.exe: {e}"));
            }
        }
    };

    let stdout = fs::read(&out_path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let stderr = fs::read(&err_path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let _ = fs::remove_file(&out_path);
    let _ = fs::remove_file(&err_path);

    let Some(st) = status else {
        return Err(format!("ADB command timed out after {timeout_secs}s"));
    };

    let mut combined = stdout;
    if !stderr.trim().is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr);
    }

    Ok((st.code().unwrap_or(-1), combined.trim().to_string()))
}

fn parse_max_fps_from_panel_and_display(panel: &str, display: &str) -> Option<u32> {
    if let Some(idx) = panel.find("max_fps=") {
        let rest = &panel[idx + 8..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(v) = digits.parse::<u32>() {
            if v > 0 {
                return Some(v);
            }
        }
    }

    // Fallback: inspect `PhysicalDisplayInfo{..., 120.00001 fps}` from dumpsys display
    let mut best: Option<u32> = None;
    for chunk in display.split(';') {
        if let Some(pos) = chunk.find(" fps") {
            let prefix = chunk[..pos].trim_end();
            if let Some(num_str) = prefix.rsplit([',', ' ', '=', '{']).next() {
                if let Ok(f) = num_str.parse::<f64>() {
                    let rounded = f.round() as u32;
                    if (45..=240).contains(&rounded) {
                        best = Some(best.map_or(rounded, |prev| prev.max(rounded)));
                    }
                }
            }
        }
    }
    best
}

pub fn detect_adb_headset(adb_override: Option<&str>) -> AdbStatus {
    let Some(adb) = find_adb(adb_override) else {
        return AdbStatus {
            adb_found: false,
            error: Some("adb.exe not found. Install Android platform-tools, put adb.exe on PATH, or pass --adb.".to_string()),
            ..Default::default()
        };
    };

    let adb_str = adb.to_string_lossy().to_string();
    let (rc, devices_out) = match run_adb(&adb, &["devices", "-l"], None, 10) {
        Ok(v) => v,
        Err(e) => {
            return AdbStatus {
                adb_found: true,
                adb_path: Some(adb_str),
                error: Some(e),
                ..Default::default()
            };
        }
    };
    if rc != 0 {
        return AdbStatus {
            adb_found: true,
            adb_path: Some(adb_str),
            error: Some(devices_out),
            ..Default::default()
        };
    }

    let mut devices = Vec::new();
    for line in devices_out.lines().skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(serial) = parts.next() else { continue };
        let Some(state) = parts.next() else { continue };
        if state == "device" {
            devices.push(serial.to_string());
        } else if state == "unauthorized" {
            return AdbStatus {
                adb_found: true,
                adb_path: Some(adb_str),
                serial: Some(serial.to_string()),
                error: Some("Device not authorized: accept the USB debugging prompt inside the headset.".to_string()),
                ..Default::default()
            };
        }
    }

    if devices.is_empty() {
        return AdbStatus {
            adb_found: true,
            adb_path: Some(adb_str),
            error: Some("No headset connected over ADB.".to_string()),
            ..Default::default()
        };
    }

    let serial = devices.remove(0);
    let shell_cmd = concat!(
        "echo DEV=$(getprop ro.product.device); ",
        "echo MODEL=$(getprop ro.product.model); ",
        "echo VERIFIED=$(getprop ro.boot.verifiedbootstate); ",
        "echo RATE=$(getprop debug.oculus.refreshRate); ",
        "echo ALLRATES=$(getprop debug.oculus.allRefreshRates); ",
        "echo SFRATE=$(getprop debug.sf.refresh_rate); ",
        "echo SU=$(which su 2>/dev/null); ",
        "echo PANEL=$(cat /sys/class/graphics/fb0/msm_fb_panel_info 2>/dev/null | tr '\\n' ' '); ",
        "echo DISPLAY=$(dumpsys display 2>/dev/null | grep -m 3 -E 'PhysicalDisplayInfo|fps=' | tr '\\n' ';'); ",
        "if [ \"$(getprop ro.product.device)\" = \"monterey\" ] && which su >/dev/null 2>&1; then ",
        "su -c 'if [ -f /data/adb/modules/q1_link_104hz/system/etc/xrs-hmdconfig.capnp.bin ] || [ \"$(stat -c %s /system/etc/xrs-hmdconfig.capnp.bin 2>/dev/null)\" = \"712\" ]; then echo MOD=YES; else echo MOD=NO; fi'; ",
        "fi"
    );

    let (prop_rc, props_out) = match run_adb(&adb, &["shell", shell_cmd], Some(&serial), 12) {
        Ok(v) => v,
        Err(e) => {
            return AdbStatus {
                adb_found: true,
                adb_path: Some(adb_str),
                serial: Some(serial),
                error: Some(e),
                ..Default::default()
            };
        }
    };

    if prop_rc != 0 && props_out.is_empty() {
        return AdbStatus {
            adb_found: true,
            adb_path: Some(adb_str),
            serial: Some(serial),
            error: Some("Failed to query headset properties over ADB.".to_string()),
            ..Default::default()
        };
    }

    let mut dev_code = String::new();
    let mut model = String::new();
    let mut verified_boot = String::new();
    let mut rate = String::new();
    let mut all_rates = String::new();
    let mut sf_rate = String::new();
    let mut su_path = String::new();
    let mut panel_info = String::new();
    let mut display_info = String::new();
    let mut mod_status = String::new();

    for line in props_out.lines() {
        if let Some((k, v)) = line.split_once('=') {
            let val = v.trim().to_string();
            match k.trim() {
                "DEV" => dev_code = val.to_ascii_lowercase(),
                "MODEL" => model = val,
                "VERIFIED" => verified_boot = val,
                "RATE" => rate = val,
                "ALLRATES" => all_rates = val,
                "SFRATE" => sf_rate = val,
                "SU" => su_path = val,
                "PANEL" => panel_info = val,
                "DISPLAY" => display_info = val,
                "MOD" => mod_status = val,
                _ => {}
            }
        }
    }

    let root_available = !su_path.is_empty();
    let panel_max_fps = parse_max_fps_from_panel_and_display(&panel_info, &display_info);

    if let Some((family, display_name, _, _)) = supported_headset_info(&dev_code) {
        let retimed_boot_detected = if dev_code == "monterey" {
            panel_max_fps.map(|f| f > 72)
        } else {
            None
        };
        let timing_module_installed = if dev_code == "monterey" {
            match mod_status.as_str() {
                "YES" => Some(true),
                "NO" => Some(false),
                _ => None,
            }
        } else {
            None
        };

        return AdbStatus {
            adb_found: true,
            adb_path: Some(adb_str),
            connected: true,
            supported: true,
            unsupported_reason: None,
            serial: Some(serial),
            device_code: Some(dev_code),
            headset_family: Some(family.to_string()),
            device_name: Some(display_name.to_string()),
            refresh_rate: rate,
            all_refresh_rates: all_rates,
            sf_refresh_rate: sf_rate,
            verified_boot_state: verified_boot,
            panel_max_fps,
            retimed_boot_detected,
            timing_module_installed,
            root_available,
            error: None,
        };
    }

    let label = unsupported_headset_name(&dev_code)
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            if model.is_empty() {
                "Unknown headset".to_string()
            } else {
                model
            }
        });
    let code_label = if dev_code.is_empty() { "unknown" } else { &dev_code };
    let unsupported_msg = format!(
        "Unsupported headset detected: {label} ({code_label}). UnLinked only supports Meta Quest 1 and Meta Quest Pro."
    );

    AdbStatus {
        adb_found: true,
        adb_path: Some(adb_str),
        connected: true,
        supported: false,
        unsupported_reason: Some(unsupported_msg.clone()),
        serial: Some(serial),
        device_code: Some(dev_code),
        headset_family: None,
        device_name: Some(label),
        refresh_rate: rate,
        all_refresh_rates: all_rates,
        sf_refresh_rate: sf_rate,
        verified_boot_state: verified_boot,
        panel_max_fps,
        retimed_boot_detected: None,
        timing_module_installed: None,
        root_available,
        error: Some(unsupported_msg),
    }
}

pub fn apply_adb_refresh_rate(hz: u32, adb_override: Option<&str>) -> Result<String, String> {
    let info = detect_adb_headset(adb_override);
    if !info.connected {
        return Err(format!(
            "ADB skipped: {}",
            info.error.unwrap_or_else(|| "no headset connected".to_string())
        ));
    }
    if !info.supported {
        return Err(info.unsupported_reason.unwrap_or_else(|| {
            "Unsupported headset connected. UnLinked only supports Meta Quest 1 and Meta Quest Pro.".to_string()
        }));
    }

    let adb = PathBuf::from(info.adb_path.as_deref().unwrap_or("adb.exe"));
    let serial = info.serial.as_deref().unwrap_or("");
    let dev_code = info.device_code.as_deref().unwrap_or("");
    let dev_name = info.device_name.as_deref().unwrap_or("Quest");

    let (cmd_str, mode_desc) = if dev_code == "monterey" {
        (
            format!(
                "setprop debug.oculus.allRefreshRates 1; setprop debug.oculus.refreshRate {hz}; setprop debug.sf.refresh_rate {hz}; settings put system peak_refresh_rate {hz}; settings put system min_refresh_rate {hz}; settings put global peak_refresh_rate {hz}; settings put global min_refresh_rate {hz}"
            ),
            format!("Quest 1 props + system/global -> {hz} Hz"),
        )
    } else {
        (
            format!(
                "setprop debug.oculus.refreshRate {hz}; settings put system peak_refresh_rate {hz}; settings put system min_refresh_rate {hz}"
            ),
            format!("Quest Pro -> {hz} Hz"),
        )
    };

    let (rc, out) = run_adb(&adb, &["shell", &cmd_str], Some(serial), 15)?;
    if rc != 0 {
        return Err(format!("ADB failed on {serial}: {out}"));
    }
    Ok(format!("ADB applied on {dev_name} [{serial}]: {mode_desc}"))
}

pub fn deploy_q1_timing_module(adb_override: Option<&str>) -> Result<String, String> {
    let info = detect_adb_headset(adb_override);
    if !info.connected {
        return Err(info.error.unwrap_or_else(|| "No headset connected over ADB.".to_string()));
    }
    if info.device_code.as_deref() != Some("monterey") {
        return Err(format!(
            "Connected device is {} ({}). The q1_link_104hz timing module is only for Meta Quest 1 (monterey).",
            info.device_name.as_deref().unwrap_or("unknown"),
            info.device_code.as_deref().unwrap_or("unknown")
        ));
    }

    let adb = PathBuf::from(info.adb_path.as_deref().unwrap_or("adb.exe"));
    let serial = info.serial.as_deref().unwrap_or("");
    let tmp_zip = env::temp_dir().join("unlinked_q1_link_104hz.zip");
    fs::write(&tmp_zip, Q1_MODULE_ZIP)
        .map_err(|e| format!("Failed to stage q1_link_104hz.zip: {e}"))?;

    let dest = "/sdcard/Download/q1_link_104hz.zip";
    let push_res = run_adb(
        &adb,
        &["push", &tmp_zip.to_string_lossy(), dest],
        Some(serial),
        25,
    );
    let _ = fs::remove_file(&tmp_zip);

    let (rc, out) = push_res?;
    if rc != 0 {
        return Err(format!("ADB push failed: {out}"));
    }

    if info.root_available {
        if let Ok((irc, iout)) = run_adb(
            &adb,
            &["shell", "su -c 'magisk --install-module /sdcard/Download/q1_link_104hz.zip'"],
            Some(serial),
            20,
        ) {
            if irc == 0 {
                return Ok(format!(
                    "Installed q1_link_104hz Magisk module on Meta Quest 1 [{serial}]. Reboot the headset to activate 90/104 Hz timings."
                ));
            }
            return Ok(format!(
                "Copied module to {dest} on Meta Quest 1 [{serial}] (automatic Magisk install returned: {iout}). Install it inside the Magisk app from Storage and reboot."
            ));
        }
    }

    Ok(format!(
        "Copied module to {dest} on Meta Quest 1 [{serial}]. Open the Magisk app on the headset, install it from Storage, and reboot."
    ))
}

pub fn extract_q1_module_and_open_folder() -> Result<PathBuf, String> {
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let nearby = dir.join("quest1_module");
            if nearby.is_dir() {
                open_folder_in_explorer(&nearby)?;
                return Ok(nearby);
            }
        }
    }

    let out_dir = get_oculus_local_dir().join("UnLinked").join("quest1_module");
    fs::create_dir_all(&out_dir)
        .map_err(|e| format!("Failed to create {}: {e}", out_dir.display()))?;
    let zip_path = out_dir.join("q1_link_104hz.zip");
    fs::write(&zip_path, Q1_MODULE_ZIP)
        .map_err(|e| format!("Failed to extract q1_link_104hz.zip: {e}"))?;
    open_folder_in_explorer(&out_dir)?;
    Ok(out_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_panel_and_display_fps() {
        assert_eq!(
            parse_max_fps_from_panel_and_display("xres=1440 max_fps=120 min_fps=60", ""),
            Some(120)
        );
        assert_eq!(
            parse_max_fps_from_panel_and_display("", "PhysicalDisplayInfo{1440 x 1600, 72.00001 fps, density 2.0}"),
            Some(72)
        );
        assert_eq!(
            parse_max_fps_from_panel_and_display("", "PhysicalDisplayInfo{1440 x 1600, 120.00001 fps, density 2.0}"),
            Some(120)
        );
    }
}
