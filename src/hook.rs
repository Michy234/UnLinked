use serde::Serialize;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::mem;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE, LUID};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, Process32FirstW, Process32NextW,
    MODULEENTRY32W, PROCESSENTRY32W, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Memory::{
    VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
};
use windows_sys::Win32::System::Threading::{
    CreateRemoteThread, GetCurrentProcess, GetExitCodeProcess, GetExitCodeThread, OpenProcess,
    OpenProcessToken, TerminateProcess, WaitForSingleObject, INFINITE, PROCESS_CREATE_THREAD,
    PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::config::HOOK_DLL_NAME;
use crate::logger;
use crate::win32::{get_oculus_local_dir, read_hkcu_remote_headset, to_wide_null};

const TARGET_EXE: &str = "OVRServer_x64.exe";
const WATCH_PID_FILE: &str = "unlinked_watch.pid";
const STILL_ACTIVE_EXIT_CODE: u32 = 259;

pub const EMBEDDED_HOOK_DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ovr_timing_hook.dll"));

#[derive(Debug, Clone, Serialize, Default)]
pub struct HookStatus {
    pub dll_path: String,
    pub dll_exists: bool,
    pub ovr_running: bool,
    pub ovr_pid: Option<u32>,
    pub ovr_threads: Option<u32>,
    pub hook_loaded: Option<bool>,
    pub watcher_running: bool,
    pub error: Option<String>,
}

pub fn hook_dll_path() -> PathBuf {
    get_oculus_local_dir().join(HOOK_DLL_NAME)
}

pub fn watcher_pid_path() -> PathBuf {
    get_oculus_local_dir().join(WATCH_PID_FILE)
}

pub fn extract_hook_dll() -> Result<PathBuf, String> {
    let dst = hook_dll_path();
    let prev = get_oculus_local_dir().join("ovr_timing_hook.prev.dll");

    if let Ok(existing) = fs::read(&dst) {
        if existing == EMBEDDED_HOOK_DLL {
            return Ok(dst);
        }
    }

    if let Err(_) = fs::write(&dst, EMBEDDED_HOOK_DLL) {
        let _ = fs::remove_file(&prev);
        if dst.is_file() {
            fs::rename(&dst, &prev)
                .map_err(|e| format!("Hook DLL is locked by OVRServer_x64.exe ({e}). Restart OVRService first."))?;
        }
        fs::write(&dst, EMBEDDED_HOOK_DLL)
            .map_err(|e| format!("Failed to write {}: {e}", dst.display()))?;
    }
    Ok(dst)
}

pub fn remove_hook_dll() -> bool {
    let dst = hook_dll_path();
    let prev = get_oculus_local_dir().join("ovr_timing_hook.prev.dll");
    let _ = fs::remove_file(&prev);
    if dst.is_file() {
        fs::remove_file(&dst).is_ok()
    } else {
        false
    }
}

fn wide_buf_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..end])
        .to_string_lossy()
        .into_owned()
}

fn enable_debug_privilege() -> Result<(), String> {
    unsafe {
        let mut token: HANDLE = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
            return Err(format!("OpenProcessToken failed (err={})", GetLastError()));
        }
        let mut luid = LUID {
            LowPart: 0,
            HighPart: 0,
        };
        let priv_name = to_wide_null("SeDebugPrivilege");
        if LookupPrivilegeValueW(ptr::null(), priv_name.as_ptr(), &mut luid) == 0 {
            let err = GetLastError();
            CloseHandle(token);
            return Err(format!("LookupPrivilegeValueW failed (err={err})"));
        }
        let tp = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        let ok = AdjustTokenPrivileges(token, 0, &tp, 0, ptr::null_mut(), ptr::null_mut());
        let err = GetLastError();
        CloseHandle(token);
        if ok == 0 {
            return Err(format!("AdjustTokenPrivileges failed (err={err})"));
        }
        if err == 1300 {
            return Err("SeDebugPrivilege not held; Administrator rights required.".to_string());
        }
        Ok(())
    }
}

pub fn find_ovr_server_process() -> Result<Option<(u32, u32)>, String> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return Err(format!("CreateToolhelp32Snapshot failed (err={})", GetLastError()));
        }
        let mut entry: PROCESSENTRY32W = mem::zeroed();
        entry.dwSize = mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = None;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let exe = wide_buf_to_string(&entry.szExeFile);
                if exe.eq_ignore_ascii_case(TARGET_EXE) {
                    found = Some((entry.th32ProcessID, entry.cntThreads));
                    break;
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        Ok(found)
    }
}

pub fn is_module_loaded(pid: u32, module_name: &str) -> Result<bool, String> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid);
        if snap == INVALID_HANDLE_VALUE {
            return Err(format!(
                "Module snapshot failed for PID {pid} (err={}).",
                GetLastError()
            ));
        }
        let mut entry: MODULEENTRY32W = mem::zeroed();
        entry.dwSize = mem::size_of::<MODULEENTRY32W>() as u32;
        let mut loaded = false;
        if Module32FirstW(snap, &mut entry) != 0 {
            loop {
                let mod_name = wide_buf_to_string(&entry.szModule);
                if mod_name.eq_ignore_ascii_case(module_name) {
                    loaded = true;
                    break;
                }
                if Module32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        Ok(loaded)
    }
}

fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code);
        CloseHandle(h);
        ok != 0 && code == STILL_ACTIVE_EXIT_CODE
    }
}

pub fn is_watcher_running() -> bool {
    let p = watcher_pid_path();
    let Ok(raw) = fs::read_to_string(&p) else {
        return false;
    };
    let Ok(pid) = raw.trim().parse::<u32>() else {
        return false;
    };
    if is_pid_alive(pid) {
        true
    } else {
        let _ = fs::remove_file(&p);
        false
    }
}

pub fn query_hook_status() -> HookStatus {
    let dll = hook_dll_path();
    let mut st = HookStatus {
        dll_path: dll.to_string_lossy().to_string(),
        dll_exists: dll.is_file(),
        watcher_running: is_watcher_running(),
        ..Default::default()
    };
    match find_ovr_server_process() {
        Ok(Some((pid, threads))) => {
            st.ovr_running = true;
            st.ovr_pid = Some(pid);
            st.ovr_threads = Some(threads);
            match is_module_loaded(pid, HOOK_DLL_NAME) {
                Ok(loaded) => st.hook_loaded = Some(loaded),
                Err(_) => st.hook_loaded = None,
            }
        }
        Ok(None) => {
            st.ovr_running = false;
        }
        Err(e) => {
            st.error = Some(e);
        }
    }
    st
}

fn inject_dll_into_pid(pid: u32, dll_path: &Path) -> Result<(), String> {
    if !dll_path.is_file() {
        return Err(format!("Hook DLL not found: {}", dll_path.display()));
    }
    let abs = fs::canonicalize(dll_path).unwrap_or_else(|_| dll_path.to_path_buf());
    let abs_str = abs.to_string_lossy();
    let clean = abs_str.strip_prefix(r"\\?\").unwrap_or(&abs_str);
    let dll_w = to_wide_null(clean);
    let bytes_len = dll_w.len() * 2;

    unsafe {
        let proc_h = OpenProcess(
            PROCESS_CREATE_THREAD
                | PROCESS_QUERY_INFORMATION
                | PROCESS_VM_OPERATION
                | PROCESS_VM_WRITE
                | PROCESS_VM_READ,
            0,
            pid,
        );
        if proc_h.is_null() {
            return Err(format!(
                "OpenProcess({pid}) failed (err={}). Administrator rights required.",
                GetLastError()
            ));
        }

        let remote_buf = VirtualAllocEx(
            proc_h,
            ptr::null(),
            bytes_len,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        if remote_buf.is_null() {
            let err = GetLastError();
            CloseHandle(proc_h);
            return Err(format!("VirtualAllocEx failed (err={err})"));
        }

        let mut written = 0usize;
        if WriteProcessMemory(proc_h, remote_buf, dll_w.as_ptr() as *const _, bytes_len, &mut written) == 0 {
            let err = GetLastError();
            VirtualFreeEx(proc_h, remote_buf, 0, MEM_RELEASE);
            CloseHandle(proc_h);
            return Err(format!("WriteProcessMemory failed (err={err})"));
        }

        let k32 = to_wide_null("kernel32.dll");
        let h_k32 = GetModuleHandleW(k32.as_ptr());
        let Some(load_lib) = GetProcAddress(h_k32, b"LoadLibraryW\0".as_ptr()) else {
            VirtualFreeEx(proc_h, remote_buf, 0, MEM_RELEASE);
            CloseHandle(proc_h);
            return Err("Failed to resolve kernel32!LoadLibraryW".to_string());
        };
        let thread_start: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32 =
            mem::transmute(load_lib);

        let th = CreateRemoteThread(
            proc_h,
            ptr::null(),
            0,
            Some(thread_start),
            remote_buf,
            0,
            ptr::null_mut(),
        );
        if th.is_null() {
            let err = GetLastError();
            VirtualFreeEx(proc_h, remote_buf, 0, MEM_RELEASE);
            CloseHandle(proc_h);
            return Err(format!("CreateRemoteThread failed (err={err})"));
        }

        WaitForSingleObject(th, INFINITE);
        let mut exit_code = 0u32;
        GetExitCodeThread(th, &mut exit_code);
        CloseHandle(th);
        VirtualFreeEx(proc_h, remote_buf, 0, MEM_RELEASE);
        CloseHandle(proc_h);

        if exit_code == 0 {
            return Err(format!(
                "LoadLibraryW returned NULL inside {TARGET_EXE} for {clean}"
            ));
        }
        Ok(())
    }
}

pub fn inject_into_ovr_server() -> Result<String, String> {
    if let Err(e) = enable_debug_privilege() {
        logger::log_event("HOOK", &format!("SeDebugPrivilege warning: {e}"));
    }
    let dll_path = extract_hook_dll()?;

    let deadline = Instant::now() + Duration::from_secs(15);
    let (pid, threads) = loop {
        match find_ovr_server_process()? {
            Some((pid, threads)) if threads >= 5 => break (pid, threads),
            Some((pid, threads)) if Instant::now() >= deadline => {
                return Err(format!(
                    "{TARGET_EXE} (PID {pid}) has only {threads} thread(s); it appears crashed or terminating."
                ));
            }
            None if Instant::now() >= deadline => {
                return Err(format!("{TARGET_EXE} is not running. Start Meta Horizon Link / OVRService first."));
            }
            _ => thread::sleep(Duration::from_millis(250)),
        }
    };

    if let Ok(true) = is_module_loaded(pid, HOOK_DLL_NAME) {
        return Ok(format!("{HOOK_DLL_NAME} is already active in {TARGET_EXE} (PID {pid})."));
    }

    inject_dll_into_pid(pid, &dll_path)?;
    thread::sleep(Duration::from_millis(500));
    Ok(format!(
        "Injected {HOOK_DLL_NAME} into {TARGET_EXE} (PID {pid}, {threads} threads)."
    ))
}

pub fn spawn_elevated_watcher() -> Result<String, String> {
    if is_watcher_running() {
        return Ok("Auto-inject watcher is already running.".to_string());
    }
    let _ = extract_hook_dll()?;
    let exe = env::current_exe().map_err(|e| format!("Cannot resolve current executable: {e}"))?;
    let exe_dir = exe.parent().unwrap_or_else(|| Path::new("."));
    let w_verb = to_wide_null("runas");
    let w_exe = to_wide_null(&exe.to_string_lossy());
    let w_params = to_wide_null("--watch");
    let w_dir = to_wide_null(&exe_dir.to_string_lossy());

    let rc = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            w_verb.as_ptr(),
            w_exe.as_ptr(),
            w_params.as_ptr(),
            w_dir.as_ptr(),
            SW_HIDE,
        )
    };
    if (rc as isize) <= 32 {
        return Err(format!("UAC elevation cancelled or failed (rc={}).", rc as isize));
    }

    for _ in 0..15 {
        thread::sleep(Duration::from_millis(200));
        if is_watcher_running() {
            return Ok("Started auto-inject watcher (keeps ovr_timing_hook.dll loaded across OVRServer restarts).".to_string());
        }
    }
    Ok("Launched auto-inject watcher.".to_string())
}

pub fn stop_watcher_direct() -> Result<String, String> {
    let p = watcher_pid_path();
    let Ok(raw) = fs::read_to_string(&p) else {
        return Ok("Auto-inject watcher is not running.".to_string());
    };
    let Ok(pid) = raw.trim().parse::<u32>() else {
        let _ = fs::remove_file(&p);
        return Ok("Cleaned up stale watcher PID file.".to_string());
    };
    if !is_pid_alive(pid) {
        let _ = fs::remove_file(&p);
        return Ok("Auto-inject watcher was already stopped (removed stale PID file).".to_string());
    }
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            let err = GetLastError();
            return Err(format!(
                "Cannot open watcher process PID {pid} to stop it (err={err}). Administrator rights required."
            ));
        }
        let ok = TerminateProcess(h, 0);
        let err = GetLastError();
        if ok != 0 {
            let _ = WaitForSingleObject(h, 3000);
        }
        CloseHandle(h);
        if ok == 0 {
            return Err(format!("TerminateProcess({pid}) failed (err={err})."));
        }
    }
    let _ = fs::remove_file(&p);
    Ok(format!("Stopped auto-inject watcher (PID {pid})."))
}

pub fn run_watch_loop() {
    if let Err(e) = enable_debug_privilege() {
        eprintln!("Warning: {e}");
    }
    let pid_file = watcher_pid_path();
    let _ = fs::write(&pid_file, std::process::id().to_string());

    let dll_path = match extract_hook_dll() {
        Ok(p) => p,
        Err(e) => {
            logger::log_event("WATCH", &format!("Failed to extract hook DLL: {e}"));
            eprintln!("Failed to extract hook DLL: {e}");
            let _ = fs::remove_file(&pid_file);
            return;
        }
    };
    logger::log_event(
        "WATCH",
        &format!("Started auto-inject watcher (pid={}, dll={})", std::process::id(), dll_path.display()),
    );
    println!(
        "Watching {TARGET_EXE} for auto-injection of {} (Ctrl+C to stop)...",
        dll_path.display()
    );

    let mut last_injected_pid = 0u32;
    let mut last_attempt_pid = 0u32;
    let mut last_attempt_at = Instant::now() - Duration::from_secs(10);

    loop {
        match find_ovr_server_process() {
            Ok(Some((pid, threads))) => {
                if pid != last_injected_pid && threads >= 5 {
                    let need_hook = match is_module_loaded(pid, HOOK_DLL_NAME) {
                        Ok(true) => {
                            last_injected_pid = pid;
                            false
                        }
                        Ok(false) => true,
                        Err(_) => false,
                    };
                    if need_hook
                        && (pid != last_attempt_pid
                            || last_attempt_at.elapsed() >= Duration::from_secs(3))
                    {
                        last_attempt_pid = pid;
                        last_attempt_at = Instant::now();
                        let reg_hz = read_hkcu_remote_headset().refresh_rate;
                        match inject_dll_into_pid(pid, &dll_path) {
                            Ok(()) => {
                                last_injected_pid = pid;
                                let msg = format!(
                                    "Auto-injected {HOOK_DLL_NAME} into {TARGET_EXE} (PID {pid}, threads={threads}, reg_hz={reg_hz:?})."
                                );
                                logger::log_event("WATCH", &msg);
                                println!("{msg}");
                            }
                            Err(e) => {
                                logger::log_event("WATCH", &format!("Auto-inject failed for PID {pid}: {e}"));
                                eprintln!("Auto-inject failed for PID {pid}: {e}");
                            }
                        }
                    }
                }
            }
            Ok(None) => {
                last_injected_pid = 0;
            }
            Err(_) => {}
        }
        thread::sleep(Duration::from_millis(300));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_hook_dll_is_valid_pe() {
        assert!(EMBEDDED_HOOK_DLL.len() > 64_000, "embedded hook DLL unexpectedly small");
        assert_eq!(&EMBEDDED_HOOK_DLL[0..2], b"MZ", "embedded hook DLL must start with MZ");
    }
}
