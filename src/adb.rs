use serde::Serialize;
use std::env;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::capnp::{build_magisk_module_zip, extend_xrs_hmdconfig};
use crate::config::{
    supported_headset_info, unsupported_headset_name, TargetMode, Q1_MODULE_ZIP, Q3_MAX_HZ,
    Q3_MIN_HZ, Q3_SCALING_THRESHOLD_HZ,
};
use crate::logger;
use crate::win32::{get_oculus_local_dir, random_hex_token, CREATE_NO_WINDOW};

pub const PLATFORM_TOOLS_URL: &str =
    "https://dl.google.com/android/repository/platform-tools-latest-windows.zip";
pub const REQUIRED_ADB_FILES: &[&str] = &["adb.exe", "AdbWinApi.dll", "AdbWinUsbApi.dll"];

pub fn managed_adb_dir() -> PathBuf {
    get_oculus_local_dir().join("platform-tools")
}

pub fn managed_adb_path() -> PathBuf {
    managed_adb_dir().join("adb.exe")
}

fn has_complete_adb_dir(dir: &Path) -> bool {
    REQUIRED_ADB_FILES.iter().all(|f| {
        let p = dir.join(f);
        p.is_file() && fs::metadata(&p).map(|m| m.len() > 0).unwrap_or(false)
    })
}

fn system32_tool(name: &str) -> PathBuf {
    if let Ok(root) = env::var("SystemRoot") {
        let p = PathBuf::from(root).join("System32").join(name);
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from(name)
}

fn run_tool_hidden(tool: &Path, args: &[&str], timeout_secs: u64) -> Result<(i32, String), String> {
    let tok = random_hex_token(8);
    let tmp = env::temp_dir();
    let out_path = tmp.join(format!("unlinked_tool_out_{tok}.tmp"));
    let err_path = tmp.join(format!("unlinked_tool_err_{tok}.tmp"));

    let out_file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&out_path)
        .map_err(|e| format!("Failed to open stdout temp file: {e}"))?;
    let err_file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&err_path)
        .map_err(|e| {
            let _ = fs::remove_file(&out_path);
            format!("Failed to open stderr temp file: {e}")
        })?;

    let mut child = match Command::new(tool)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = fs::remove_file(&out_path);
            let _ = fs::remove_file(&err_path);
            return Err(format!("Failed to launch {}: {e}", tool.display()));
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
                thread::sleep(Duration::from_millis(100));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = fs::remove_file(&out_path);
                let _ = fs::remove_file(&err_path);
                return Err(format!("Failed waiting for {}: {e}", tool.display()));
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
        return Err(format!("{} timed out after {timeout_secs}s", tool.display()));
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

/// Downloads Google's official Android platform-tools archive and extracts only
/// `adb.exe`, `AdbWinApi.dll`, and `AdbWinUsbApi.dll` into `%LOCALAPPDATA%\Oculus\platform-tools\`.
pub fn ensure_adb_downloaded() -> Result<PathBuf, String> {
    let dest_dir = managed_adb_dir();
    if has_complete_adb_dir(&dest_dir) {
        return Ok(dest_dir.join("adb.exe"));
    }

    let tok = random_hex_token(8);
    let stage = env::temp_dir().join(format!("unlinked_pt_{tok}"));
    let zip_path = stage.join("platform-tools.zip");
    fs::create_dir_all(&stage)
        .map_err(|e| format!("Failed to create temp folder for ADB download: {e}"))?;

    let curl = system32_tool("curl.exe");
    let zip_str = zip_path.to_string_lossy().to_string();
    logger::log_event("ADB", &format!("Downloading platform-tools from {PLATFORM_TOOLS_URL}"));
    let dl_res = run_tool_hidden(
        &curl,
        &[
            "-fsSL",
            "--retry",
            "2",
            "--connect-timeout",
            "15",
            "--max-time",
            "120",
            "-o",
            &zip_str,
            PLATFORM_TOOLS_URL,
        ],
        130,
    );
    let (dl_rc, dl_out) = match dl_res {
        Ok(v) => v,
        Err(e) => {
            let _ = fs::remove_dir_all(&stage);
            return Err(format!(
                "Could not download Android platform-tools ({e}). Install it manually from https://developer.android.com/tools/releases/platform-tools"
            ));
        }
    };
    if dl_rc != 0 || !zip_path.is_file() {
        let _ = fs::remove_dir_all(&stage);
        return Err(format!(
            "Failed to download Android platform-tools (rc={dl_rc}: {dl_out}). Check your internet connection or install ADB manually."
        ));
    }

    let tar = system32_tool("tar.exe");
    let stage_str = stage.to_string_lossy().to_string();
    let ex_res = run_tool_hidden(
        &tar,
        &[
            "-xf",
            &zip_str,
            "-C",
            &stage_str,
            "platform-tools/adb.exe",
            "platform-tools/AdbWinApi.dll",
            "platform-tools/AdbWinUsbApi.dll",
        ],
        45,
    );
    let (ex_rc, ex_out) = match ex_res {
        Ok(v) => v,
        Err(e) => {
            let _ = fs::remove_dir_all(&stage);
            return Err(format!("Could not extract platform-tools archive ({e})."));
        }
    };
    if ex_rc != 0 {
        let _ = fs::remove_dir_all(&stage);
        return Err(format!(
            "Failed to extract ADB files from platform-tools.zip (rc={ex_rc}: {ex_out})."
        ));
    }

    let extracted_dir = stage.join("platform-tools");
    if !has_complete_adb_dir(&extracted_dir) {
        let _ = fs::remove_dir_all(&stage);
        return Err("Downloaded platform-tools archive is missing adb.exe or WinAPI DLLs.".to_string());
    }

    fs::create_dir_all(&dest_dir)
        .map_err(|e| {
            let _ = fs::remove_dir_all(&stage);
            format!("Failed to create {}: {e}", dest_dir.display())
        })?;
    for fname in REQUIRED_ADB_FILES {
        let src = extracted_dir.join(fname);
        let dst = dest_dir.join(fname);
        if let Err(e) = fs::copy(&src, &dst) {
            let _ = fs::remove_dir_all(&stage);
            return Err(format!("Failed to copy {fname} to {}: {e}", dest_dir.display()));
        }
    }
    let _ = fs::remove_dir_all(&stage);

    let adb_exe = dest_dir.join("adb.exe");
    logger::log_event("ADB", &format!("Installed managed ADB at {}", adb_exe.display()));
    Ok(adb_exe)
}

/// Returns an existing `adb.exe`, or downloads Google's official platform-tools when no
/// explicit `--adb` path was provided.
pub fn ensure_adb_available(explicit: Option<&str>) -> Result<PathBuf, String> {
    if let Some(p) = find_adb(explicit) {
        return Ok(p);
    }
    if let Some(exp) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return Err(format!("adb.exe not found at explicit path: {exp}"));
    }
    ensure_adb_downloaded()
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, Default)]
pub enum RootMethod {
    #[default]
    None,
    AdbRoot,
    Su,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AdbRootOutcome {
    AlreadyRoot,
    RestartingAsRoot,
    Denied,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, Default)]
pub enum Quest1BootKind {
    #[default]
    Unknown,
    Stock,
    Hz90,
    Hz104,
}

impl Quest1BootKind {
    pub fn from_panel_max_fps(panel_max_fps: Option<u32>) -> Self {
        match panel_max_fps {
            Some(fps) if fps <= 72 => Self::Stock,
            Some(fps) if fps >= 100 => Self::Hz104,
            Some(fps) if fps > 72 => Self::Hz90,
            _ => Self::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Stock => "Stock (72 Hz)",
            Self::Hz90 => "90 Hz retimed",
            Self::Hz104 => "104 Hz retimed",
            Self::Unknown => "Unknown",
        }
    }
}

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
    pub force_display_scaling: String,
    pub verified_boot_state: String,
    pub panel_max_fps: Option<u32>,
    pub xrs_hmdconfig_size: Option<u64>,
    pub retimed_boot_detected: Option<bool>,
    pub q1_boot_kind: Quest1BootKind,
    pub timing_module_installed: Option<bool>,
    pub timing_module_pending_reboot: bool,
    pub oc_module: Option<String>,
    pub cac_mode: String,
    pub root_available: bool,
    pub root_method: RootMethod,
    pub magisk_path: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TimingDeployResult {
    pub installed_automatically: bool,
    pub message: String,
}

pub fn classify_q1_timing_state(xrs_size: Option<u64>, su_mod_status: &str) -> (Option<bool>, bool) {
    if su_mod_status == "NO" {
        return (Some(false), false);
    }
    if xrs_size.is_some_and(|s| s >= 640) {
        (Some(true), false)
    } else if xrs_size.is_some_and(|s| s > 0 && s < 640) {
        let pending = su_mod_status == "YES" || su_mod_status == "PENDING";
        (Some(false), pending)
    } else {
        match su_mod_status {
            "YES" => (Some(true), false),
            "PENDING" => (Some(false), true),
            _ => (None, false),
        }
    }
}

fn parse_adb_root_response(rc: i32, output: &str) -> AdbRootOutcome {
    let lower = output.to_ascii_lowercase();
    if lower.contains("already running as root") {
        AdbRootOutcome::AlreadyRoot
    } else if lower.contains("cannot run as root")
        || lower.contains("production builds")
        || lower.contains("not allowed")
        || lower.contains("disabled")
    {
        AdbRootOutcome::Denied
    } else if rc == 0 {
        AdbRootOutcome::RestartingAsRoot
    } else {
        AdbRootOutcome::Denied
    }
}

fn ensure_adb_root(adb: &Path, serial: &str, already_uid_zero: bool) -> bool {
    if already_uid_zero {
        return true;
    }
    let (rc, out) = match run_adb(adb, &["root"], Some(serial), 6) {
        Ok(v) => v,
        Err(e) => {
            logger::log_event("ADB", &format!("adb root failed for {serial}: {e}"));
            return false;
        }
    };
    let outcome = parse_adb_root_response(rc, &out);
    logger::log_event(
        "ADB",
        &format!("adb root ({serial}) rc={rc} outcome={outcome:?} out={out}"),
    );
    match outcome {
        AdbRootOutcome::AlreadyRoot => true,
        AdbRootOutcome::Denied => false,
        AdbRootOutcome::RestartingAsRoot => {
            for _ in 0..15 {
                thread::sleep(Duration::from_millis(300));
                if let Ok((0, id_out)) = run_adb(adb, &["shell", "id -u"], Some(serial), 2) {
                    if id_out.trim() == "0" {
                        logger::log_event("ADB", &format!("adbd reconnected as uid=0 on {serial}"));
                        return true;
                    }
                }
            }
            logger::log_event(
                "ADB",
                &format!("Timed out waiting for adbd uid=0 reconnect on {serial}"),
            );
            false
        }
    }
}

fn wrap_su_command(script: &str) -> String {
    let escaped = script.replace('\'', "'\\''");
    format!("su -c '{escaped}'")
}

fn run_root_shell(
    adb: &Path,
    serial: &str,
    method: RootMethod,
    script: &str,
    timeout_secs: u64,
) -> Result<(i32, String), String> {
    match method {
        RootMethod::AdbRoot => run_adb(adb, &["shell", script], Some(serial), timeout_secs),
        RootMethod::Su => run_adb(
            adb,
            &["shell", &wrap_su_command(script)],
            Some(serial),
            timeout_secs,
        ),
        RootMethod::None => Err(
            "Root access is not available over ADB (neither adb root nor su succeeded).".to_string(),
        ),
    }
}

fn build_magisk_install_script(zip_path: &str) -> String {
    format!(
        "M=$(command -v magisk 2>/dev/null || ls /sbin/magisk /debug_ramdisk/magisk /system/bin/magisk /vendor/bin/magisk /data/adb/magisk/magisk /data/adb/magisk/magisk64 /data/adb/magisk/magisk32 2>/dev/null | head -n 1); if [ -z \"$M\" ]; then echo \"magisk binary not found\"; exit 127; fi; \"$M\" --install-module {zip_path}"
    )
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

    let managed_dir = managed_adb_dir();
    if has_complete_adb_dir(&managed_dir) {
        return Some(managed_dir.join("adb.exe"));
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

fn parse_max_fps_from_drm_modes(drm: &str) -> Option<u32> {
    let mut best: Option<u32> = None;
    for tok in drm.split_whitespace() {
        // Formats seen on Qualcomm DRM DSI connectors: "1800x1920x120x..." or "1800x1920@180"
        if let Some(at_pos) = tok.rfind('@') {
            let digits: String = tok[at_pos + 1..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(v) = digits.parse::<u32>() {
                if (45..=240).contains(&v) {
                    best = Some(best.map_or(v, |p| p.max(v)));
                }
            }
        }
        let mut x_parts = tok.split('x');
        let _w = x_parts.next();
        let _h = x_parts.next();
        if let Some(hz_part) = x_parts.next() {
            let digits: String = hz_part.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(v) = digits.parse::<u32>() {
                if (45..=240).contains(&v) {
                    best = Some(best.map_or(v, |p| p.max(v)));
                }
            }
        }
    }
    best
}

fn parse_max_fps_from_panel_and_display(panel: &str, display: &str, drm: &str) -> Option<u32> {
    if let Some(idx) = panel.find("max_fps=") {
        let rest = &panel[idx + 8..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(v) = digits.parse::<u32>() {
            if v > 0 {
                return Some(v);
            }
        }
    }

    let drm_fps = parse_max_fps_from_drm_modes(drm);

    // Fallback: inspect `PhysicalDisplayInfo{..., 120.00001 fps}` and `DisplayModeRecord{..., fps=120.00001}`
    let mut disp_fps: Option<u32> = None;
    for chunk in display.split(';') {
        if let Some(pos) = chunk.find(" fps") {
            let prefix = chunk[..pos].trim_end();
            if let Some(num_str) = prefix.rsplit([',', ' ', '=', '{']).next() {
                if let Ok(f) = num_str.parse::<f64>() {
                    let rounded = f.round() as u32;
                    if (45..=240).contains(&rounded) {
                        disp_fps = Some(disp_fps.map_or(rounded, |prev| prev.max(rounded)));
                    }
                }
            }
        }
        let mut rest = chunk;
        while let Some(pos) = rest.find("fps=") {
            let after = &rest[pos + 4..];
            let num_str: String = after
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if let Ok(f) = num_str.parse::<f64>() {
                let rounded = f.round() as u32;
                if (45..=240).contains(&rounded) {
                    disp_fps = Some(disp_fps.map_or(rounded, |prev| prev.max(rounded)));
                }
            }
            rest = after;
        }
    }

    match (drm_fps, disp_fps) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn parse_adb_devices_output(output: &str) -> Result<String, (Option<String>, String)> {
    let mut devices: Vec<(String, String)> = Vec::new();
    let mut unauthorized: Option<String> = None;
    let mut offline: Option<String> = None;

    for line in output.lines().skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(serial) = parts.next() else { continue };
        let Some(state) = parts.next() else { continue };
        match state {
            "device" => devices.push((serial.to_string(), trimmed.to_string())),
            "unauthorized" if unauthorized.is_none() => unauthorized = Some(serial.to_string()),
            "offline" if offline.is_none() => offline = Some(serial.to_string()),
            _ => {}
        }
    }

    if !devices.is_empty() {
        let preferred = devices.iter().find(|(_, line)| {
            let lower = line.to_ascii_lowercase();
            lower.contains("device:monterey")
                || lower.contains("device:seacliff")
                || lower.contains("device:eureka")
                || lower.contains("product:vr_monterey")
                || lower.contains("product:seacliff")
                || lower.contains("product:eureka")
        });
        let serial = preferred
            .map(|(s, _)| s.clone())
            .unwrap_or_else(|| devices.remove(0).0);
        return Ok(serial);
    }

    if let Some(serial) = unauthorized {
        return Err((
            Some(serial),
            "Device not authorized: accept the USB debugging prompt inside the headset.".to_string(),
        ));
    }

    if let Some(serial) = offline {
        return Err((
            Some(serial),
            "Headset is offline over ADB: unplug and reconnect the USB cable.".to_string(),
        ));
    }

    Err((None, "No headset connected over ADB.".to_string()))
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

    let serial = match parse_adb_devices_output(&devices_out) {
        Ok(s) => s,
        Err((opt_serial, msg)) => {
            return AdbStatus {
                adb_found: true,
                adb_path: Some(adb_str),
                serial: opt_serial,
                error: Some(msg),
                ..Default::default()
            };
        }
    };

    // Phase 1: fast non-root probe so an ungranted/hanging Magisk su prompt can never hide the headset.
    let shell_cmd = concat!(
        "DEV=$(getprop ro.product.device); ",
        "echo DEV=$DEV; ",
        "echo UID=$(id -u); ",
        "echo MODEL=$(getprop ro.product.model); ",
        "echo VERIFIED=$(getprop ro.boot.verifiedbootstate); ",
        "echo RATE=$(getprop debug.oculus.refreshRate); ",
        "echo ALLRATES=$(getprop debug.oculus.allRefreshRates); ",
        "echo FSCALE=$(getprop debug.oculus.forceDisplayScaling); ",
        "echo SFRATE=$(getprop debug.sf.refresh_rate); ",
        "echo CAC=$(getprop ro.vros.composer.cac_mode); ",
        "echo SU=$(which su 2>/dev/null); ",
        "echo PANEL=$(cat /sys/class/graphics/fb0/msm_fb_panel_info 2>/dev/null | tr '\\n' ' '); ",
        "echo DRM=$(cat /sys/class/drm/card0-DSI-1/modes 2>/dev/null | tr '\\n' ' '); ",
        "echo XRS_SIZE=$(stat -c %s /system/etc/xrs-hmdconfig.capnp.bin 2>/dev/null || wc -c < /system/etc/xrs-hmdconfig.capnp.bin 2>/dev/null); ",
        "echo DISPLAY=$(dumpsys display 2>/dev/null | grep -E 'PhysicalDisplayInfo|DisplayModeRecord' | head -n 6 | tr '\\n' ';'); ",
        "if [ \"$DEV\" = \"seacliff\" ]; then ",
        "if [ -e /dev/qp165_patched ] || grep -q '^qp_refresh165 ' /proc/modules 2>/dev/null; then echo QPOC=qp_refresh165; ",
        "elif [ -e /dev/qp120_patched ] || grep -q '^qp_refresh120 ' /proc/modules 2>/dev/null; then echo QPOC=qp_refresh120; ",
        "else echo QPOC=none; fi; ",
        "fi"
    );

    let (prop_rc, props_out) = match run_adb(&adb, &["shell", shell_cmd], Some(&serial), 8) {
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
    let mut uid_str = String::new();
    let mut model = String::new();
    let mut verified_boot = String::new();
    let mut rate = String::new();
    let mut all_rates = String::new();
    let mut force_display_scaling = String::new();
    let mut sf_rate = String::new();
    let mut cac_mode = String::new();
    let mut su_path = String::new();
    let mut panel_info = String::new();
    let mut drm_info = String::new();
    let mut display_info = String::new();
    let mut xrs_hmdconfig_size: Option<u64> = None;
    let mut mod_status = String::new();
    let mut magisk_path: Option<String> = None;
    let mut qpoc = String::new();
    let mut qpro_mod = String::new();

    for line in props_out.lines() {
        if let Some((k, v)) = line.split_once('=') {
            let val = v.trim().to_string();
            match k.trim() {
                "DEV" => dev_code = val.to_ascii_lowercase(),
                "UID" => uid_str = val,
                "MODEL" => model = val,
                "VERIFIED" => verified_boot = val,
                "RATE" => rate = val,
                "ALLRATES" => all_rates = val,
                "FSCALE" => force_display_scaling = val,
                "SFRATE" => sf_rate = val,
                "CAC" => cac_mode = val,
                "SU" => su_path = val,
                "PANEL" => panel_info = val,
                "DRM" => drm_info = val,
                "XRS_SIZE" => xrs_hmdconfig_size = val.trim().parse::<u64>().ok(),
                "DISPLAY" => display_info = val,
                "MOD" => mod_status = val,
                "QPOC" => qpoc = val,
                "QPRO_MOD" => qpro_mod = val,
                _ => {}
            }
        }
    }

    // Phase 2: separate bounded root check (adb root first, su -c fallback) for Quest 1 / Quest Pro only.
    let mut root_method = RootMethod::None;
    if dev_code == "monterey" || dev_code == "seacliff" {
        if uid_str == "0" || ensure_adb_root(&adb, &serial, false) {
            root_method = RootMethod::AdbRoot;
        } else if !su_path.is_empty() {
            let su_probe = concat!(
                "if command -v timeout >/dev/null 2>&1; then ",
                "timeout 2 su -c 'echo SU_OK=1' 2>/dev/null; ",
                "else ",
                "su -c 'echo SU_OK=1' 2>/dev/null; ",
                "fi"
            );
            if let Ok((0, su_out)) = run_adb(&adb, &["shell", su_probe], Some(&serial), 3) {
                if su_out.lines().any(|l| l.trim() == "SU_OK=1") {
                    root_method = RootMethod::Su;
                }
            }
        }

        if root_method != RootMethod::None {
            let mod_check_script = if dev_code == "monterey" {
                concat!(
                    "if [ -f /data/adb/modules_update/q1_link_104hz/system/etc/xrs-hmdconfig.capnp.bin ]; then echo MOD=PENDING; ",
                    "elif [ -f /data/adb/modules/q1_link_104hz/system/etc/xrs-hmdconfig.capnp.bin ] && [ ! -f /data/adb/modules/q1_link_104hz/disable ]; then echo MOD=YES; ",
                    "else echo MOD=NO; fi; ",
                    "echo XRS_SIZE=$(stat -c %s /system/etc/xrs-hmdconfig.capnp.bin 2>/dev/null || wc -c < /system/etc/xrs-hmdconfig.capnp.bin 2>/dev/null); ",
                    "echo PANEL=$(cat /sys/class/graphics/fb0/msm_fb_panel_info 2>/dev/null | tr '\\n' ' '); ",
                    "echo MAGISK=$(command -v magisk 2>/dev/null || ls /sbin/magisk /debug_ramdisk/magisk /system/bin/magisk /vendor/bin/magisk /data/adb/magisk/magisk /data/adb/magisk/magisk64 /data/adb/magisk/magisk32 2>/dev/null | head -n 1)"
                )
            } else {
                concat!(
                    "if [ -f /data/adb/modules_update/qpro_link_oc/system/etc/xrs-hmdconfig.capnp.bin ]; then echo QPRO_MOD=PENDING; ",
                    "elif [ -f /data/adb/modules/qpro_link_oc/system/etc/xrs-hmdconfig.capnp.bin ] && [ ! -f /data/adb/modules/qpro_link_oc/disable ]; then echo QPRO_MOD=YES; ",
                    "else echo QPRO_MOD=NO; fi; ",
                    "echo XRS_SIZE=$(stat -c %s /system/etc/xrs-hmdconfig.capnp.bin 2>/dev/null || wc -c < /system/etc/xrs-hmdconfig.capnp.bin 2>/dev/null); ",
                    "echo PANEL=$(cat /sys/class/graphics/fb0/msm_fb_panel_info 2>/dev/null | tr '\\n' ' '); ",
                    "echo MAGISK=$(command -v magisk 2>/dev/null || ls /sbin/magisk /debug_ramdisk/magisk /system/bin/magisk /vendor/bin/magisk /data/adb/magisk/magisk /data/adb/magisk/magisk64 /data/adb/magisk/magisk32 2>/dev/null | head -n 1)"
                )
            };
            if let Ok((_, mod_out)) = run_root_shell(&adb, &serial, root_method, mod_check_script, 4) {
                for line in mod_out.lines() {
                    if let Some((k, v)) = line.split_once('=') {
                        let val = v.trim().to_string();
                        match k.trim() {
                            "MOD" => mod_status = val,
                            "QPRO_MOD" => qpro_mod = val,
                            "XRS_SIZE" => {
                                if let Ok(sz) = val.parse::<u64>() {
                                    xrs_hmdconfig_size = Some(sz);
                                }
                            }
                            "PANEL" => {
                                if panel_info.is_empty() && !val.is_empty() {
                                    panel_info = val;
                                }
                            }
                            "MAGISK" => {
                                if !val.is_empty() {
                                    magisk_path = Some(val);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    let root_available = root_method != RootMethod::None;
    let mut panel_max_fps = parse_max_fps_from_panel_and_display(&panel_info, &display_info, &drm_info);
    let oc_module = if dev_code == "seacliff" && (qpoc == "qp_refresh120" || qpoc == "qp_refresh165") {
        Some(qpoc)
    } else {
        None
    };

    if dev_code == "seacliff" {
        let oc_floor = match oc_module.as_deref() {
            Some("qp_refresh165") => Some(180),
            Some("qp_refresh120") => Some(120),
            _ => None,
        };
        panel_max_fps = match (panel_max_fps, oc_floor) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (None, Some(b)) => Some(b),
            (Some(a), None) => Some(a),
            (None, None) => Some(90),
        };
    }

    if let Some((family, display_name, _, _)) = supported_headset_info(&dev_code) {
        let q1_boot_kind = if dev_code == "monterey" {
            Quest1BootKind::from_panel_max_fps(panel_max_fps)
        } else {
            Quest1BootKind::Unknown
        };
        let retimed_boot_detected = if dev_code == "monterey" {
            panel_max_fps.map(|f| f > 72)
        } else {
            None
        };
        let (timing_module_installed, timing_module_pending_reboot) = if dev_code == "monterey" {
            classify_q1_timing_state(xrs_hmdconfig_size, mod_status.as_str())
        } else if dev_code == "seacliff" {
            match qpro_mod.as_str() {
                "YES" => (Some(true), false),
                "PENDING" => (Some(false), true),
                "NO" => (Some(false), false),
                _ => (None, false),
            }
        } else {
            (None, false)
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
            force_display_scaling,
            verified_boot_state: verified_boot,
            panel_max_fps,
            xrs_hmdconfig_size,
            retimed_boot_detected,
            q1_boot_kind,
            timing_module_installed,
            timing_module_pending_reboot,
            oc_module,
            cac_mode,
            root_available,
            root_method,
            magisk_path,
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
        "Unsupported headset detected: {label} ({code_label}). UnLinked supports Meta Quest 1, Meta Quest Pro, and Meta Quest 3."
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
        force_display_scaling,
        verified_boot_state: verified_boot,
        panel_max_fps,
        xrs_hmdconfig_size,
        retimed_boot_detected: None,
        q1_boot_kind: Quest1BootKind::Unknown,
        timing_module_installed: None,
        timing_module_pending_reboot: false,
        oc_module: None,
        cac_mode,
        root_available,
        root_method,
        magisk_path,
        error: Some(unsupported_msg),
    }
}

pub fn enable_all_refresh_rates_adb(adb_override: Option<&str>) -> Result<String, String> {
    let info = detect_adb_headset(adb_override);
    if !info.connected {
        return Err(format!(
            "ADB skipped: {}",
            info.error.unwrap_or_else(|| "no headset connected".to_string())
        ));
    }
    if !info.supported {
        return Err(info.unsupported_reason.unwrap_or_else(|| {
            "Unsupported headset connected. UnLinked supports Meta Quest 1, Meta Quest Pro, and Meta Quest 3.".to_string()
        }));
    }

    let adb = PathBuf::from(info.adb_path.as_deref().unwrap_or("adb.exe"));
    let serial = info.serial.as_deref().unwrap_or("");
    let dev_name = info.device_name.as_deref().unwrap_or("Quest");
    let (rc, out) = run_adb(
        &adb,
        &["shell", "setprop debug.oculus.allRefreshRates 1"],
        Some(serial),
        10,
    )?;
    if rc != 0 {
        return Err(format!("Failed to set debug.oculus.allRefreshRates on {serial}: {out}"));
    }
    Ok(format!("Enabled debug.oculus.allRefreshRates=1 on {dev_name} [{serial}]."))
}

pub fn reboot_headset_adb(
    adb_override: Option<&str>,
    serial_hint: Option<&str>,
) -> Result<String, String> {
    let Some(adb) = find_adb(adb_override) else {
        return Err("Cannot reboot headset: adb.exe not found.".to_string());
    };
    let serial = if let Some(s) = serial_hint.map(str::trim).filter(|s| !s.is_empty()) {
        s.to_string()
    } else {
        let info = detect_adb_headset(adb_override);
        if !info.connected {
            return Err(format!(
                "Cannot reboot headset: {}",
                info.error.unwrap_or_else(|| "no headset connected".to_string())
            ));
        }
        info.serial
            .ok_or_else(|| "Cannot reboot headset: missing ADB serial.".to_string())?
    };

    let (rc, out) = run_adb(&adb, &["reboot"], Some(&serial), 12)?;
    logger::log_event("ADB", &format!("reboot ({serial}) rc={rc} out={out}"));
    if rc == 0 {
        Ok(format!(
            "Rebooting headset [{serial}] automatically to apply Magisk timing module changes. Wait for the headset to finish booting before opening Meta Horizon Link."
        ))
    } else {
        Err(format!(
            "Failed to reboot headset [{serial}] automatically ({out}). Reboot the headset manually before selecting >72 Hz."
        ))
    }
}

pub fn apply_headset_refresh_props(adb_override: Option<&str>, hz: u32) -> Result<String, String> {
    if !(Q3_MIN_HZ..=Q3_MAX_HZ).contains(&hz) {
        return Err(format!(
            "Refresh rate {hz} Hz is outside the valid range ({Q3_MIN_HZ}-{Q3_MAX_HZ} Hz)."
        ));
    }
    let info = detect_adb_headset(adb_override);
    if !info.connected {
        return Err(format!(
            "ADB skipped: {}",
            info.error.unwrap_or_else(|| "no headset connected".to_string())
        ));
    }
    let dev_code = info.device_code.as_deref().unwrap_or("");
    let adb = PathBuf::from(info.adb_path.as_deref().unwrap_or("adb.exe"));
    let serial = info.serial.as_deref().unwrap_or("");

    match dev_code {
        "eureka" => {
            let scaling = if hz > Q3_SCALING_THRESHOLD_HZ { 1 } else { 0 };
            let cmd = format!(
                "setprop debug.oculus.allRefreshRates 1 && setprop debug.oculus.refreshRate {hz} && setprop debug.oculus.forceDisplayScaling {scaling}"
            );
            let (rc, out) = run_adb(&adb, &["shell", &cmd], Some(serial), 10)?;
            if rc != 0 {
                return Err(format!("Failed to apply Quest 3 ADB props on {serial}: {out}"));
            }
            let res_label = if scaling == 1 {
                "scaled 3104x1664"
            } else {
                "native 4128x2208"
            };
            Ok(format!(
                "Quest 3 [{serial}] props set: refreshRate={hz}, allRefreshRates=1, forceDisplayScaling={scaling} ({res_label})."
            ))
        }
        "monterey" => {
            let cmd = format!(
                "setprop debug.oculus.allRefreshRates 1 && setprop debug.oculus.refreshRate {hz}; \
                 setprop debug.sf.refresh_rate {hz} 2>/dev/null || true; \
                 settings put global peak_refresh_rate {hz} 2>/dev/null || true; \
                 settings put global min_refresh_rate {hz} 2>/dev/null || true; \
                 settings put system peak_refresh_rate {hz} 2>/dev/null || true; \
                 settings put system min_refresh_rate {hz} 2>/dev/null || true; \
                 APPLY='FB=/sys/class/graphics/fb0; \
                 if [ -w \"$FB/blank\" ] && [ -w \"$FB/dynamic_fps\" ]; then \
                   MAX=$(awk -F= \"/^max_fps=/{{print \\$2}}\" \"$FB/msm_fb_panel_info\" 2>/dev/null | tr -d \" \\r\\n\"); \
                   if [ -z \"$MAX\" ] || [ {hz} -le \"$MAX\" ]; then \
                     PREV=$(cat /dev/.q1_link_panel_calibrated 2>/dev/null | tr -d \" \\r\\n\"); \
                     CUR=$(cat \"$FB/dynamic_fps\" 2>/dev/null | tr -d \" \\r\\n\"); \
                     NEED=0; \
                     if [ \"$PREV\" != \"{hz}\" ]; then NEED=1; fi; \
                     if [ -n \"$CUR\" ] && [ \"$CUR\" != \"{hz}\" ]; then NEED=1; fi; \
                     if [ \"$NEED\" -eq 1 ]; then \
                       WA=0; grep -q alive \"$FB/msm_fb_panel_status\" 2>/dev/null && WA=1; \
                       if [ \"$WA\" -eq 0 ]; then echo 0 > \"$FB/blank\" 2>/dev/null || true; sleep 0.25; fi; \
                       echo {hz} > \"$FB/dynamic_fps\" 2>/dev/null || true; \
                       echo 4 > \"$FB/blank\" 2>/dev/null || true; sleep 0.45; \
                       echo {hz} > \"$FB/dynamic_fps\" 2>/dev/null || true; \
                       echo 0 > \"$FB/blank\" 2>/dev/null || true; sleep 0.35; \
                       echo {hz} > \"$FB/dynamic_fps\" 2>/dev/null || true; \
                       if [ \"$WA\" -eq 0 ]; then sleep 0.2; echo 4 > \"$FB/blank\" 2>/dev/null || true; fi; \
                       echo {hz} > /dev/.q1_link_panel_calibrated; \
                       echo CALIBRATED:{hz}; \
                     fi; \
                   fi; \
                 fi'; \
                 if [ \"$(id -u)\" = \"0\" ]; then sh -c \"$APPLY\"; \
                 elif command -v su >/dev/null 2>&1; then su -c \"$APPLY\" 2>/dev/null || true; fi"
            );
            let (rc, out) = run_adb(&adb, &["shell", &cmd], Some(serial), 12)?;
            if rc != 0 {
                return Err(format!("Failed to apply Quest 1 ADB props on {serial}: {out}"));
            }
            let cal_note = if out.contains("CALIBRATED:") {
                " (dual-DSI panel re-synced via blank 4->0)"
            } else {
                ""
            };
            Ok(format!(
                "Quest 1 [{serial}] props set: refreshRate={hz}, allRefreshRates=1{cal_note}."
            ))
        }
        "seacliff" => {
            let cmd = format!(
                "setprop debug.oculus.allRefreshRates 1 && setprop debug.oculus.refreshRate {hz}; \
                 setprop debug.sf.refresh_rate {hz} 2>/dev/null || true; \
                 settings put global peak_refresh_rate {hz} 2>/dev/null || true; \
                 settings put global min_refresh_rate {hz} 2>/dev/null || true; \
                 settings put system peak_refresh_rate {hz} 2>/dev/null || true; \
                 settings put system min_refresh_rate {hz} 2>/dev/null || true"
            );
            let (rc, out) = run_adb(&adb, &["shell", &cmd], Some(serial), 10)?;
            if rc != 0 {
                return Err(format!("Failed to apply Quest Pro ADB props on {serial}: {out}"));
            }
            Ok(format!(
                "Quest Pro [{serial}] props set: refreshRate={hz}, allRefreshRates=1."
            ))
        }
        other => Err(format!(
            "Connected device is {} ({other}). Supported headsets: Quest 1, Quest Pro, Quest 3.",
            info.device_name.as_deref().unwrap_or("unknown")
        )),
    }
}

pub fn clear_q3_refresh_props(adb_override: Option<&str>) -> Option<String> {
    let info = detect_adb_headset(adb_override);
    if !info.connected || info.device_code.as_deref() != Some("eureka") {
        return None;
    }
    let adb = PathBuf::from(info.adb_path.as_deref()?);
    let serial = info.serial.as_deref()?;
    let (rc, _) = run_adb(
        &adb,
        &[
            "shell",
            "setprop debug.oculus.forceDisplayScaling 0 && setprop debug.oculus.refreshRate \"\"",
        ],
        Some(serial),
        10,
    )
    .ok()?;
    if rc == 0 {
        Some(format!(
            "Reset Quest 3 [{serial}] debug.oculus.refreshRate and forceDisplayScaling=0."
        ))
    } else {
        None
    }
}

pub fn remove_headset_timing_module_if_connected(
    adb_override: Option<&str>,
    target: Option<TargetMode>,
) -> Option<String> {
    let info = detect_adb_headset(adb_override);
    if !info.connected || !info.supported || !info.root_available {
        return None;
    }
    let dev_code = info.device_code.as_deref()?;
    if let Some(t) = target {
        if TargetMode::from_device_code(dev_code) != Some(t) {
            return None;
        }
    }
    let adb = PathBuf::from(info.adb_path.as_deref()?);
    let serial = info.serial.as_deref()?;
    let (mod_id, mod_path) = match dev_code {
        "monterey" => ("q1_link_104hz", "/data/adb/modules/q1_link_104hz"),
        "seacliff" => ("qpro_link_oc", "/data/adb/modules/qpro_link_oc"),
        _ => return None,
    };
    let rm_script = format!(
        "if [ -d {mod_path} ] || [ -d /data/adb/modules_update/{mod_id} ]; then rm -rf {mod_path} /data/adb/modules_update/{mod_id} && echo REMOVED; fi"
    );
    if let Ok((0, out)) = run_root_shell(&adb, serial, info.root_method, &rm_script, 12) {
        if out.contains("REMOVED") {
            return Some(format!(
                "Removed Magisk timing module ({mod_id}) from {} [{serial}].",
                info.device_name.as_deref().unwrap_or("headset")
            ));
        }
    }
    None
}

pub fn deploy_q1_timing_module(adb_override: Option<&str>) -> Result<TimingDeployResult, String> {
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
        let install_script = build_magisk_install_script(dest);
        let mut res = run_root_shell(&adb, serial, info.root_method, &install_script, 25);
        logger::log_event(
            "ADB",
            &format!(
                "q1_link_104hz install via {:?} ({serial}): {res:?}",
                info.root_method
            ),
        );
        if info.root_method == RootMethod::AdbRoot
            && !matches!(&res, Ok((0, _)))
        {
            let fallback = run_root_shell(&adb, serial, RootMethod::Su, &install_script, 15);
            logger::log_event(
                "ADB",
                &format!("q1_link_104hz install fallback via Su ({serial}): {fallback:?}"),
            );
            if matches!(&fallback, Ok((0, _))) {
                res = fallback;
            }
        }
        match res {
            Ok((0, _)) => {
                return Ok(TimingDeployResult {
                    installed_automatically: true,
                    message: format!(
                        "Installed q1_link_104hz Magisk module on Meta Quest 1 [{serial}]. Reboot the headset to activate 90/104 Hz timings."
                    ),
                });
            }
            Ok((_, iout)) => {
                return Ok(TimingDeployResult {
                    installed_automatically: false,
                    message: format!(
                        "ACTION REQUIRED ON HEADSET: Copied q1_link_104hz.zip to {dest} on Meta Quest 1 [{serial}], but automatic Magisk install failed ({iout}). Open Magisk -> Modules -> Install from storage -> select q1_link_104hz.zip -> Reboot. Selecting 90/104 Hz without it active will crash OVRServer and bootloop Meta Horizon Link."
                    ),
                });
            }
            Err(err) => {
                return Ok(TimingDeployResult {
                    installed_automatically: false,
                    message: format!(
                        "ACTION REQUIRED ON HEADSET: Copied q1_link_104hz.zip to {dest} on Meta Quest 1 [{serial}], but automatic Magisk install failed ({err}). Open Magisk -> Modules -> Install from storage -> select q1_link_104hz.zip -> Reboot. Selecting 90/104 Hz without it active will crash OVRServer and bootloop Meta Horizon Link."
                    ),
                });
            }
        }
    }

    Ok(TimingDeployResult {
        installed_automatically: false,
        message: format!(
            "ACTION REQUIRED ON HEADSET: Copied q1_link_104hz.zip to {dest} on Meta Quest 1 [{serial}], but neither adb root nor su was available to install it automatically. Open Magisk -> Modules -> Install from storage -> select q1_link_104hz.zip -> Reboot. Selecting 90/104 Hz without it active will crash OVRServer and bootloop Meta Horizon Link."
        ),
    })
}

pub fn deploy_qpro_timing_module(adb_override: Option<&str>) -> Result<TimingDeployResult, String> {
    let info = detect_adb_headset(adb_override);
    if !info.connected {
        return Err(info.error.unwrap_or_else(|| "No headset connected over ADB.".to_string()));
    }
    if info.device_code.as_deref() != Some("seacliff") {
        return Err(format!(
            "Connected device is {} ({}). The qpro_link_oc timing module is only for Meta Quest Pro (seacliff).",
            info.device_name.as_deref().unwrap_or("unknown"),
            info.device_code.as_deref().unwrap_or("unknown")
        ));
    }
    if !info.root_available {
        return Err("Root access (adb root or su) is required on Meta Quest Pro to read xrs-hmdconfig.capnp.bin and install the Magisk timing module.".to_string());
    }

    let adb = PathBuf::from(info.adb_path.as_deref().unwrap_or("adb.exe"));
    let serial = info.serial.as_deref().unwrap_or("");
    let tok = random_hex_token(6);
    let device_tmp = format!("/sdcard/Download/.unlinked_qpro_xrs_{tok}.bin");
    let local_orig = env::temp_dir().join(format!("unlinked_qpro_orig_{tok}.bin"));
    let local_zip = env::temp_dir().join(format!("unlinked_qpro_link_oc_{tok}.zip"));

    let cp_cmd = format!(
        "cp /system/etc/xrs-hmdconfig.capnp.bin {device_tmp} && chmod 0644 {device_tmp}"
    );
    let (cp_rc, cp_out) = run_root_shell(&adb, serial, info.root_method, &cp_cmd, 15)?;
    if cp_rc != 0 {
        let _ = run_adb(&adb, &["shell", &format!("rm -f {device_tmp}")], Some(serial), 8);
        return Err(format!(
            "Failed to copy headset xrs-hmdconfig.capnp.bin via {:?}: {cp_out}",
            info.root_method
        ));
    }

    let pull_res = run_adb(
        &adb,
        &["pull", &device_tmp, &local_orig.to_string_lossy()],
        Some(serial),
        15,
    );
    let _ = run_adb(&adb, &["shell", &format!("rm -f {device_tmp}")], Some(serial), 8);

    let (pull_rc, pull_out) = pull_res?;
    if pull_rc != 0 {
        let _ = fs::remove_file(&local_orig);
        return Err(format!("ADB pull of xrs-hmdconfig.capnp.bin failed: {pull_out}"));
    }

    let orig_bytes = fs::read(&local_orig)
        .map_err(|e| format!("Failed to read pulled xrs-hmdconfig.capnp.bin: {e}"))?;
    let _ = fs::remove_file(&local_orig);

    let extended = extend_xrs_hmdconfig(
        &orig_bytes,
        &[72, 80, 90, 100, 110, 120, 144, 165, 180],
    )?;

    let zip_bytes = build_magisk_module_zip(
        "qpro_link_oc",
        "Quest Pro Meta Link OC HMD Config",
        "v1.0",
        "Extends /system/etc/xrs-hmdconfig.capnp.bin on Quest Pro (seacliff) to advertise 72..180 Hz timings to Meta Horizon Link.",
        "seacliff",
        &extended,
    );

    fs::write(&local_zip, &zip_bytes)
        .map_err(|e| format!("Failed to write temporary Magisk module zip: {e}"))?;

    let dest = "/sdcard/Download/qpro_link_oc.zip";
    let push_res = run_adb(
        &adb,
        &["push", &local_zip.to_string_lossy(), dest],
        Some(serial),
        25,
    );
    let _ = fs::remove_file(&local_zip);

    let (push_rc, push_out) = push_res?;
    if push_rc != 0 {
        return Err(format!("ADB push of qpro_link_oc.zip failed: {push_out}"));
    }

    let install_script = build_magisk_install_script(dest);
    let mut res = run_root_shell(&adb, serial, info.root_method, &install_script, 25);
    logger::log_event(
        "ADB",
        &format!(
            "qpro_link_oc install via {:?} ({serial}): {res:?}",
            info.root_method
        ),
    );
    if info.root_method == RootMethod::AdbRoot && !matches!(&res, Ok((0, _))) {
        let fallback = run_root_shell(&adb, serial, RootMethod::Su, &install_script, 15);
        logger::log_event(
            "ADB",
            &format!("qpro_link_oc install fallback via Su ({serial}): {fallback:?}"),
        );
        if matches!(&fallback, Ok((0, _))) {
            res = fallback;
        }
    }
    match res {
        Ok((0, _)) => Ok(TimingDeployResult {
            installed_automatically: true,
            message: format!(
                "Generated and installed qpro_link_oc Magisk module on Meta Quest Pro [{serial}]. Reboot the headset to activate 100-180 Hz Link timings."
            ),
        }),
        Ok((_, iout)) => Ok(TimingDeployResult {
            installed_automatically: false,
            message: format!(
                "ACTION REQUIRED ON HEADSET: Generated and copied qpro_link_oc.zip to {dest} on Meta Quest Pro [{serial}], but automatic Magisk install failed ({iout}). Open Magisk -> Modules -> Install from storage -> select qpro_link_oc.zip -> Reboot before selecting >90 Hz."
            ),
        }),
        Err(err) => Ok(TimingDeployResult {
            installed_automatically: false,
            message: format!(
                "ACTION REQUIRED ON HEADSET: Generated and copied qpro_link_oc.zip to {dest} on Meta Quest Pro [{serial}], but automatic Magisk install failed ({err}). Open Magisk -> Modules -> Install from storage -> select qpro_link_oc.zip -> Reboot before selecting >90 Hz."
            ),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_panel_and_display_fps() {
        assert_eq!(
            parse_max_fps_from_panel_and_display("xres=1440 max_fps=120 min_fps=60", "", ""),
            Some(120)
        );
        assert_eq!(
            parse_max_fps_from_panel_and_display("", "PhysicalDisplayInfo{1440 x 1600, 72.00001 fps, density 2.0}", ""),
            Some(72)
        );
        assert_eq!(
            parse_max_fps_from_panel_and_display("", "PhysicalDisplayInfo{1440 x 1600, 120.00001 fps, density 2.0}", ""),
            Some(120)
        );
        assert_eq!(
            parse_max_fps_from_panel_and_display("", "DisplayModeRecord{mMode={id=1, width=2880, height=1600, fps=120.00001}}", ""),
            Some(120)
        );
    }

    #[test]
    fn selects_quest_over_other_adb_devices_and_reports_offline() {
        let multi = "List of devices attached\n\
            PHONE123 device product:pixel model:Pixel device:sailfish transport_id:1\n\
            1PASH9BGQ59212 device product:vr_monterey model:Quest device:monterey transport_id:2\n";
        assert_eq!(parse_adb_devices_output(multi).unwrap(), "1PASH9BGQ59212");

        let q3_multi = "List of devices attached\n\
            PHONE123 device product:pixel model:Pixel device:sailfish transport_id:1\n\
            2G0YC1ZF912345 device product:eureka model:Quest_3 device:eureka transport_id:3\n";
        assert_eq!(parse_adb_devices_output(q3_multi).unwrap(), "2G0YC1ZF912345");

        let unauth = "List of devices attached\n1PASH9BGQ59212 unauthorized transport_id:2\n";
        let err = parse_adb_devices_output(unauth).unwrap_err();
        assert_eq!(err.0.as_deref(), Some("1PASH9BGQ59212"));
        assert!(err.1.to_ascii_lowercase().contains("not authorized"));

        let offline = "List of devices attached\n1PASH9BGQ59212 offline transport_id:2\n";
        let err = parse_adb_devices_output(offline).unwrap_err();
        assert_eq!(err.0.as_deref(), Some("1PASH9BGQ59212"));
        assert!(err.1.to_ascii_lowercase().contains("offline"));

        let empty = "List of devices attached\n\n";
        let err = parse_adb_devices_output(empty).unwrap_err();
        assert_eq!(err.0, None);
        assert_eq!(err.1, "No headset connected over ADB.");
    }

    #[test]
    fn parses_drm_modes_max_fps() {
        assert_eq!(
            parse_max_fps_from_drm_modes("1800x1920x90x0 1800x1920x80x0 1800x1920x72x0"),
            Some(90)
        );
        assert_eq!(
            parse_max_fps_from_drm_modes("1800x1920x180x0 1800x1920x165x0 1800x1920x120x0 1800x1920x90x0"),
            Some(180)
        );
        assert_eq!(
            parse_max_fps_from_drm_modes("1800x1920@120"),
            Some(120)
        );
    }

    #[test]
    fn classifies_q1_timing_state_with_and_without_root() {
        assert_eq!(classify_q1_timing_state(Some(560), ""), (Some(false), false));
        assert_eq!(classify_q1_timing_state(Some(560), "NO"), (Some(false), false));
        assert_eq!(classify_q1_timing_state(Some(560), "PENDING"), (Some(false), true));
        assert_eq!(classify_q1_timing_state(Some(560), "YES"), (Some(false), true));
        assert_eq!(classify_q1_timing_state(Some(712), ""), (Some(true), false));
        assert_eq!(classify_q1_timing_state(Some(712), "YES"), (Some(true), false));
        assert_eq!(classify_q1_timing_state(Some(712), "PENDING"), (Some(true), false));
        assert_eq!(classify_q1_timing_state(Some(712), "NO"), (Some(false), false));
        assert_eq!(classify_q1_timing_state(None, "YES"), (Some(true), false));
        assert_eq!(classify_q1_timing_state(None, "PENDING"), (Some(false), true));
        assert_eq!(classify_q1_timing_state(None, "NO"), (Some(false), false));
        assert_eq!(classify_q1_timing_state(None, ""), (None, false));
    }

    #[test]
    fn parses_adb_root_outcomes() {
        assert_eq!(
            parse_adb_root_response(0, "adbd is already running as root"),
            AdbRootOutcome::AlreadyRoot
        );
        assert_eq!(
            parse_adb_root_response(0, "restarting adbd as root"),
            AdbRootOutcome::RestartingAsRoot
        );
        assert_eq!(
            parse_adb_root_response(0, "adbd cannot run as root in production builds"),
            AdbRootOutcome::Denied
        );
        assert_eq!(
            parse_adb_root_response(1, "adb root is disabled"),
            AdbRootOutcome::Denied
        );
    }

    #[test]
    fn wraps_su_command_and_builds_magisk_install_script() {
        assert_eq!(
            wrap_su_command("echo 'hi' && id"),
            "su -c 'echo '\\''hi'\\'' && id'"
        );
        let script = build_magisk_install_script("/sdcard/Download/q1_link_104hz.zip");
        assert!(script.contains("/sbin/magisk"));
        assert!(script.contains("/debug_ramdisk/magisk"));
        assert!(script.contains("/data/adb/magisk/magisk "));
        assert!(script.contains("/data/adb/magisk/magisk64"));
        assert!(script.contains("--install-module /sdcard/Download/q1_link_104hz.zip"));
    }

    #[test]
    fn reboot_headset_reports_missing_adb() {
        let err = reboot_headset_adb(Some(r"Z:\nonexistent_adb\adb.exe"), Some("SER123"))
            .expect_err("missing adb.exe should fail");
        assert!(err.contains("adb.exe not found"), "{err}");
    }

    #[test]
    fn managed_adb_path_and_explicit_guard() {
        let mp = managed_adb_path();
        assert_eq!(mp.file_name().and_then(|s| s.to_str()), Some("adb.exe"));
        assert!(mp
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            == Some("platform-tools"));
        assert_eq!(REQUIRED_ADB_FILES, &["adb.exe", "AdbWinApi.dll", "AdbWinUsbApi.dll"]);

        let err = ensure_adb_available(Some(r"Z:\nonexistent_adb\adb.exe"))
            .expect_err("explicit missing adb path must not trigger network download");
        assert!(err.contains("explicit path"), "{err}");
    }

    #[test]
    fn classifies_q1_boot_image_kind() {
        assert_eq!(Quest1BootKind::from_panel_max_fps(None), Quest1BootKind::Unknown);
        assert_eq!(Quest1BootKind::from_panel_max_fps(Some(60)), Quest1BootKind::Stock);
        assert_eq!(Quest1BootKind::from_panel_max_fps(Some(72)), Quest1BootKind::Stock);
        assert_eq!(Quest1BootKind::from_panel_max_fps(Some(90)), Quest1BootKind::Hz90);
        assert_eq!(Quest1BootKind::from_panel_max_fps(Some(104)), Quest1BootKind::Hz104);
        assert_eq!(Quest1BootKind::from_panel_max_fps(Some(120)), Quest1BootKind::Hz104);
    }

    #[test]
    fn embedded_q1_module_contains_service_sh() {
        let zip_str = String::from_utf8_lossy(Q1_MODULE_ZIP);
        assert!(zip_str.contains("service.sh"));
        assert!(zip_str.contains("module.prop"));
        assert!(zip_str.contains("customize.sh"));
        assert!(zip_str.contains("system/etc/xrs-hmdconfig.capnp.bin"));
    }
}
