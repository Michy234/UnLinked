use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::mem;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::{
    InitializeSecurityDescriptor, SetSecurityDescriptorDacl, SECURITY_ATTRIBUTES,
    SECURITY_DESCRIPTOR,
};
use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, Process32FirstW, Process32NextW,
    MODULEENTRY32W, PROCESSENTRY32W, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, VirtualAllocEx,
    VirtualFreeEx, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MEM_COMMIT,
    MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateRemoteThread, GetProcessTimes, IsWow64Process, OpenEventW, OpenProcess,
    ResetEvent, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, PROCESS_CREATE_THREAD,
    PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_OPERATION,
    PROCESS_VM_READ, PROCESS_VM_WRITE,
};

extern "system" {
    fn GetTickCount64() -> u64;
}

use crate::logger;
use crate::win32::{read_hkcu_remote_headset, to_wide_null};

pub const EMBEDDED_PRED_HOOK_DLL: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/LinkPredHook.dll"));

pub const PRED_HOOK_DLL_NAME: &str = "LinkPredHook.dll";
pub const PRED_SHUTDOWN_EVENT: &str = r"Local\LinkPredShutdownEvent_v1";
pub const PRED_SHARED_STATE_NAME: &str = r"Local\LinkPredSharedState_v1";
const SHARED_MAGIC: u32 = 0x4C50_5244; // 'LPRD'
const SHARED_VERSION: u32 = 2;
const MAX_TELEMETRY_SLOTS: usize = 32;

pub const MIN_OFFSET_MS: f64 = -25.0;
pub const MAX_OFFSET_MS: f64 = 50.0;
pub const MIN_FINE_TUNE_MS: f64 = -10.0;
pub const MAX_FINE_TUNE_MS: f64 = 10.0;
const ERROR_ALREADY_EXISTS: u32 = 183;
const ERROR_ACCESS_DENIED: u32 = 5;

// Empirically calibrated Link Home anchors (OculusDash.exe) used as defaults until user re-calibrates.
const DEFAULT_LEAD_90_MS: f64 = 50.33;
const DEFAULT_LEAD_120_MS: f64 = 47.74;
// Slope of Meta's lead time vs. frame period between 90 Hz and 120 Hz:
// (50.33 - 47.74) / (1000/90 - 1000/120) ≈ 0.9324
const LEAD_PERIOD_SLOPE: f64 =
    (DEFAULT_LEAD_90_MS - DEFAULT_LEAD_120_MS) / ((1000.0 / 90.0) - (1000.0 / 120.0));

#[repr(C)]
pub struct TelemetrySlot {
    pub pid: AtomicU32,
    pub seq: AtomicU32,
    pub last_update_ms: AtomicU64,
    pub avg_lead_us: AtomicI64,
    pub rolling_lead_us: AtomicI64,
    pub window_samples: AtomicU64,
    pub tracking_calls: AtomicU64,
    pub device_pose_calls: AtomicU64,
    pub xr_locate_calls: AtomicU64,
    pub xr_locate_total: AtomicU64,
    pub active_offset_us: AtomicI64,
    pub hooks_active: AtomicU32,
    pub ovr_hooked: AtomicU32,
    pub xr_hooked: AtomicU32,
    pub xr_action_spaces: AtomicU32,
    pub process_name: [u8; 64],
}

#[repr(C)]
pub struct SharedTelemetryState {
    pub magic: u32,
    pub version: u32,
    pub slots: [TelemetrySlot; MAX_TELEMETRY_SLOTS],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PredPreset {
    Off,
    #[serde(rename = "72")]
    Match72,
    #[serde(rename = "90")]
    Match90,
    #[serde(rename = "120")]
    Match120,
    #[serde(rename = "144")]
    Match144,
    Custom,
}

impl PredPreset {
    pub fn target_hz(self) -> Option<u32> {
        match self {
            PredPreset::Match72 => Some(72),
            PredPreset::Match90 => Some(90),
            PredPreset::Match120 => Some(120),
            PredPreset::Match144 => Some(144),
            PredPreset::Off | PredPreset::Custom => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PredPreset::Off => "native/default",
            PredPreset::Match72 => "72 Hz",
            PredPreset::Match90 => "90 Hz",
            PredPreset::Match120 => "120 Hz",
            PredPreset::Match144 => "144 Hz",
            PredPreset::Custom => "Custom",
        }
    }

    pub fn from_cli(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().trim_end_matches("hz").trim() {
            "native/default" | "native" | "default" | "off" | "none" | "disable" | "disabled" => {
                Some(PredPreset::Off)
            }
            "72" => Some(PredPreset::Match72),
            "90" => Some(PredPreset::Match90),
            "120" => Some(PredPreset::Match120),
            "144" => Some(PredPreset::Match144),
            "custom" => Some(PredPreset::Custom),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PredConfig {
    pub preset: PredPreset,
    pub fine_tune_ms: f64,
    pub custom_offset_ms: f64,
    pub auto_detect_libovr: bool,
    pub target_processes: Vec<String>,
    pub log_telemetry: bool,
    #[serde(default)]
    pub calibrated_leads_ms: BTreeMap<u32, f64>,
    #[serde(default)]
    pub asw_enabled: Option<bool>,
}

impl Default for PredConfig {
    fn default() -> Self {
        let mut calibrated_leads_ms = BTreeMap::new();
        calibrated_leads_ms.insert(90, DEFAULT_LEAD_90_MS);
        calibrated_leads_ms.insert(120, DEFAULT_LEAD_120_MS);
        Self {
            preset: PredPreset::Off,
            fine_tune_ms: 0.0,
            custom_offset_ms: 0.0,
            auto_detect_libovr: true,
            target_processes: vec![
                "OculusDash.exe".to_string(),
                "vrserver.exe".to_string(),
            ],
            log_telemetry: true,
            calibrated_leads_ms,
            asw_enabled: Some(false),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct EffectivePred {
    pub enabled: bool,
    pub offset_ms: f64,
    pub active_hz: u32,
    pub calibrated_pair: bool,
    pub summary: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ClientTelemetry {
    pub pid: u32,
    pub process_name: String,
    pub hooks_active: bool,
    pub ovr_hooked: bool,
    pub xr_hooked: bool,
    pub offset_ms: f64,
    pub avg_lead_ms: f64,
    pub rolling_lead_ms: f64,
    pub window_samples: u64,
    pub tracking_calls: u64,
    pub device_pose_calls: u64,
    pub xr_action_spaces: u32,
    pub xr_locate_total: u64,
    pub xr_locate_calls: u64,
}

pub fn clamp_offset_ms(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    v.clamp(MIN_OFFSET_MS, MAX_OFFSET_MS)
}

pub fn clamp_fine_tune_ms(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    v.clamp(MIN_FINE_TUNE_MS, MAX_FINE_TUNE_MS)
}

pub fn pred_data_dir() -> PathBuf {
    let base = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            env::var_os("USERPROFILE")
                .map(|u| PathBuf::from(u).join("AppData").join("Local"))
                .unwrap_or_else(|| PathBuf::from("."))
        });
    let dir = base.join("LinkPred");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn pred_hook_dll_path() -> PathBuf {
    pred_data_dir().join(PRED_HOOK_DLL_NAME)
}

pub fn pred_ini_path() -> PathBuf {
    pred_data_dir().join("config.ini")
}

pub fn pred_state_path() -> PathBuf {
    pred_data_dir().join("pred_state.json")
}

pub fn active_link_hz() -> u32 {
    if let Some(hz) = read_hkcu_remote_headset().refresh_rate {
        if (60..=240).contains(&hz) {
            return hz;
        }
    }
    // Check UnLinked UI config activeHz fallback
    let ui_cfg = crate::asar::read_ui_hook_config();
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

pub fn compute_effective_pred(cfg: &PredConfig, active_hz: u32) -> EffectivePred {
    let hz = active_hz.clamp(60, 240);
    match cfg.preset {
        PredPreset::Off => EffectivePred {
            enabled: false,
            offset_ms: 0.0,
            active_hz: hz,
            calibrated_pair: false,
            summary: format!("Using Meta Link's built-in prediction ({hz} Hz)"),
        },
        PredPreset::Custom => {
            let off = clamp_offset_ms(cfg.custom_offset_ms);
            EffectivePred {
                enabled: true,
                offset_ms: (off * 100.0).round() / 100.0,
                active_hz: hz,
                calibrated_pair: false,
                summary: format!("Custom {off:+.2} ms @ {hz} Hz"),
            }
        }
        preset => {
            let target_hz = preset.target_hz().unwrap_or(90);
            let period_target = 1000.0 / (target_hz as f64);
            let period_active = 1000.0 / (hz as f64);
            let period_diff = period_target - period_active;

            let (base_offset, exact) = match (
                cfg.calibrated_leads_ms.get(&target_hz),
                cfg.calibrated_leads_ms.get(&hz),
            ) {
                (Some(&lead_t), Some(&lead_a)) => {
                    ((lead_t + period_target) - (lead_a + period_active), true)
                }
                _ => {
                    // Use empirically calibrated lead-vs-period slope when one endpoint isn't measured yet.
                    (period_diff * (1.0 + LEAD_PERIOD_SLOPE), false)
                }
            };

            let raw = clamp_offset_ms(base_offset + clamp_fine_tune_ms(cfg.fine_tune_ms));
            let rounded = (raw * 100.0).round() / 100.0;
            let tag = if exact { "calibrated" } else { "estimated" };
            let summary = format!(
                "{} feel on {hz} Hz ({rounded:+.2} ms, {tag})",
                preset.label()
            );
            EffectivePred {
                enabled: true,
                offset_ms: rounded,
                active_hz: hz,
                calibrated_pair: exact,
                summary,
            }
        }
    }
}

pub fn load_pred_config() -> PredConfig {
    let p = pred_state_path();
    let Ok(raw) = fs::read_to_string(&p) else {
        return PredConfig::default();
    };
    let mut cfg: PredConfig = serde_json::from_str(&raw).unwrap_or_default();
    cfg.fine_tune_ms = clamp_fine_tune_ms(cfg.fine_tune_ms);
    cfg.custom_offset_ms = clamp_offset_ms(cfg.custom_offset_ms);
    if !cfg.calibrated_leads_ms.contains_key(&90) {
        cfg.calibrated_leads_ms.insert(90, DEFAULT_LEAD_90_MS);
    }
    if !cfg.calibrated_leads_ms.contains_key(&120) {
        cfg.calibrated_leads_ms.insert(120, DEFAULT_LEAD_120_MS);
    }
    if !cfg
        .target_processes
        .iter()
        .any(|s| s.eq_ignore_ascii_case("OculusDash.exe"))
    {
        cfg.target_processes.insert(0, "OculusDash.exe".to_string());
    }
    cfg
}

pub fn save_pred_config(cfg: &PredConfig) -> Result<(), String> {
    let p = pred_state_path();
    let body = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("Failed to serialize prediction config: {e}"))?;
    fs::write(&p, body).map_err(|e| format!("Failed to write {}: {e}", p.display()))
}

pub fn extract_pred_hook_dll() -> Result<PathBuf, String> {
    let dst = pred_hook_dll_path();
    let prev = pred_data_dir().join("LinkPredHook.prev.dll");

    if let Ok(existing) = fs::read(&dst) {
        if existing == EMBEDDED_PRED_HOOK_DLL {
            return Ok(dst);
        }
    }

    if fs::write(&dst, EMBEDDED_PRED_HOOK_DLL).is_err() {
        let _ = fs::remove_file(&prev);
        if dst.is_file() {
            fs::rename(&dst, &prev).map_err(|e| {
                format!(
                    "LinkPredHook.dll is locked by a running VR app ({e}). Close Link/games or restart once to update it."
                )
            })?;
        }
        fs::write(&dst, EMBEDDED_PRED_HOOK_DLL)
            .map_err(|e| format!("Failed to write {}: {e}", dst.display()))?;
    }
    Ok(dst)
}

pub fn write_pred_ini(cfg: &PredConfig, eff: &EffectivePred) -> Result<PathBuf, String> {
    let ini_path = pred_ini_path();
    let targets = cfg.target_processes.join(",");
    let content = format!(
        "[LinkPred]\nenabled = {}\noffset_ms = {:.2}\nauto_detect_libovr = {}\ntarget_processes = {}\nlog_telemetry = {}\n",
        if eff.enabled { "true" } else { "false" },
        eff.offset_ms,
        if cfg.auto_detect_libovr { "true" } else { "false" },
        targets,
        if cfg.log_telemetry { "true" } else { "false" },
    );
    fs::write(&ini_path, content)
        .map_err(|e| format!("Failed to write {}: {e}", ini_path.display()))?;
    Ok(ini_path)
}

pub fn sync_pred_config(cfg: &PredConfig, active_hz_override: Option<u32>) -> Result<EffectivePred, String> {
    let _ = extract_pred_hook_dll();
    let hz = active_hz_override.unwrap_or_else(active_link_hz);
    let eff = compute_effective_pred(cfg, hz);
    write_pred_ini(cfg, &eff)?;
    if eff.enabled {
        reset_shutdown_event();
    }
    Ok(eff)
}

pub fn sync_for_hz(hz_override: Option<u32>) -> Result<EffectivePred, String> {
    let cfg = load_pred_config();
    sync_pred_config(&cfg, hz_override)
}

pub fn save_and_sync_pred_config(
    cfg: &PredConfig,
    active_hz_override: Option<u32>,
) -> Result<EffectivePred, String> {
    save_pred_config(cfg)?;
    sync_pred_config(cfg, active_hz_override)
}

// --- Win32 Permissive Security + Named Event / Shared Memory ---

fn with_permissive_security<R>(f: impl FnOnce(*const SECURITY_ATTRIBUTES) -> R) -> R {
    unsafe {
        let mut sd: SECURITY_DESCRIPTOR = mem::zeroed();
        if InitializeSecurityDescriptor(&mut sd as *mut _ as *mut _, 1) != 0
            && SetSecurityDescriptorDacl(&mut sd as *mut _ as *mut _, 1, ptr::null(), 0) != 0
        {
            let sa = SECURITY_ATTRIBUTES {
                nLength: mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: &mut sd as *mut _ as *mut _,
                bInheritHandle: 0,
            };
            f(&sa)
        } else {
            f(ptr::null())
        }
    }
}

pub fn signal_shutdown_event() {
    let name = to_wide_null(PRED_SHUTDOWN_EVENT);
    unsafe {
        let h = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if !h.is_null() {
            let _ = SetEvent(h);
            CloseHandle(h);
        }
    }
}

pub fn reset_shutdown_event() {
    let name = to_wide_null(PRED_SHUTDOWN_EVENT);
    unsafe {
        let h = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if !h.is_null() {
            let _ = ResetEvent(h);
            CloseHandle(h);
        }
    }
}

pub fn create_ipc_handles() -> (HANDLE, HANDLE, *mut SharedTelemetryState) {
    let ev_name = to_wide_null(PRED_SHUTDOWN_EVENT);
    let map_name = to_wide_null(PRED_SHARED_STATE_NAME);
    with_permissive_security(|sa_ptr| unsafe {
        let h_ev = CreateEventW(sa_ptr, 1, 0, ev_name.as_ptr());
        if h_ev.is_null() {
            logger::log_event(
                "PRED",
                &format!("CreateEventW({PRED_SHUTDOWN_EVENT}) failed err={}", GetLastError()),
            );
        } else {
            let _ = ResetEvent(h_ev);
        }
        let h_map = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            sa_ptr,
            PAGE_READWRITE,
            0,
            mem::size_of::<SharedTelemetryState>() as u32,
            map_name.as_ptr(),
        );
        let existed = GetLastError() == ERROR_ALREADY_EXISTS;
        if h_map.is_null() {
            logger::log_event(
                "PRED",
                &format!(
                    "CreateFileMappingW({PRED_SHARED_STATE_NAME}) failed err={}",
                    GetLastError()
                ),
            );
        }
        let ptr = if !h_map.is_null() {
            let view = MapViewOfFile(
                h_map,
                FILE_MAP_READ | FILE_MAP_WRITE,
                0,
                0,
                mem::size_of::<SharedTelemetryState>(),
            )
            .Value as *mut SharedTelemetryState;
            if !view.is_null()
                && (!existed
                    || (*view).magic != SHARED_MAGIC
                    || (*view).version != SHARED_VERSION)
            {
                (*view).magic = SHARED_MAGIC;
                (*view).version = SHARED_VERSION;
            }
            view
        } else {
            ptr::null_mut()
        };
        (h_ev, h_map, ptr)
    })
}

pub fn read_live_telemetry() -> Vec<ClientTelemetry> {
    let mut out = Vec::new();
    let map_name = to_wide_null(PRED_SHARED_STATE_NAME);
    unsafe {
        let h_map = OpenFileMappingW(FILE_MAP_READ, 0, map_name.as_ptr());
        if h_map.is_null() {
            return out;
        }
        let view = MapViewOfFile(
            h_map,
            FILE_MAP_READ,
            0,
            0,
            mem::size_of::<SharedTelemetryState>(),
        )
        .Value as *const SharedTelemetryState;
        if view.is_null() {
            CloseHandle(h_map);
            return out;
        }
        let state = &*view;
        if state.magic == SHARED_MAGIC && state.version == SHARED_VERSION {
            let now_ms = GetTickCount64();
            for slot in &state.slots {
                let pid = slot.pid.load(Ordering::Acquire);
                if pid == 0 {
                    continue;
                }
                let last_ms = slot.last_update_ms.load(Ordering::Relaxed);
                if last_ms == 0 || now_ms < last_ms || now_ms.saturating_sub(last_ms) > 10_000 {
                    continue;
                }

                let mut avg_us = 0i64;
                let mut roll_us = 0i64;
                let mut samples = 0u64;
                let mut trk = 0u64;
                let mut dev = 0u64;
                let mut xr_loc = 0u64;
                let mut xr_all = 0u64;
                let mut off_us = 0i64;
                let mut active = 0u32;
                let mut ovr_h = 0u32;
                let mut xr_h = 0u32;
                let mut xr_sp = 0u32;

                for _ in 0..3 {
                    let s1 = slot.seq.load(Ordering::Acquire);
                    if (s1 & 1) != 0 {
                        continue;
                    }
                    avg_us = slot.avg_lead_us.load(Ordering::Relaxed);
                    roll_us = slot.rolling_lead_us.load(Ordering::Relaxed);
                    samples = slot.window_samples.load(Ordering::Relaxed);
                    trk = slot.tracking_calls.load(Ordering::Relaxed);
                    dev = slot.device_pose_calls.load(Ordering::Relaxed);
                    xr_loc = slot.xr_locate_calls.load(Ordering::Relaxed);
                    xr_all = slot.xr_locate_total.load(Ordering::Relaxed);
                    off_us = slot.active_offset_us.load(Ordering::Relaxed);
                    active = slot.hooks_active.load(Ordering::Relaxed);
                    ovr_h = slot.ovr_hooked.load(Ordering::Relaxed);
                    xr_h = slot.xr_hooked.load(Ordering::Relaxed);
                    xr_sp = slot.xr_action_spaces.load(Ordering::Relaxed);
                    let s2 = slot.seq.load(Ordering::Acquire);
                    if s1 == s2 {
                        break;
                    }
                }

                let name_end = slot
                    .process_name
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(slot.process_name.len());
                let name = String::from_utf8_lossy(&slot.process_name[..name_end]).to_string();

                out.push(ClientTelemetry {
                    pid,
                    process_name: if name.is_empty() {
                        "unknown".to_string()
                    } else {
                        name
                    },
                    hooks_active: active != 0,
                    ovr_hooked: ovr_h != 0,
                    xr_hooked: xr_h != 0,
                    offset_ms: (off_us as f64) / 1000.0,
                    avg_lead_ms: (avg_us as f64) / 1000.0,
                    rolling_lead_ms: (roll_us as f64) / 1000.0,
                    window_samples: samples,
                    tracking_calls: trk,
                    device_pose_calls: dev,
                    xr_action_spaces: xr_sp,
                    xr_locate_total: xr_all,
                    xr_locate_calls: xr_loc,
                });
            }
        }
        UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
            Value: view as *mut _,
        });
        CloseHandle(h_map);
    }
    out
}

pub fn unmap_shared_state(view: *mut SharedTelemetryState) {
    if !view.is_null() {
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: view as *mut _,
            });
        }
    }
}

pub fn calibrate_current_hz_from_telemetry() -> Result<(u32, f64, EffectivePred), String> {
    let hz = active_link_hz();
    let clients = read_live_telemetry();
    let dash = clients
        .iter()
        .find(|c| c.process_name.eq_ignore_ascii_case("OculusDash.exe") && c.rolling_lead_ms > 1.0 && c.rolling_lead_ms < 250.0)
        .or_else(|| {
            clients
                .iter()
                .find(|c| c.window_samples > 0 && c.rolling_lead_ms > 1.0 && c.rolling_lead_ms < 250.0)
        })
        .ok_or_else(|| {
            "No live OculusDash.exe lead-time sample found yet. Open Link Home with prediction attached, wait ~2s, then calibrate."
                .to_string()
        })?;

    let lead = (dash.rolling_lead_ms * 100.0).round() / 100.0;
    let mut cfg = load_pred_config();
    cfg.calibrated_leads_ms.insert(hz, lead);
    let eff = save_and_sync_pred_config(&cfg, Some(hz))?;
    Ok((hz, lead, eff))
}

// --- Process Enumeration & Safe 64-bit Client Injection ---

fn wide_buf_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..end])
        .to_string_lossy()
        .into_owned()
}

pub fn is_excluded_client(exe_name: &str) -> bool {
    matches!(
        exe_name.to_ascii_lowercase().as_str(),
        "ovrserver_x64.exe"
            | "oculusclient.exe"
            | "ovrservicelauncher.exe"
            | "ovrredir.exe"
            | "unlinkedplus.exe"
            | "unlinked.exe"
            | "linkpredhost.exe"
            | "system"
            | "idle"
    )
}

fn is_configured_target(exe_name: &str, cfg: &PredConfig) -> bool {
    if exe_name.eq_ignore_ascii_case("OculusDash.exe") {
        return true;
    }
    cfg.target_processes
        .iter()
        .any(|t| t.eq_ignore_ascii_case(exe_name))
}

fn is_process_64bit(h_proc: HANDLE) -> bool {
    unsafe {
        let mut is_wow64: i32 = 0;
        if IsWow64Process(h_proc, &mut is_wow64) == 0 {
            return false;
        }
        is_wow64 == 0
    }
}

fn get_process_creation_time(pid: u32) -> Option<(u32, u32)> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut create: FILETIME = mem::zeroed();
        let mut exit: FILETIME = mem::zeroed();
        let mut kernel: FILETIME = mem::zeroed();
        let mut user: FILETIME = mem::zeroed();
        let ok = GetProcessTimes(h, &mut create, &mut exit, &mut kernel, &mut user);
        CloseHandle(h);
        if ok != 0 {
            Some((create.dwLowDateTime, create.dwHighDateTime))
        } else {
            None
        }
    }
}

fn process_has_any_module(pid: u32, names: &[&str]) -> bool {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid);
        if snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: MODULEENTRY32W = mem::zeroed();
        entry.dwSize = mem::size_of::<MODULEENTRY32W>() as u32;
        let mut found = false;
        if Module32FirstW(snap, &mut entry) != 0 {
            loop {
                let mod_name = wide_buf_to_string(&entry.szModule);
                if names.iter().any(|n| mod_name.eq_ignore_ascii_case(n)) {
                    found = true;
                    break;
                }
                if Module32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}

enum ClientInjectOutcome {
    Injected,
    AlreadyLoaded,
    SkippedNot64,
    AccessDenied,
    Failed(String),
}

fn inject_pred_dll(pid: u32, dll_path: &Path) -> ClientInjectOutcome {
    if !dll_path.is_file() {
        return ClientInjectOutcome::Failed(format!("Missing {}", dll_path.display()));
    }
    let abs = fs::canonicalize(dll_path).unwrap_or_else(|_| dll_path.to_path_buf());
    let abs_str = abs.to_string_lossy();
    let clean = abs_str.strip_prefix(r"\\?\").unwrap_or(&abs_str);
    let dll_w = to_wide_null(clean);
    let bytes_len = dll_w.len() * 2;

    unsafe {
        let h_proc = OpenProcess(
            PROCESS_CREATE_THREAD
                | PROCESS_QUERY_INFORMATION
                | PROCESS_VM_OPERATION
                | PROCESS_VM_WRITE
                | PROCESS_VM_READ,
            0,
            pid,
        );
        if h_proc.is_null() {
            let err = GetLastError();
            return if err == ERROR_ACCESS_DENIED {
                ClientInjectOutcome::AccessDenied
            } else {
                ClientInjectOutcome::Failed(format!("OpenProcess({pid}) err={err}"))
            };
        }

        if !is_process_64bit(h_proc) {
            CloseHandle(h_proc);
            return ClientInjectOutcome::SkippedNot64;
        }

        if process_has_any_module(pid, &[PRED_HOOK_DLL_NAME]) {
            CloseHandle(h_proc);
            return ClientInjectOutcome::AlreadyLoaded;
        }

        let remote_buf = VirtualAllocEx(
            h_proc,
            ptr::null(),
            bytes_len,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        if remote_buf.is_null() {
            let err = GetLastError();
            CloseHandle(h_proc);
            return ClientInjectOutcome::Failed(format!("VirtualAllocEx err={err}"));
        }

        let mut written = 0usize;
        if WriteProcessMemory(h_proc, remote_buf, dll_w.as_ptr() as *const _, bytes_len, &mut written) == 0
            || written != bytes_len
        {
            let err = GetLastError();
            VirtualFreeEx(h_proc, remote_buf, 0, MEM_RELEASE);
            CloseHandle(h_proc);
            return ClientInjectOutcome::Failed(format!("WriteProcessMemory err={err}"));
        }

        let k32 = to_wide_null("kernel32.dll");
        let h_k32 = GetModuleHandleW(k32.as_ptr());
        let Some(load_lib) = GetProcAddress(h_k32, b"LoadLibraryW\0".as_ptr()) else {
            VirtualFreeEx(h_proc, remote_buf, 0, MEM_RELEASE);
            CloseHandle(h_proc);
            return ClientInjectOutcome::Failed("Failed to resolve LoadLibraryW".to_string());
        };
        let start: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32 =
            mem::transmute(load_lib);

        let th = CreateRemoteThread(h_proc, ptr::null(), 0, Some(start), remote_buf, 0, ptr::null_mut());
        if th.is_null() {
            let err = GetLastError();
            VirtualFreeEx(h_proc, remote_buf, 0, MEM_RELEASE);
            CloseHandle(h_proc);
            return ClientInjectOutcome::Failed(format!("CreateRemoteThread err={err}"));
        }

        let wait = WaitForSingleObject(th, 5000);
        CloseHandle(th);
        if wait != WAIT_OBJECT_0 {
            CloseHandle(h_proc);
            return ClientInjectOutcome::Failed(if wait == WAIT_TIMEOUT {
                "Remote LoadLibraryW timed out".to_string()
            } else {
                format!("WaitForSingleObject failed ({wait})")
            });
        }

        VirtualFreeEx(h_proc, remote_buf, 0, MEM_RELEASE);
        CloseHandle(h_proc);

        if process_has_any_module(pid, &[PRED_HOOK_DLL_NAME]) {
            ClientInjectOutcome::Injected
        } else {
            ClientInjectOutcome::Failed("DLL did not appear in target modules".to_string())
        }
    }
}

struct TrackedClient {
    creation_time: Option<(u32, u32)>,
    exe_name: String,
    done: bool,
    denied_logged: bool,
    last_attempt: Instant,
}

pub struct PredWatcher {
    dll_path: PathBuf,
    cfg: PredConfig,
    last_hz: u32,
    tracked: HashMap<u32, TrackedClient>,
    tick: u32,
    last_state_sync: Instant,
}

impl PredWatcher {
    pub fn new() -> Result<Self, String> {
        let dll_path = extract_pred_hook_dll()?;
        let cfg = load_pred_config();
        let hz = active_link_hz();
        let _ = sync_pred_config(&cfg, Some(hz));
        Ok(Self {
            dll_path,
            cfg,
            last_hz: hz,
            tracked: HashMap::new(),
            tick: 0,
            last_state_sync: Instant::now(),
        })
    }

    pub fn step(&mut self) {
        let do_slow = (self.tick % 10) == 0; // every ~500 ms at 50 ms cadence
        self.tick = self.tick.wrapping_add(1);

        if do_slow || self.last_state_sync.elapsed() >= Duration::from_millis(500) {
            self.last_state_sync = Instant::now();
            self.cfg = load_pred_config();
            let hz = active_link_hz();
            let eff = compute_effective_pred(&self.cfg, hz);
            if let Ok(()) = write_pred_ini(&self.cfg, &eff).map(|_| ()) {
                if hz != self.last_hz {
                    self.last_hz = hz;
                    logger::log_event(
                        "PRED",
                        &format!("RefreshRate changed to {hz} Hz -> {}", eff.summary),
                    );
                }
            }
            if eff.enabled {
                reset_shutdown_event();
            }
        }

        // Always inject into VR clients even on `native/default` (with enabled=false pass-through)
        // so OpenXR `xrCreateActionSpace` handles are tracked from launch and live telemetry /
        // instant preset switching work without restarting the game.
        let self_pid = std::process::id();
        let mut alive = HashSet::new();

        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return;
            }
            let mut pe: PROCESSENTRY32W = mem::zeroed();
            pe.dwSize = mem::size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap, &mut pe) != 0 {
                loop {
                    let pid = pe.th32ProcessID;
                    if pid != 0 && pid != self_pid {
                        if do_slow {
                            alive.insert(pid);
                        }
                        let exe_name = wide_buf_to_string(&pe.szExeFile);
                        if !is_excluded_client(&exe_name) {
                            let is_target = is_configured_target(&exe_name, &self.cfg);
                            if is_target || (do_slow && self.cfg.auto_detect_libovr) {
                                let ctime = get_process_creation_time(pid);
                                if let Some(prev) = self.tracked.get(&pid) {
                                    let same = prev.exe_name.eq_ignore_ascii_case(&exe_name)
                                        && (ctime.is_none() || prev.creation_time == ctime);
                                    if !same {
                                        self.tracked.remove(&pid);
                                    }
                                }
                                let skip = self.tracked.get(&pid).is_some_and(|t| {
                                    t.done || t.last_attempt.elapsed() < Duration::from_secs(5)
                                });
                                if !skip {
                                    let should_inject = if is_target {
                                        true
                                    } else {
                                        let h_ins = OpenProcess(
                                            PROCESS_QUERY_INFORMATION | PROCESS_VM_READ,
                                            0,
                                            pid,
                                        );
                                        if h_ins.is_null() {
                                            false
                                        } else {
                                            let ok = is_process_64bit(h_ins)
                                                && process_has_any_module(
                                                    pid,
                                                    &["LibOVRRT64_1.dll", "LibOVRRTImpl64_1.dll"],
                                                );
                                            CloseHandle(h_ins);
                                            ok
                                        }
                                    };
                                    if should_inject {
                                        let mut denied_logged = self
                                            .tracked
                                            .get(&pid)
                                            .is_some_and(|t| t.denied_logged);
                                        let done = match inject_pred_dll(pid, &self.dll_path) {
                                            ClientInjectOutcome::Injected => {
                                                logger::log_event(
                                                    "PRED",
                                                    &format!(
                                                        "Attached {} to {} (pid={pid})",
                                                        PRED_HOOK_DLL_NAME, exe_name
                                                    ),
                                                );
                                                true
                                            }
                                            ClientInjectOutcome::AlreadyLoaded => true,
                                            ClientInjectOutcome::SkippedNot64 => true,
                                            ClientInjectOutcome::AccessDenied => {
                                                if !denied_logged {
                                                    logger::log_event(
                                                        "PRED",
                                                        &format!(
                                                            "Access denied for {} (pid={pid}); run elevated watcher",
                                                            exe_name
                                                        ),
                                                    );
                                                    denied_logged = true;
                                                }
                                                false
                                            }
                                            ClientInjectOutcome::Failed(e) => {
                                                logger::log_event(
                                                    "PRED",
                                                    &format!("Inject failed for {} (pid={pid}): {e}", exe_name),
                                                );
                                                false
                                            }
                                        };
                                        self.tracked.insert(
                                            pid,
                                            TrackedClient {
                                                creation_time: ctime,
                                                exe_name,
                                                done,
                                                denied_logged,
                                                last_attempt: Instant::now(),
                                            },
                                        );
                                    }
                                }
                            }
                        }
                    }
                    if Process32NextW(snap, &mut pe) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }

        if do_slow {
            self.tracked.retain(|pid, _| alive.contains(pid));
        }
    }
}

pub fn run_pred_watch_loop() -> Result<(), String> {
    let (_h_ev, _h_map, _view) = create_ipc_handles();
    let mut watcher = PredWatcher::new()?;
    let stop = Arc::new(AtomicBool::new(false));
    println!(
        "Watching Link clients for controller prediction ({})... Ctrl+C to stop.",
        watcher.dll_path.display()
    );
    while !stop.load(Ordering::Relaxed) {
        watcher.step();
        thread::sleep(Duration::from_millis(50));
    }
    signal_shutdown_event();
    thread::sleep(Duration::from_millis(700));
    Ok(())
}

pub fn format_pred_status() -> String {
    let cfg = load_pred_config();
    let hz = active_link_hz();
    let eff = compute_effective_pred(&cfg, hz);
    let clients = read_live_telemetry();
    let mut lines = vec![
        format!("=== Controller Prediction (LinkPred) ==="),
        format!("  Preset       : {}", cfg.preset.label()),
        format!("  Active Link  : {hz} Hz"),
        format!("  Effective    : {} (enabled={}, offset={:+.2} ms)", eff.summary, eff.enabled, eff.offset_ms),
        format!("  Fine-tune    : {:+.2} ms | Custom offset: {:+.2} ms", cfg.fine_tune_ms, cfg.custom_offset_ms),
        format!("  Calibrated   : {:?}", cfg.calibrated_leads_ms),
        format!("  DLL Path     : {}", pred_hook_dll_path().display()),
        format!("  Config Path  : {}", pred_ini_path().display()),
    ];
    if clients.is_empty() {
        lines.push("  Attached     : (none currently reporting)".to_string());
    } else {
        for c in clients {
            lines.push(format!(
                "  {} (pid={}): active={} ovr={} xr={} off={:+.2}ms lead={:.2}ms roll={:.2}ms trk={} dev={} xr_sp={} xr_all={} xr_loc={}",
                c.process_name,
                c.pid,
                u8::from(c.hooks_active),
                u8::from(c.ovr_hooked),
                u8::from(c.xr_hooked),
                c.offset_ms,
                c.avg_lead_ms,
                c.rolling_lead_ms,
                c.tracking_calls,
                c.device_pose_calls,
                c.xr_action_spaces,
                c.xr_locate_total,
                c.xr_locate_calls
            ));
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_pred_hook_dll_is_valid_pe() {
        assert!(EMBEDDED_PRED_HOOK_DLL.len() > 64_000);
        assert_eq!(&EMBEDDED_PRED_HOOK_DLL[0..2], b"MZ");
    }

    #[test]
    fn telemetry_slot_layout_matches_cpp_v2() {
        assert_eq!(mem::size_of::<TelemetrySlot>(), 160);
        assert_eq!(mem::offset_of!(TelemetrySlot, pid), 0);
        assert_eq!(mem::offset_of!(TelemetrySlot, last_update_ms), 8);
        assert_eq!(mem::offset_of!(TelemetrySlot, tracking_calls), 40);
        assert_eq!(mem::offset_of!(TelemetrySlot, xr_locate_calls), 56);
        assert_eq!(mem::offset_of!(TelemetrySlot, xr_locate_total), 64);
        assert_eq!(mem::offset_of!(TelemetrySlot, active_offset_us), 72);
        assert_eq!(mem::offset_of!(TelemetrySlot, hooks_active), 80);
        assert_eq!(mem::offset_of!(TelemetrySlot, xr_action_spaces), 92);
        assert_eq!(mem::offset_of!(TelemetrySlot, process_name), 96);
    }

    #[test]
    fn preset_offsets_match_measured_90_to_120() {
        let default_cfg = PredConfig::default();
        assert_eq!(default_cfg.preset, PredPreset::Off);
        let eff_default = compute_effective_pred(&default_cfg, 120);
        assert!(!eff_default.enabled);
        assert_eq!(eff_default.offset_ms, 0.0);

        let mut cfg = default_cfg.clone();
        cfg.preset = PredPreset::Match90;
        let eff_90_on_120 = compute_effective_pred(&cfg, 120);
        assert!(eff_90_on_120.enabled);
        assert!(eff_90_on_120.calibrated_pair);
        assert!((eff_90_on_120.offset_ms - 5.37).abs() < 0.01, "got {}", eff_90_on_120.offset_ms);

        let eff_same = compute_effective_pred(&cfg, 90);
        assert!((eff_same.offset_ms - 0.0).abs() < 0.01);

        let mut cfg72 = cfg.clone();
        cfg72.preset = PredPreset::Match72;
        let eff_72_on_120 = compute_effective_pred(&cfg72, 120);
        assert!(eff_72_on_120.offset_ms > 8.0 && eff_72_on_120.offset_ms < 14.0);

        let mut cfg144 = cfg.clone();
        cfg144.preset = PredPreset::Match90;
        let eff_90_on_200 = compute_effective_pred(&cfg144, 200);
        assert!(eff_90_on_200.offset_ms > eff_90_on_120.offset_ms);

        let mut cfg_off = cfg.clone();
        cfg_off.preset = PredPreset::Off;
        let eff_off = compute_effective_pred(&cfg_off, 120);
        assert!(!eff_off.enabled);
        assert_eq!(eff_off.offset_ms, 0.0);

        let mut cfg_custom = cfg.clone();
        cfg_custom.preset = PredPreset::Custom;
        cfg_custom.custom_offset_ms = 999.0;
        assert_eq!(compute_effective_pred(&cfg_custom, 120).offset_ms, MAX_OFFSET_MS);
    }

    #[test]
    fn exclusions_block_server_and_host() {
        assert!(is_excluded_client("OVRServer_x64.exe"));
        assert!(is_excluded_client("OculusClient.exe"));
        assert!(is_excluded_client("UnLinkedPlus.exe"));
        assert!(!is_excluded_client("OculusDash.exe"));
        assert!(!is_excluded_client("VRGame.exe"));
    }

    #[test]
    fn create_ipc_handles_creates_valid_openable_mapping_and_event() {
        let (h_ev, h_map, view) = create_ipc_handles();
        assert!(!h_ev.is_null(), "CreateEventW returned null");
        assert!(!h_map.is_null(), "CreateFileMappingW returned null");
        assert!(!view.is_null(), "MapViewOfFile returned null");

        let map_name = to_wide_null(PRED_SHARED_STATE_NAME);
        let ev_name = to_wide_null(PRED_SHUTDOWN_EVENT);
        unsafe {
            assert_eq!((*view).magic, SHARED_MAGIC);
            assert_eq!((*view).version, SHARED_VERSION);
            let reopened = OpenFileMappingW(FILE_MAP_READ, 0, map_name.as_ptr());
            assert!(!reopened.is_null(), "OpenFileMappingW failed err={}", GetLastError());
            CloseHandle(reopened);

            let reopened_ev = OpenEventW(EVENT_MODIFY_STATE, 0, ev_name.as_ptr());
            assert!(!reopened_ev.is_null(), "OpenEventW failed err={}", GetLastError());
            CloseHandle(reopened_ev);

            unmap_shared_state(view);
            CloseHandle(h_map);
            CloseHandle(h_ev);
        }
    }
}
