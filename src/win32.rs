use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    SetHandleInformation, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS,
    HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
use windows_sys::Win32::System::Console::{
    AttachConsole, FreeConsole, GetConsoleProcessList, GetStdHandle, ATTACH_PARENT_PROCESS,
    STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_32KEY,
    KEY_WOW64_64KEY, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx,
    StartServiceW, SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_CONTROL_STOP,
    SERVICE_PAUSED, SERVICE_PAUSE_PENDING, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
    SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_PROCESS, SERVICE_STOP, SERVICE_STOPPED,
    SERVICE_STOP_PENDING,
};
use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};

use crate::asar;
use crate::config::{OCULUS_HKLM_KEY, OCULUS_INSTALL_KEY, REMOTE_HEADSET_KEY};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteHeadsetReg {
    #[serde(rename = "RefreshRate")]
    pub refresh_rate: Option<u32>,
    #[serde(rename = "BitrateMbps")]
    pub bitrate_mbps: Option<u32>,
    #[serde(rename = "DBR")]
    pub dbr: Option<u32>,
    #[serde(rename = "DBRMax")]
    pub dbr_max: Option<u32>,
    #[serde(rename = "EncodeWidth")]
    pub encode_width: Option<u32>,
    #[serde(rename = "AppWidth")]
    pub app_width: Option<u32>,
    #[serde(rename = "HEVC")]
    pub hevc: Option<u32>,
    #[serde(rename = "NumSlices")]
    pub num_slices: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ElevatedOps {
    pub asar_action: Option<String>,
    pub asar_path: Option<String>,
    pub asw_disabled: Option<u32>,
    pub kill_client: bool,
    pub restart_service: bool,
    #[serde(default)]
    pub inject_hook: bool,
    #[serde(default)]
    pub restart_and_inject: bool,
    #[serde(default)]
    pub stop_watch: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElevatedResult {
    pub ok: bool,
    pub messages: Vec<String>,
}

pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn disable_std_handle_inheritance() {
    unsafe {
        for std_id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            let h = GetStdHandle(std_id);
            if !h.is_null() && h != INVALID_HANDLE_VALUE {
                let _ = SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

pub fn detach_own_console_if_gui() {
    unsafe {
        let mut pids = [0u32; 2];
        let count = GetConsoleProcessList(pids.as_mut_ptr(), 2);
        if count == 1 {
            let _ = FreeConsole();
        }
    }
}

/// Reads Windows `AppsUseLightTheme` (1 = light theme, 0 = dark theme). Defaults to dark.
pub fn is_windows_light_theme() -> bool {
    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        let subkey = to_wide_null(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        let rc = RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey);
        if rc != ERROR_SUCCESS {
            return false;
        }
        let val = reg_query_dword(hkey, "AppsUseLightTheme");
        let _ = RegCloseKey(hkey);
        val == Some(1)
    }
}

/// When compiled with `windows_subsystem = "windows"` (zero CMD flash on GUI launch),
/// attach to the caller's console only if invoked with CLI flags.
pub fn attach_parent_console_if_cli() {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

pub fn is_admin() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

pub fn random_hex_token(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes.max(16)];
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(1);
        return format!("{:032x}{:016x}", t, std::process::id());
    }
    let mut out = String::with_capacity(buf.len() * 2);
    for b in buf {
        out.push_str(&format!("{:02x}", b));
    }
    out
}

pub fn get_oculus_local_dir() -> PathBuf {
    let base = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            env::var_os("USERPROFILE")
                .map(|u| PathBuf::from(u).join("AppData").join("Local"))
                .unwrap_or_else(|| PathBuf::from("."))
        });
    let dir = base.join("Oculus");
    let _ = fs::create_dir_all(&dir);
    dir
}

unsafe fn reg_query_dword(hkey: HKEY, name: &str) -> Option<u32> {
    let w_name = to_wide_null(name);
    let mut rtype: u32 = 0;
    let mut val: u32 = 0;
    let mut cb: u32 = 4;
    let rc = RegQueryValueExW(
        hkey,
        w_name.as_ptr(),
        std::ptr::null_mut(),
        &mut rtype,
        &mut val as *mut u32 as *mut u8,
        &mut cb,
    );
    if rc == ERROR_SUCCESS && rtype == REG_DWORD {
        Some(val)
    } else {
        None
    }
}

unsafe fn reg_query_string(hkey: HKEY, name: &str) -> Option<String> {
    let w_name = to_wide_null(name);
    let mut rtype: u32 = 0;
    let mut cb: u32 = 0;
    let rc = RegQueryValueExW(
        hkey,
        w_name.as_ptr(),
        std::ptr::null_mut(),
        &mut rtype,
        std::ptr::null_mut(),
        &mut cb,
    );
    if rc != ERROR_SUCCESS && rc != ERROR_MORE_DATA {
        return None;
    }
    if rtype != REG_SZ || cb < 2 {
        return None;
    }
    let mut buf = vec![0u16; (cb as usize + 1) / 2];
    let rc2 = RegQueryValueExW(
        hkey,
        w_name.as_ptr(),
        std::ptr::null_mut(),
        &mut rtype,
        buf.as_mut_ptr() as *mut u8,
        &mut cb,
    );
    if rc2 != ERROR_SUCCESS {
        return None;
    }
    while buf.last() == Some(&0) {
        buf.pop();
    }
    Some(String::from_utf16_lossy(&buf))
}

unsafe fn reg_set_dword(hkey: HKEY, name: &str, value: u32) -> Result<(), String> {
    let w_name = to_wide_null(name);
    let bytes = value.to_le_bytes();
    let rc = RegSetValueExW(
        hkey,
        w_name.as_ptr(),
        0,
        REG_DWORD,
        bytes.as_ptr(),
        bytes.len() as u32,
    );
    if rc == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("Failed to write registry value {name} (Win32 error {rc})"))
    }
}

unsafe fn reg_delete_value(hkey: HKEY, name: &str) -> Result<(), String> {
    let w_name = to_wide_null(name);
    let rc = RegDeleteValueW(hkey, w_name.as_ptr());
    if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("Failed to delete registry value {name} (Win32 error {rc})"))
    }
}

pub fn read_hkcu_remote_headset() -> RemoteHeadsetReg {
    let mut out = RemoteHeadsetReg::default();
    let w_sub = to_wide_null(REMOTE_HEADSET_KEY);
    let mut hkey: HKEY = std::ptr::null_mut();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, w_sub.as_ptr(), 0, KEY_READ, &mut hkey) == ERROR_SUCCESS {
            out.refresh_rate = reg_query_dword(hkey, "RefreshRate");
            out.bitrate_mbps = reg_query_dword(hkey, "BitrateMbps");
            out.dbr = reg_query_dword(hkey, "DBR");
            out.dbr_max = reg_query_dword(hkey, "DBRMax");
            out.encode_width = reg_query_dword(hkey, "EncodeWidth");
            out.app_width = reg_query_dword(hkey, "AppWidth");
            out.hevc = reg_query_dword(hkey, "HEVC");
            out.num_slices = reg_query_dword(hkey, "NumSlices");
            RegCloseKey(hkey);
        }
    }
    out
}

pub fn write_hkcu_remote_headset(reg: &RemoteHeadsetReg) -> Result<(), String> {
    let w_sub = to_wide_null(REMOTE_HEADSET_KEY);
    let mut hkey: HKEY = std::ptr::null_mut();
    unsafe {
        let rc = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            w_sub.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_READ,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        );
        if rc != ERROR_SUCCESS {
            return Err(format!("Cannot open HKCU\\{REMOTE_HEADSET_KEY} (Win32 error {rc})"));
        }
        let entries = [
            ("RefreshRate", reg.refresh_rate),
            ("BitrateMbps", reg.bitrate_mbps),
            ("DBR", reg.dbr),
            ("DBRMax", reg.dbr_max),
            ("EncodeWidth", reg.encode_width),
            ("AppWidth", reg.app_width),
            ("HEVC", reg.hevc),
            ("NumSlices", reg.num_slices),
        ];
        let mut res = Ok(());
        for (name, val) in entries {
            let r = match val {
                Some(v) => reg_set_dword(hkey, name, v),
                None => reg_delete_value(hkey, name),
            };
            if r.is_err() {
                res = r;
                break;
            }
        }
        RegCloseKey(hkey);
        res
    }
}

pub fn delete_hkcu_refresh_rate() -> Result<Option<u32>, String> {
    let w_sub = to_wide_null(REMOTE_HEADSET_KEY);
    let mut hkey: HKEY = std::ptr::null_mut();
    unsafe {
        let rc = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w_sub.as_ptr(),
            0,
            KEY_READ | KEY_SET_VALUE,
            &mut hkey,
        );
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if rc != ERROR_SUCCESS {
            return Err(format!("Cannot open HKCU\\{REMOTE_HEADSET_KEY} (Win32 error {rc})"));
        }
        let prev = reg_query_dword(hkey, "RefreshRate");
        let del_res = reg_delete_value(hkey, "RefreshRate");
        RegCloseKey(hkey);
        del_res?;
        Ok(prev)
    }
}

pub fn read_asw_disabled() -> Option<u32> {
    let w_sub = to_wide_null(OCULUS_HKLM_KEY);
    for flag in [KEY_WOW64_64KEY, 0u32] {
        let mut hkey: HKEY = std::ptr::null_mut();
        unsafe {
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, w_sub.as_ptr(), 0, KEY_READ | flag, &mut hkey) == ERROR_SUCCESS {
                let val = reg_query_dword(hkey, "AswDisabled");
                RegCloseKey(hkey);
                if val.is_some() {
                    return val;
                }
            }
        }
    }
    None
}

pub fn write_asw_disabled(disabled: u32) -> Result<(), String> {
    let w_sub = to_wide_null(OCULUS_HKLM_KEY);
    let mut hkey: HKEY = std::ptr::null_mut();
    unsafe {
        let rc = RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            w_sub.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        );
        if rc != ERROR_SUCCESS {
            return Err(format!("Cannot write HKLM\\{OCULUS_HKLM_KEY}\\AswDisabled (Win32 error {rc})"));
        }
        let res = reg_set_dword(hkey, "AswDisabled", disabled);
        RegCloseKey(hkey);
        res
    }
}

pub fn find_oculus_base() -> Option<PathBuf> {
    if let Ok(env_base) = env::var("OculusBase") {
        let trimmed = env_base.trim().trim_end_matches(['\\', '/']);
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    let w_sub = to_wide_null(OCULUS_INSTALL_KEY);
    for flag in [KEY_WOW64_32KEY, KEY_WOW64_64KEY, 0u32] {
        let mut hkey: HKEY = std::ptr::null_mut();
        unsafe {
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, w_sub.as_ptr(), 0, KEY_READ | flag, &mut hkey) == ERROR_SUCCESS {
                let val = reg_query_string(hkey, "Base");
                RegCloseKey(hkey);
                if let Some(v) = val {
                    let p = PathBuf::from(v.trim_end_matches(['\\', '/']));
                    if p.is_dir() {
                        return Some(p);
                    }
                }
            }
        }
    }
    for cand in [r"C:\Program Files\Oculus", r"C:\Program Files\Meta Horizon"] {
        let p = PathBuf::from(cand);
        if p.is_dir() {
            return Some(p);
        }
    }
    None
}

fn state_to_str(state: u32) -> &'static str {
    match state {
        x if x == SERVICE_RUNNING => "RUNNING",
        x if x == SERVICE_STOPPED => "STOPPED",
        x if x == SERVICE_START_PENDING => "START_PENDING",
        x if x == SERVICE_STOP_PENDING => "STOP_PENDING",
        x if x == SERVICE_PAUSED => "PAUSED",
        x if x == SERVICE_PAUSE_PENDING => "PAUSE_PENDING",
        _ => "UNKNOWN",
    }
}

pub fn get_service_status(service_name: &str) -> String {
    let w_svc = to_wide_null(service_name);
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return "ERROR".to_string();
        }
        let svc = OpenServiceW(scm, w_svc.as_ptr(), SERVICE_QUERY_STATUS);
        if svc.is_null() {
            CloseServiceHandle(scm);
            return "NOT_FOUND".to_string();
        }
        let mut status: SERVICE_STATUS_PROCESS = std::mem::zeroed();
        let mut needed: u32 = 0;
        let ok = QueryServiceStatusEx(
            svc,
            SC_STATUS_PROCESS_INFO,
            &mut status as *mut _ as *mut u8,
            std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32,
            &mut needed,
        );
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);
        if ok != 0 {
            state_to_str(status.dwCurrentState).to_string()
        } else {
            "UNKNOWN".to_string()
        }
    }
}

unsafe fn query_svc_state(svc: *mut core::ffi::c_void) -> Option<u32> {
    let mut status: SERVICE_STATUS_PROCESS = std::mem::zeroed();
    let mut needed: u32 = 0;
    let ok = QueryServiceStatusEx(
        svc,
        SC_STATUS_PROCESS_INFO,
        &mut status as *mut _ as *mut u8,
        std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32,
        &mut needed,
    );
    if ok != 0 {
        Some(status.dwCurrentState)
    } else {
        None
    }
}

pub fn restart_or_start_ovr_service() -> Result<String, String> {
    let w_svc = to_wide_null("OVRService");
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            let err = std::io::Error::last_os_error();
            return Err(format!("Cannot open Windows Service Control Manager: {err}"));
        }
        let svc = OpenServiceW(
            scm,
            w_svc.as_ptr(),
            SERVICE_STOP | SERVICE_START | SERVICE_QUERY_STATUS,
        );
        if svc.is_null() {
            let err = std::io::Error::last_os_error();
            CloseServiceHandle(scm);
            return Err(format!("Cannot open OVRService (admin rights required): {err}"));
        }

        let initial_state = query_svc_state(svc).unwrap_or(0);
        if initial_state != SERVICE_STOPPED {
            if initial_state != SERVICE_STOP_PENDING {
                let mut svc_status: SERVICE_STATUS = std::mem::zeroed();
                let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut svc_status);
            }
            let stop_deadline = Instant::now() + Duration::from_secs(20);
            loop {
                match query_svc_state(svc) {
                    Some(x) if x == SERVICE_STOPPED => break,
                    _ if Instant::now() >= stop_deadline => {
                        CloseServiceHandle(svc);
                        CloseServiceHandle(scm);
                        return Err("Timed out waiting for OVRService to stop.".to_string());
                    }
                    _ => thread::sleep(Duration::from_millis(250)),
                }
            }
        }

        let started = StartServiceW(svc, 0, std::ptr::null());
        if started == 0 {
            let err = std::io::Error::last_os_error();
            CloseServiceHandle(svc);
            CloseServiceHandle(scm);
            return Err(format!("Failed to start OVRService: {err}"));
        }

        let start_deadline = Instant::now() + Duration::from_secs(20);
        loop {
            match query_svc_state(svc) {
                Some(x) if x == SERVICE_RUNNING => {
                    CloseServiceHandle(svc);
                    CloseServiceHandle(scm);
                    let action = if initial_state == SERVICE_STOPPED {
                        "started"
                    } else {
                        "restarted"
                    };
                    return Ok(format!("OVRService {action}."));
                }
                _ if Instant::now() >= start_deadline => {
                    CloseServiceHandle(svc);
                    CloseServiceHandle(scm);
                    return Err("Timed out waiting for OVRService to reach RUNNING state.".to_string());
                }
                _ => thread::sleep(Duration::from_millis(250)),
            }
        }
    }
}

pub fn kill_horizon_client_processes() -> Vec<String> {
    let mut msgs = Vec::new();
    for image in ["Client.exe", "OculusClient.exe"] {
        if let Ok(out) = Command::new("taskkill.exe")
            .args(["/F", "/IM", image])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if out.status.success() {
                msgs.push(format!("Terminated hung {image} process."));
            }
        }
    }
    msgs
}

pub fn execute_elevated_ops_direct(ops: &ElevatedOps) -> ElevatedResult {
    let mut messages = Vec::new();

    if ops.kill_client {
        messages.extend(kill_horizon_client_processes());
    }

    if let (Some(action), Some(path_str)) = (&ops.asar_action, &ops.asar_path) {
        let p = PathBuf::from(path_str);
        match action.as_str() {
            "patch" => match asar::apply_asar_patch(&p) {
                Ok(m) => messages.push(m),
                Err(e) => {
                    messages.push(e);
                    return ElevatedResult { ok: false, messages };
                }
            },
            "revert" => match asar::revert_asar_patch(&p) {
                Ok(m) => messages.push(m),
                Err(e) => {
                    messages.push(e);
                    return ElevatedResult { ok: false, messages };
                }
            },
            other => {
                messages.push(format!("Unknown ASAR action: {other}"));
                return ElevatedResult { ok: false, messages };
            }
        }
    }

    if let Some(asw) = ops.asw_disabled {
        match write_asw_disabled(asw) {
            Ok(()) => messages.push(format!("HKLM\\{OCULUS_HKLM_KEY}\\AswDisabled = {asw}")),
            Err(e) => {
                messages.push(e);
                return ElevatedResult { ok: false, messages };
            }
        }
    }

    if ops.restart_service {
        match restart_or_start_ovr_service() {
            Ok(m) => messages.push(m),
            Err(e) => {
                messages.push(e);
                return ElevatedResult { ok: false, messages };
            }
        }
    }

    if ops.stop_watch {
        match crate::hook::stop_watcher_direct() {
            Ok(m) => messages.push(m),
            Err(e) => {
                messages.push(e);
                return ElevatedResult { ok: false, messages };
            }
        }
    }

    if ops.inject_hook {
        match crate::hook::inject_into_ovr_server() {
            Ok(m) => messages.push(m),
            Err(e) => {
                messages.push(e);
                return ElevatedResult { ok: false, messages };
            }
        }
    }

    if ops.restart_and_inject {
        match crate::hook::restart_ovr_service_and_inject() {
            Ok(m) => messages.push(m),
            Err(e) => {
                messages.push(e);
                return ElevatedResult { ok: false, messages };
            }
        }
    }

    if messages.is_empty() {
        messages.push("No elevated operation was needed.".to_string());
    }
    ElevatedResult { ok: true, messages }
}

pub fn run_elevated_ops(ops: &ElevatedOps) -> Result<Vec<String>, String> {
    if is_admin() {
        let res = execute_elevated_ops_direct(ops);
        if res.ok {
            return Ok(res.messages);
        }
        return Err(res.messages.join("\n"));
    }

    let id = random_hex_token(8);
    let tmp = env::temp_dir();
    let cfg_path = tmp.join(format!("unlinked_elev_{id}.json"));
    let out_path = tmp.join(format!("unlinked_elev_{id}.out.json"));
    let cfg_json = serde_json::to_string(ops).map_err(|e| format!("Failed to serialize admin task: {e}"))?;
    fs::write(&cfg_path, cfg_json).map_err(|e| format!("Failed to write temp elevated config: {e}"))?;

    let exe = env::current_exe().map_err(|e| format!("Cannot resolve current executable: {e}"))?;
    let exe_dir = exe.parent().unwrap_or_else(|| std::path::Path::new("."));
    let params = format!(
        "--elevated-ops \"{}\" --elevated-out \"{}\"",
        cfg_path.display(),
        out_path.display()
    );

    let w_verb = to_wide_null("runas");
    let w_exe = to_wide_null(&exe.to_string_lossy());
    let w_params = to_wide_null(&params);
    let w_dir = to_wide_null(&exe_dir.to_string_lossy());

    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            w_verb.as_ptr(),
            w_exe.as_ptr(),
            w_params.as_ptr(),
            w_dir.as_ptr(),
            SW_HIDE,
        )
    };
    if (rc as isize) <= 32 {
        let _ = fs::remove_file(&cfg_path);
        return Err(format!("UAC elevation was cancelled or not supported (rc={}).", rc as isize));
    }

    let deadline = Instant::now() + Duration::from_secs(45);
    while Instant::now() < deadline {
        if out_path.is_file() {
            thread::sleep(Duration::from_millis(150));
            break;
        }
        thread::sleep(Duration::from_millis(200));
    }

    let _ = fs::remove_file(&cfg_path);

    if !out_path.is_file() {
        return Err("The admin helper did not respond within 45 seconds.".to_string());
    }

    let raw = fs::read_to_string(&out_path).map_err(|e| format!("Failed to read admin helper output: {e}"));
    let _ = fs::remove_file(&out_path);
    let raw_str = raw?;
    let parsed: ElevatedResult =
        serde_json::from_str(&raw_str).map_err(|e| format!("Invalid admin helper output: {e}"))?;
    if parsed.ok {
        Ok(parsed.messages)
    } else {
        Err(parsed.messages.join("\n"))
    }
}

pub fn open_url_in_browser(url: &str) {
    let w_verb = to_wide_null("open");
    let w_url = to_wide_null(url);
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            w_verb.as_ptr(),
            w_url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn reveal_file_in_explorer(path: &std::path::Path) {
    let _ = Command::new("explorer.exe")
        .arg(format!("/select,{}", path.display()))
        .spawn();
}


