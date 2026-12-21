pub mod detour;
pub mod scanner;

use std::cell::RefCell;
use std::env;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr;
use std::slice;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{CloseHandle, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    DisableThreadLibraryCalls, GetModuleFileNameW, GetModuleHandleW,
};
use windows_sys::Win32::System::Memory::{
    VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY, PAGE_READWRITE, PAGE_WRITECOPY,
};
use windows_sys::Win32::System::SystemServices::DLL_PROCESS_ATTACH;

use detour::{install_detour, patch_bytes_in_memory};
use scanner::{
    find_capnp_timing_sites, find_disco_highwind_fps_cap,
    find_disco_send_gpu_stream_channel_did_create, find_disco_send_invite_accepted,
    find_disco_serialize_encoder_params, find_disco_session_did_start_hz_assert,
    find_scalability_init_display, find_text_section_in_module,
    find_v2_configure_invite_ok_refresh_write, scale_packed_vsync_us,
};

#[repr(C)]
struct RateSpan {
    ptr: *const u32,
    len: usize,
}

#[repr(C)]
struct TimingEntry32 {
    hz: u32,
    _pad0: u32,
    t0: f64,
    t1: f64,
    vsync_us: u32,
    _pad1: u32,
}

#[repr(C)]
struct FindCtx {
    _reader_ptr: *const u8,
    handler: *const u8,
}

#[repr(C)]
struct CapnpStructReader {
    segment: *const u8,
    segment_end: *const u8,
    data: *const u8,
    pointers: *const u8,
    data_size_bits: u32,
    pointer_count: u16,
    _pad: u16,
    nesting_limit: i32,
    _pad2: i32,
}

type ScalInitFn = unsafe extern "C" fn(*mut u8, *const RateSpan, *const u8);
type FindTimingFn = unsafe extern "C" fn(*const FindCtx, *mut CapnpStructReader) -> *mut CapnpStructReader;
type BuildRefreshFn = unsafe extern "C" fn(*mut u8, *const u8) -> u8;
type SendInviteAcceptedFn = unsafe extern "C" fn(
    *mut u8,
    u32,
    *mut u8,
    *const u8,
    *const u8,
    *const u8,
);
type UpdateStreamingTimingsFn = unsafe extern "C" fn(*mut u8, *const TimingEntry32);
type SerializeEncoderParamsFn =
    unsafe extern "C" fn(*mut u8, *mut u8, *const u8) -> *mut u8;
type SendGpuStreamChannelDidCreateFn =
    unsafe extern "C" fn(*mut u8, u32, *const u8, *mut u8) -> u8;

#[repr(C, align(16))]
struct IpcEncoderParamsBuf([u8; 0x70]);

static DLL_MODULE: AtomicUsize = AtomicUsize::new(0);
static LOG_LOCK: Mutex<()> = Mutex::new(());

static ORIG_SCAL_V2: AtomicUsize = AtomicUsize::new(0);
static ORIG_SCAL_V2_UPDATE_TIMINGS: AtomicUsize = AtomicUsize::new(0);
static SCAL_V2_VTABLE_HOOKED: AtomicBool = AtomicBool::new(false);
static SCAL_V2_VTABLE_WARNED: AtomicBool = AtomicBool::new(false);
static V2_INVITE_OK_RESUME: AtomicUsize = AtomicUsize::new(0);
static ORIG_SCAL_V3: AtomicUsize = AtomicUsize::new(0);
static ORIG_SCAL_V3_UPDATE_TIMINGS: AtomicUsize = AtomicUsize::new(0);
static SCAL_V3_VTABLE_HOOKED: AtomicBool = AtomicBool::new(false);
static SCAL_V3_VTABLE_WARNED: AtomicBool = AtomicBool::new(false);
static ORIG_DISCO_SEND_INVITE_ACCEPTED: AtomicUsize = AtomicUsize::new(0);
static ORIG_DISCO_SERIALIZE_ENCODER_PARAMS: AtomicUsize = AtomicUsize::new(0);
static ORIG_DISCO_SEND_GPU_CHANNEL_CREATE: AtomicUsize = AtomicUsize::new(0);
static LAST_BEST_NATIVE_HZ: AtomicU32 = AtomicU32::new(120);
static LAST_SYNTH_HZ: AtomicU32 = AtomicU32::new(0);
static LAST_ADB_SYNC_HZ: AtomicU32 = AtomicU32::new(0);
static LAST_ADB_SYNC_MS: AtomicU64 = AtomicU64::new(0);

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const Q3_SCALING_THRESHOLD_HZ: u32 = 207;
const ADB_SYNC_DEDUPE_MS: u64 = 3_000;

const MAX_CAPNP_SLOTS: usize = 2;
static ORIG_FIND: [AtomicUsize; MAX_CAPNP_SLOTS] = [AtomicUsize::new(0), AtomicUsize::new(0)];
static ORIG_BUILD: [AtomicUsize; MAX_CAPNP_SLOTS] = [AtomicUsize::new(0), AtomicUsize::new(0)];
static HZ_OFF: [AtomicUsize; MAX_CAPNP_SLOTS] = [AtomicUsize::new(0), AtomicUsize::new(0)];
static HAS_HZ_OFF: [AtomicUsize; MAX_CAPNP_SLOTS] = [AtomicUsize::new(0), AtomicUsize::new(0)];

struct PendingRestore {
    data_ptr: *mut u32,
    orig_hz: u32,
    vsync_ptr: Option<*mut u32>,
    orig_vsync_us: u32,
}

thread_local! {
    static PENDING_RESTORE: RefCell<Option<PendingRestore>> = const { RefCell::new(None) };
}

fn dll_dir() -> Option<PathBuf> {
    let hmod = DLL_MODULE.load(Ordering::Relaxed) as HMODULE;
    let mut buf = [0u16; 1024];
    let len = unsafe { GetModuleFileNameW(hmod, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len > 0 && len < buf.len() {
        let p = PathBuf::from(OsString::from_wide(&buf[..len]));
        return p.parent().map(|d| d.to_path_buf());
    }
    None
}

fn log_path() -> PathBuf {
    dll_dir()
        .map(|d| d.join("ovr_timing_hook.log"))
        .unwrap_or_else(|| PathBuf::from("ovr_timing_hook.log"))
}

fn extract_json_string_field(raw: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let key_pos = raw.find(&needle)?;
    let rest = raw[key_pos + needle.len()..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

fn find_adb_exe() -> Option<PathBuf> {
    if let Some(dir) = dll_dir() {
        let cfg_path = dir.join("meta_link_hz_config.json");
        if let Ok(raw) = fs::read_to_string(&cfg_path) {
            if let Some(adb_str) = extract_json_string_field(&raw, "adbPath") {
                let p = PathBuf::from(adb_str.trim());
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        let local_adb = dir.join("adb.exe");
        if local_adb.is_file() {
            return Some(local_adb);
        }
    }

    if let Ok(env_adb) = env::var("ADB_PATH") {
        let p = PathBuf::from(env_adb.trim());
        if p.is_file() {
            return Some(p);
        }
    }

    if let Ok(path_var) = env::var("PATH") {
        for dir in env::split_paths(&path_var) {
            let p = dir.join("adb.exe");
            if p.is_file() {
                return Some(p);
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

fn run_adb_bounded(adb: &Path, args: &[&str], timeout_secs: u64) -> Result<(i32, String), String> {
    let mut cmd = Command::new(adb);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("spawn adb failed: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("adb timed out after {timeout_secs}s"));
            }
            Ok(None) => thread::sleep(Duration::from_millis(40)),
            Err(e) => {
                let _ = child.kill();
                return Err(format!("adb wait failed: {e}"));
            }
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("adb output failed: {e}"))?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    let err_txt = String::from_utf8_lossy(&out.stderr);
    if !err_txt.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&err_txt);
    }
    Ok((out.status.code().unwrap_or(-1), text.trim().to_string()))
}

fn parse_preferred_quest_serial(devices_out: &str) -> Option<String> {
    for line in devices_out.lines().skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(serial) = parts.next() else { continue };
        let Some(state) = parts.next() else { continue };
        if state != "device" {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("device:monterey")
            || lower.contains("device:seacliff")
            || lower.contains("device:eureka")
            || lower.contains("product:vr_monterey")
            || lower.contains("product:seacliff")
            || lower.contains("product:eureka")
        {
            return Some(serial.to_string());
        }
    }
    None
}

fn build_adb_sync_shell_cmd(hz: u32, force_non_standard: bool) -> String {
    let scaling = if hz > Q3_SCALING_THRESHOLD_HZ { 1 } else { 0 };
    let force_flag = if force_non_standard { 1 } else { 0 };
    format!(
        "DEV=$(getprop ro.product.device); \
         NEED={force_flag}; \
         if [ \"$DEV\" = \"monterey\" ] && [ {hz} -gt 72 ]; then NEED=1; fi; \
         if [ \"$DEV\" = \"seacliff\" ] && [ {hz} -gt 90 ]; then NEED=1; fi; \
         if [ \"$DEV\" = \"eureka\" ]; then \
           if [ {hz} -gt 120 ]; then \
             setprop debug.oculus.allRefreshRates 1; \
             setprop debug.oculus.refreshRate {hz}; \
             setprop debug.oculus.forceDisplayScaling {scaling}; \
             echo OK:$DEV:{hz}:{scaling}; \
           else \
             setprop debug.oculus.forceDisplayScaling 0; \
             setprop debug.oculus.refreshRate {hz}; \
             echo RESET:$DEV:{hz}:0; \
           fi; \
           exit 0; \
         fi; \
         if [ \"$NEED\" != \"1\" ]; then echo SKIP:$DEV:{hz}; exit 0; fi; \
         setprop debug.oculus.allRefreshRates 1; \
         setprop debug.oculus.refreshRate {hz}; \
         if [ \"$DEV\" = \"monterey\" ] || [ \"$DEV\" = \"seacliff\" ]; then \
           setprop debug.sf.refresh_rate {hz} 2>/dev/null || true; \
           settings put global peak_refresh_rate {hz} 2>/dev/null || true; \
           settings put global min_refresh_rate {hz} 2>/dev/null || true; \
           settings put system peak_refresh_rate {hz} 2>/dev/null || true; \
           settings put system min_refresh_rate {hz} 2>/dev/null || true; \
         fi; \
         echo OK:$DEV:{hz}:{scaling}"
    )
}

fn should_trigger_adb_sync(hz: u32, exact_found: bool) -> bool {
    if !(45..=240).contains(&hz) {
        return false;
    }
    if exact_found && hz < 60 {
        return false;
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let prev_hz = LAST_ADB_SYNC_HZ.load(Ordering::Acquire);
    let prev_ms = LAST_ADB_SYNC_MS.load(Ordering::Acquire);
    if prev_hz == hz && now_ms.saturating_sub(prev_ms) < ADB_SYNC_DEDUPE_MS {
        return false;
    }
    LAST_ADB_SYNC_HZ.store(hz, Ordering::Release);
    LAST_ADB_SYNC_MS.store(now_ms, Ordering::Release);
    true
}

fn maybe_sync_headset_adb_async(tag: &str, hz: u32, exact_found: bool) {
    if !should_trigger_adb_sync(hz, exact_found) {
        return;
    }
    let tag = tag.to_string();
    let force_non_standard = !exact_found;
    let _ = thread::spawn(move || {
        let Some(adb) = find_adb_exe() else {
            log_line(&format!("{tag}: ADB sync skipped for {hz} Hz (adb.exe not found)"));
            return;
        };
        let Ok((rc, dev_out)) = run_adb_bounded(&adb, &["devices", "-l"], 4) else {
            log_line(&format!("{tag}: ADB devices failed for {hz} Hz"));
            return;
        };
        if rc != 0 {
            log_line(&format!("{tag}: ADB devices rc={rc}: {dev_out}"));
            return;
        }
        let Some(serial) = parse_preferred_quest_serial(&dev_out) else {
            log_line(&format!("{tag}: ADB sync skipped for {hz} Hz (no Quest connected)"));
            return;
        };
        let shell_cmd = build_adb_sync_shell_cmd(hz, force_non_standard);
        match run_adb_bounded(&adb, &["-s", &serial, "shell", &shell_cmd], 5) {
            Ok((0, out)) if out.contains("SKIP:") => {
                log_line(&format!("{tag}: ADB sync skipped (standard rate): {out}"));
            }
            Ok((0, out)) => {
                log_line(&format!("{tag}: ADB sync ok [{serial}]: {out}"));
            }
            Ok((code, out)) => {
                log_line(&format!("{tag}: ADB sync failed [{serial}] rc={code}: {out}"));
            }
            Err(e) => {
                log_line(&format!("{tag}: ADB sync error [{serial}] for {hz} Hz: {e}"));
            }
        }
    });
}

fn log_line(msg: &str) {
    let _guard = LOG_LOCK.lock().ok();
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| format!("{}.{:03}", d.as_secs(), d.subsec_millis()))
        .unwrap_or_else(|_| "0.000".to_string());
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(log_path()) {
        let _ = writeln!(f, "[{ts}] {msg}");
    }
}

fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn is_read_write_ptr(ptr: *const u8, len: usize) -> bool {
    if ptr.is_null() {
        return false;
    }
    let mut mbi: MEMORY_BASIC_INFORMATION = core::mem::zeroed();
    if VirtualQuery(
        ptr as *const _,
        &mut mbi,
        core::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
    ) == 0
    {
        return false;
    }
    if mbi.State != MEM_COMMIT {
        return false;
    }
    let writable = (mbi.Protect
        & (PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY))
        != 0;
    if !writable {
        return false;
    }
    let region_end = (mbi.BaseAddress as usize).saturating_add(mbi.RegionSize);
    (ptr as usize).saturating_add(len) <= region_end
}

fn sign_extend_30(v: u32) -> isize {
    if (v & (1 << 29)) != 0 {
        ((v as i32) - (1 << 30)) as isize
    } else {
        v as isize
    }
}

unsafe fn resolve_capnp_vsync_ptr(reader: &CapnpStructReader) -> Option<*mut u32> {
    if reader.pointer_count < 2 || reader.pointers.is_null() {
        return None;
    }
    let p1 = reader.pointers.add(8);
    if !is_read_write_ptr(p1, 8) {
        return None;
    }
    let p1_bytes = slice::from_raw_parts(p1, 8);
    let lo = u32::from_le_bytes([p1_bytes[0], p1_bytes[1], p1_bytes[2], p1_bytes[3]]);
    let hi = u32::from_le_bytes([p1_bytes[4], p1_bytes[5], p1_bytes[6], p1_bytes[7]]);
    if (lo & 3) != 0 {
        return None;
    }
    let data_words = hi & 0xFFFF;
    if data_words < 1 {
        return None;
    }
    let off_words = sign_extend_30(lo >> 2);
    let target_addr = (p1.add(8) as isize).checked_add(off_words.checked_mul(8)?)?;
    if target_addr <= 0 {
        return None;
    }
    let target = target_addr as *mut u32;
    if is_read_write_ptr(target as *const u8, 4) {
        Some(target)
    } else {
        None
    }
}

unsafe fn restore_pending_if_any(tag: &str) {
    PENDING_RESTORE.with(|cell| {
        if let Some(p) = cell.borrow_mut().take() {
            if is_read_write_ptr(p.data_ptr as *const u8, 4) {
                ptr::write(p.data_ptr, p.orig_hz);
            }
            if let Some(vptr) = p.vsync_ptr {
                if is_read_write_ptr(vptr as *const u8, 4) {
                    ptr::write(vptr, p.orig_vsync_us);
                }
            }
            log_line(&format!(
                "{tag}: restored Invite CapnProto entry back to {} Hz (vsync_us=0x{:08X})",
                p.orig_hz, p.orig_vsync_us
            ));
        }
    });
}

unsafe fn handle_scalability_init(
    tag: &str,
    orig_addr: usize,
    this: *mut u8,
    rates_span: *const RateSpan,
    hmd_desc: *const u8,
) {
    if orig_addr == 0 {
        return;
    }
    let orig: ScalInitFn = core::mem::transmute(orig_addr);
    let requested_hz = if !rates_span.is_null() && (*rates_span).len == 1 && !(*rates_span).ptr.is_null() {
        *(*rates_span).ptr
    } else {
        72
    };

    if hmd_desc.is_null() {
        orig(this, rates_span, hmd_desc);
        return;
    }

    let vec_begin = *(hmd_desc.add(0xE0) as *const *const TimingEntry32);
    let vec_end = *(hmd_desc.add(0xE8) as *const *const TimingEntry32);
    if vec_begin.is_null() || vec_end <= vec_begin {
        orig(this, rates_span, hmd_desc);
        return;
    }

    let byte_diff = (vec_end as usize) - (vec_begin as usize);
    let count = byte_diff / core::mem::size_of::<TimingEntry32>();
    if count == 0 || count > 64 {
        orig(this, rates_span, hmd_desc);
        return;
    }

    let entries = slice::from_raw_parts(vec_begin, count);
    let mut table_desc = String::new();
    let mut exact_found = false;
    let mut best = &entries[0];
    for (i, e) in entries.iter().enumerate() {
        if i > 0 {
            table_desc.push_str(", ");
        }
        table_desc.push_str(&format!(
            "{}Hz(lo={}us,hi={}us)",
            e.hz,
            e.vsync_us & 0xFFFF,
            e.vsync_us >> 16
        ));
        if e.hz == requested_hz {
            exact_found = true;
        }
        if e.hz > best.hz {
            best = e;
        }
    }
    log_line(&format!(
        "{tag}: initializeDisplayParams requested={requested_hz} Hz | headset table=[{table_desc}]"
    ));

    LAST_BEST_NATIVE_HZ.store(best.hz, Ordering::Release);

    if exact_found {
        LAST_SYNTH_HZ.store(0, Ordering::Release);
        maybe_sync_headset_adb_async(tag, requested_hz, true);
        orig(this, rates_span, hmd_desc);
        return;
    }

    LAST_SYNTH_HZ.store(requested_hz, Ordering::Release);
    maybe_sync_headset_adb_async(tag, requested_hz, false);

    let scaled = scale_packed_vsync_us(best.vsync_us, best.hz, requested_hz);
    let low_us = scaled & 0xFFFF;
    let high_us = scaled >> 16;

    *(this.add(0x1A0) as *mut u32) = requested_hz;
    *(this.add(0x1A8) as *mut f64) = 1.0_f64 / (requested_hz as f64);
    *(this.add(0x1B0) as *mut u16) = *(hmd_desc.add(0xDC) as *const u16);
    *(this.add(0x1B8) as *mut f64) = (low_us as f64) / 1_000_000.0;
    *(this.add(0x1C0) as *mut f64) = (high_us as f64) / 1_000_000.0;

    log_line(&format!(
        "{tag}: SYNTHESIZED {requested_hz} Hz from {} Hz (lo={low_us}us, hi={high_us}us)",
        best.hz
    ));
}

unsafe extern "C" fn detour_scal_v2(this: *mut u8, rates_span: *const RateSpan, hmd_desc: *const u8) {
    maybe_hook_scal_vtable(
        "ScalV2",
        this,
        &SCAL_V2_VTABLE_HOOKED,
        &SCAL_V2_VTABLE_WARNED,
        &ORIG_SCAL_V2_UPDATE_TIMINGS,
        detour_scal_v2_update_timings,
    );
    handle_scalability_init(
        "ScalV2",
        ORIG_SCAL_V2.load(Ordering::Acquire),
        this,
        rates_span,
        hmd_desc,
    );
}

unsafe fn maybe_hook_scal_vtable(
    tag: &str,
    this: *mut u8,
    hooked: &AtomicBool,
    warned: &AtomicBool,
    orig_slot: &AtomicUsize,
    detour: unsafe extern "C" fn(*mut u8, *const TimingEntry32),
) {
    if this.is_null() || hooked.load(Ordering::Acquire) {
        return;
    }
    let vtable = *(this as *const *mut usize);
    if vtable.is_null() {
        return;
    }
    let slot_ptr = vtable.add(3);
    let orig_fn = *slot_ptr as *const u8;
    if orig_fn.is_null() {
        return;
    }
    const EXPECT: [u8; 12] = [
        0x0F, 0xB7, 0x42, 0x18, // movzx eax, word ptr [rdx+0x18]
        0x66, 0x0F, 0x6E, 0xC0, // movd xmm0, eax
        0xF3, 0x0F, 0xE6, 0xC0, // cvtdq2pd xmm0, xmm0
    ];
    let head = slice::from_raw_parts(orig_fn, EXPECT.len());
    if head != EXPECT {
        if warned
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            log_line(&format!(
                "WARN: {tag} ScalabilityManager vtable[3] at {:p} prologue mismatch: {:02X?}",
                orig_fn, head
            ));
        }
        return;
    }
    if hooked
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        orig_slot.store(orig_fn as usize, Ordering::Release);
        let new_bytes = (detour as *const () as usize).to_le_bytes();
        match patch_bytes_in_memory(slot_ptr as *mut u8, &new_bytes) {
            Ok(_) => log_line(&format!(
                "Hooked {tag} ScalabilityManager::updateStreamingTimings vtable[3] at {:p} (orig {:p})",
                slot_ptr, orig_fn
            )),
            Err(e) => {
                hooked.store(false, Ordering::Release);
                log_line(&format!(
                    "ERROR hooking {tag} ScalabilityManager::updateStreamingTimings vtable[3]: {e}"
                ));
            }
        }
    }
}

unsafe fn handle_scal_update_timings(
    tag: &str,
    orig_addr: usize,
    this: *mut u8,
    entry: *const TimingEntry32,
) {
    if orig_addr == 0 {
        return;
    }
    let orig: UpdateStreamingTimingsFn = core::mem::transmute(orig_addr);
    if this.is_null() || entry.is_null() {
        orig(this, entry);
        return;
    }
    let pc_hz = *(this.add(0x1A0) as *const u32);
    let e = &*entry;
    log_line(&format!(
        "{tag}::updateStreamingTimings: ack_hz={} pc_hz={} t0={:.6} t1={:.6} lo={}us hi={}us",
        e.hz,
        pc_hz,
        e.t0,
        e.t1,
        e.vsync_us & 0xFFFF,
        e.vsync_us >> 16
    ));
    if e.hz != 0 && pc_hz != 0 && e.hz != pc_hz {
        let scaled = TimingEntry32 {
            hz: pc_hz,
            _pad0: e._pad0,
            t0: e.t0,
            t1: e.t1,
            vsync_us: scale_packed_vsync_us(e.vsync_us, e.hz, pc_hz),
            _pad1: e._pad1,
        };
        log_line(&format!(
            "{tag}::updateStreamingTimings: SCALED {} -> {} Hz (t0={:.6} [kept], t1={:.6} [kept], lo={}us, hi={}us)",
            e.hz,
            pc_hz,
            scaled.t0,
            scaled.t1,
            scaled.vsync_us & 0xFFFF,
            scaled.vsync_us >> 16
        ));
        orig(this, &scaled);
    } else {
        orig(this, entry);
    }
}

unsafe extern "C" fn detour_scal_v2_update_timings(this: *mut u8, entry: *const TimingEntry32) {
    handle_scal_update_timings(
        "ScalV2",
        ORIG_SCAL_V2_UPDATE_TIMINGS.load(Ordering::Acquire),
        this,
        entry,
    );
}

unsafe extern "C" fn detour_scal_v3_update_timings(this: *mut u8, entry: *const TimingEntry32) {
    handle_scal_update_timings(
        "ScalV3",
        ORIG_SCAL_V3_UPDATE_TIMINGS.load(Ordering::Acquire),
        this,
        entry,
    );
}

unsafe extern "C" fn detour_scal_v3(this: *mut u8, rates_span: *const RateSpan, hmd_desc: *const u8) {
    maybe_hook_scal_vtable(
        "ScalV3",
        this,
        &SCAL_V3_VTABLE_HOOKED,
        &SCAL_V3_VTABLE_WARNED,
        &ORIG_SCAL_V3_UPDATE_TIMINGS,
        detour_scal_v3_update_timings,
    );
    handle_scalability_init(
        "ScalV3",
        ORIG_SCAL_V3.load(Ordering::Acquire),
        this,
        rates_span,
        hmd_desc,
    );
}

unsafe fn handle_find_timing(
    slot: usize,
    ctx: *const FindCtx,
    out_reader: *mut CapnpStructReader,
) -> *mut CapnpStructReader {
    let orig_addr = ORIG_FIND[slot].load(Ordering::Acquire);
    let orig: FindTimingFn = core::mem::transmute(orig_addr);
    let res = orig(ctx, out_reader);

    if ctx.is_null() || res.is_null() {
        return res;
    }
    let handler = (*ctx).handler;
    if handler.is_null() {
        return res;
    }
    let hz_off = HZ_OFF[slot].load(Ordering::Acquire);
    let has_off = HAS_HZ_OFF[slot].load(Ordering::Acquire);
    if hz_off == 0 || has_off == 0 {
        return res;
    }
    if *handler.add(has_off) == 0 {
        return res;
    }
    let requested_hz = *(handler.add(hz_off) as *const u32);
    if !(45..=240).contains(&requested_hz) {
        return res;
    }

    let reader = &*res;
    if reader.data_size_bits < 32 || reader.data.is_null() {
        return res;
    }
    let found_hz = *(reader.data as *const u32);
    if found_hz == requested_hz {
        log_line(&format!("Capnp[{slot}]: matched native {found_hz} Hz"));
        return res;
    }

    let synth_hz = LAST_SYNTH_HZ.load(Ordering::Acquire);
    if requested_hz < found_hz && requested_hz != synth_hz {
        log_line(&format!(
            "Capnp[{slot}]: skipped downgrade {found_hz} Hz -> {requested_hz} Hz (synth_hz={synth_hz})"
        ));
        return res;
    }

    if !is_read_write_ptr(reader.data, 4) {
        log_line(&format!(
            "Capnp[{slot}]: cannot patch {found_hz} -> {requested_hz} Hz (CapnProto data page not writable)"
        ));
        return res;
    }

    let vsync_ptr = resolve_capnp_vsync_ptr(reader);
    let orig_vsync_us = vsync_ptr.map(|p| ptr::read(p)).unwrap_or(0);
    let scaled_vsync_us = scale_packed_vsync_us(orig_vsync_us, found_hz, requested_hz);

    restore_pending_if_any(&format!("Capnp[{slot}]"));
    ptr::write(reader.data as *mut u32, requested_hz);
    if let Some(vptr) = vsync_ptr {
        ptr::write(vptr, scaled_vsync_us);
    }

    PENDING_RESTORE.with(|cell| {
        *cell.borrow_mut() = Some(PendingRestore {
            data_ptr: reader.data as *mut u32,
            orig_hz: found_hz,
            vsync_ptr,
            orig_vsync_us,
        });
    });

    log_line(&format!(
        "Capnp[{slot}]: SYNTHESIZED {found_hz} Hz -> {requested_hz} Hz (vsync_us 0x{orig_vsync_us:08X} -> 0x{scaled_vsync_us:08X})"
    ));

    res
}

unsafe fn handle_build_refresh(slot: usize, handler: *mut u8, arg2: *const u8) -> u8 {
    restore_pending_if_any(&format!("Build[{slot}]-pre"));
    let orig_addr = ORIG_BUILD[slot].load(Ordering::Acquire);
    let orig: BuildRefreshFn = core::mem::transmute(orig_addr);
    let ret = orig(handler, arg2);
    restore_pending_if_any(&format!("Build[{slot}]-post"));
    ret
}

unsafe extern "C" fn detour_find_0(
    ctx: *const FindCtx,
    out_reader: *mut CapnpStructReader,
) -> *mut CapnpStructReader {
    handle_find_timing(0, ctx, out_reader)
}

unsafe extern "C" fn detour_find_1(
    ctx: *const FindCtx,
    out_reader: *mut CapnpStructReader,
) -> *mut CapnpStructReader {
    handle_find_timing(1, ctx, out_reader)
}

unsafe extern "C" fn detour_build_0(handler: *mut u8, arg2: *const u8) -> u8 {
    handle_build_refresh(0, handler, arg2)
}

unsafe extern "C" fn detour_build_1(handler: *mut u8, arg2: *const u8) -> u8 {
    handle_build_refresh(1, handler, arg2)
}

#[no_mangle]
extern "C" fn v2_spoof_invite_hz(wire_hz: u32) -> u32 {
    let synth_hz = LAST_SYNTH_HZ.load(Ordering::Acquire);
    let native_hz = LAST_BEST_NATIVE_HZ.load(Ordering::Acquire);
    if wire_hz != 0
        && synth_hz != 0
        && wire_hz == synth_hz
        && native_hz > 0
        && native_hz != wire_hz
    {
        log_line(&format!(
            "V2InviteOk: SPOOFED wire InviteOk.refreshRate {wire_hz} -> {native_hz} Hz (PC stays at {wire_hz} Hz)"
        ));
        return native_hz;
    }
    log_line(&format!(
        "V2InviteOk: wire_hz={wire_hz} (synth_hz={synth_hz}, native_hz={native_hz})"
    ));
    wire_hz
}

#[cfg(target_arch = "x86_64")]
extern "C" {
    fn v2_invite_ok_hz_stub();
}

#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".global v2_invite_ok_hz_stub",
    "v2_invite_ok_hz_stub:",
    "mov ecx, dword ptr [rax]",
    "pushfq",
    "push rax",
    "push rdx",
    "push r8",
    "push r9",
    "push r10",
    "push r11",
    "mov r11, rsp",
    "and rsp, -16",
    "sub rsp, 0x30",
    "mov qword ptr [rsp+0x20], r11",
    "call {spoof_fn}",
    "mov ecx, eax",
    "mov rsp, qword ptr [rsp+0x20]",
    "pop r11",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rdx",
    "pop rax",
    "popfq",
    "mov dword ptr [rbx+0x2C], ecx",
    "mov rax, qword ptr [rbp+0x1F8]",
    "mov ecx, dword ptr [rax+0x1BC]",
    "mov dword ptr [rbx+0x30], ecx",
    "jmp qword ptr [rip + {resume}]",
    spoof_fn = sym v2_spoof_invite_hz,
    resume = sym V2_INVITE_OK_RESUME,
);

unsafe fn hook_remote_headset_v2(base: *mut u8) -> Result<(), String> {
    let sec = find_text_section_in_module(base)?;
    let text_ptr = base.add(sec.offset);
    let text = slice::from_raw_parts(text_ptr, sec.size);

    let scal_hits = find_scalability_init_display(text);
    if scal_hits.len() != 1 {
        return Err(format!(
            "RemoteHeadset.dll: expected 1 ScalabilityManager site, found {}",
            scal_hits.len()
        ));
    }
    let scal_target = text_ptr.add(scal_hits[0]);
    let scal_tramp = install_detour(scal_target, 15, detour_scal_v2 as *const u8)?;
    ORIG_SCAL_V2.store(scal_tramp as usize, Ordering::Release);
    log_line(&format!(
        "Hooked RemoteHeadset.dll ScalabilityManager::initializeDisplayParams at {:p} (tramp {:p})",
        scal_target, scal_tramp
    ));

    let capnp_sites = find_capnp_timing_sites(text);
    if capnp_sites.len() != 2 {
        return Err(format!(
            "RemoteHeadset.dll: expected 2 CapnProto timing sites, found {}",
            capnp_sites.len()
        ));
    }
    let find_detours = [detour_find_0 as *const u8, detour_find_1 as *const u8];
    let build_detours = [detour_build_0 as *const u8, detour_build_1 as *const u8];

    for (slot, site) in capnp_sites.iter().enumerate() {
        let je_ptr = text_ptr.add(site.je_crash_off);
        let orig_je = patch_bytes_in_memory(je_ptr, &[0x74, 0x02])?;
        HZ_OFF[slot].store(site.hz_field_off, Ordering::Release);
        HAS_HZ_OFF[slot].store(site.has_hz_field_off, Ordering::Release);

        let find_target = text_ptr.add(site.find_fn_off);
        let find_tramp = install_detour(find_target, 15, find_detours[slot])?;
        ORIG_FIND[slot].store(find_tramp as usize, Ordering::Release);

        let build_target = text_ptr.add(site.build_fn_off);
        let build_tramp = install_detour(build_target, 18, build_detours[slot])?;
        ORIG_BUILD[slot].store(build_tramp as usize, Ordering::Release);

        log_line(&format!(
            "Hooked RemoteHeadset.dll CapnProto slot {slot}: find={:p} build={:p} je={:p} (orig={orig_je:02X?}) hz_off=0x{:X}",
            find_target, build_target, je_ptr, site.hz_field_off
        ));
    }

    let assert_hits = find_disco_session_did_start_hz_assert(text);
    if assert_hits.len() == 1 {
        let assert_ptr = text_ptr.add(assert_hits[0]);
        let orig_bytes = patch_bytes_in_memory(assert_ptr, &[0x90, 0x90, 0x90, 0x90, 0x90, 0x90])?;
        log_line(&format!(
            "Patched RemoteHeadset.dll sessionDidStart Hz assert at {:p} (orig={orig_bytes:02X?})",
            assert_ptr
        ));
    } else {
        log_line(&format!(
            "WARN: RemoteHeadset.dll sessionDidStart Hz assert expected 1 hit, found {}",
            assert_hits.len()
        ));
    }

    #[cfg(target_arch = "x86_64")]
    {
        let invite_hits = find_v2_configure_invite_ok_refresh_write(text);
        if invite_hits.len() == 1 {
            let invite_target = text_ptr.add(invite_hits[0]);
            V2_INVITE_OK_RESUME.store((invite_target as usize) + 21, Ordering::Release);
            let _ = install_detour(
                invite_target,
                21,
                v2_invite_ok_hz_stub as *const () as *const u8,
            )?;
            log_line(&format!(
                "Hooked RemoteHeadset.dll configureInviteOk InviteOk.refreshRate write at {:p} (resume {:p})",
                invite_target,
                V2_INVITE_OK_RESUME.load(Ordering::Acquire) as *const u8
            ));
        } else {
            log_line(&format!(
                "WARN: RemoteHeadset.dll configureInviteOk refreshRate write expected 1 hit, found {}",
                invite_hits.len()
            ));
        }
    }

    Ok(())
}

unsafe extern "C" fn detour_disco_send_invite_accepted(
    this: *mut u8,
    client_id: u32,
    invite_ok: *mut u8,
    link_flow_session_id: *const u8,
    arg5: *const u8,
    arg6: *const u8,
) {
    let orig_addr = ORIG_DISCO_SEND_INVITE_ACCEPTED.load(Ordering::Acquire);
    if orig_addr == 0 {
        return;
    }
    let orig: SendInviteAcceptedFn = core::mem::transmute(orig_addr);

    if !invite_ok.is_null() && is_read_write_ptr(invite_ok, 0x38) {
        let session_type = *(invite_ok as *const u32);
        let wire_hz_ptr = invite_ok.add(0x2C) as *mut u32;
        let wire_hz = ptr::read(wire_hz_ptr);
        let synth_hz = LAST_SYNTH_HZ.load(Ordering::Acquire);
        let native_hz = LAST_BEST_NATIVE_HZ.load(Ordering::Acquire);

        log_line(&format!(
            "DiscoInviteOk: session_type={session_type} client_id={client_id} wire_hz={wire_hz} (synth_hz={synth_hz}, native_hz={native_hz})"
        ));

        if wire_hz != 0 && synth_hz != 0 && wire_hz == synth_hz && native_hz > 0 && native_hz != wire_hz {
            ptr::write(wire_hz_ptr, native_hz);
            log_line(&format!(
                "DiscoInviteOk: SPOOFED wire InviteOk.refreshRate {wire_hz} -> {native_hz} Hz (PC stays at {wire_hz} Hz)"
            ));
            orig(this, client_id, invite_ok, link_flow_session_id, arg5, arg6);
            ptr::write(wire_hz_ptr, wire_hz);
            return;
        }
    }

    orig(this, client_id, invite_ok, link_flow_session_id, arg5, arg6);
}

unsafe extern "C" fn detour_disco_serialize_encoder_params(
    this: *mut u8,
    out_sret: *mut u8,
    params: *const u8,
) -> *mut u8 {
    let orig_addr = ORIG_DISCO_SERIALIZE_ENCODER_PARAMS.load(Ordering::Acquire);
    if orig_addr == 0 {
        return out_sret;
    }
    let orig: SerializeEncoderParamsFn = core::mem::transmute(orig_addr);

    if !params.is_null() {
        let num_slices = *(params as *const u32);
        let fps = *(params.add(0x1C) as *const u32);
        let encoding_mode = *(params.add(0x4C) as *const u32);
        let synth_hz = LAST_SYNTH_HZ.load(Ordering::Acquire);
        let native_hz = LAST_BEST_NATIVE_HZ.load(Ordering::Acquire);

        log_line(&format!(
            "DiscoEncoderParams: serialize num_slices={num_slices} fps={fps} mode={encoding_mode} (synth_hz={synth_hz}, native_hz={native_hz})"
        ));

        let wire_fps = if native_hz > 0 && native_hz <= 120 {
            native_hz
        } else {
            120
        };
        if fps > 120 || (synth_hz != 0 && fps == synth_hz && wire_fps != fps) {
            let mut patched = IpcEncoderParamsBuf([0u8; 0x70]);
            ptr::copy_nonoverlapping(params, patched.0.as_mut_ptr(), 0x6C);
            ptr::write(patched.0.as_mut_ptr().add(0x1C) as *mut u32, wire_fps);
            log_line(&format!(
                "DiscoEncoderParams: SPOOFED wire IpcEncoderParams.fps {fps} -> {wire_fps} (PC compositor stays at {fps} Hz)"
            ));
            return orig(this, out_sret, patched.0.as_ptr());
        }
    }

    orig(this, out_sret, params)
}

unsafe extern "C" fn detour_disco_send_gpu_channel_create(
    this: *mut u8,
    client_id: u32,
    channel_sp: *const u8,
    config: *mut u8,
) -> u8 {
    let orig_addr = ORIG_DISCO_SEND_GPU_CHANNEL_CREATE.load(Ordering::Acquire);
    if orig_addr == 0 {
        return 0;
    }
    let orig: SendGpuStreamChannelDidCreateFn = core::mem::transmute(orig_addr);

    if !config.is_null() && is_read_write_ptr(config, 0x1E) {
        let width = *(config as *const u32);
        let height = *(config.add(0x04) as *const u32);
        let image_size = *(config.add(0x08) as *const u32);
        let num_slices = *(config.add(0x0C) as *const u32);
        let fps_ptr = config.add(0x18) as *mut u32;
        let fps = ptr::read(fps_ptr);
        let b1c = *(config.add(0x1C));
        let b1d = *(config.add(0x1D));
        let synth_hz = LAST_SYNTH_HZ.load(Ordering::Acquire);
        let native_hz = LAST_BEST_NATIVE_HZ.load(Ordering::Acquire);
        let wire_fps = if native_hz > 0 && native_hz <= 120 {
            native_hz
        } else {
            120
        };

        log_line(&format!(
            "DiscoGpuChannelCreate: client_id={client_id} {width}x{height} imageSize={image_size} numSlices={num_slices} fps={fps} b1c={b1c} b1d={b1d} (synth_hz={synth_hz}, native_hz={native_hz})"
        ));

        if fps > 120 || (synth_hz != 0 && fps == synth_hz && wire_fps != fps) {
            ptr::write(fps_ptr, wire_fps);
            log_line(&format!(
                "DiscoGpuChannelCreate: SPOOFED wire GpuStreamChannelConfig.fps {fps} -> {wire_fps} (PC stays at {fps} Hz)"
            ));
            let ret = orig(this, client_id, channel_sp, config);
            ptr::write(fps_ptr, fps);
            return ret;
        }
    }

    orig(this, client_id, channel_sp, config)
}

unsafe fn hook_remote_headset_v3(base: *mut u8) -> Result<(), String> {
    let sec = find_text_section_in_module(base)?;
    let text_ptr = base.add(sec.offset);
    let text = slice::from_raw_parts(text_ptr, sec.size);

    let scal_hits = find_scalability_init_display(text);
    if scal_hits.len() != 1 {
        return Err(format!(
            "RemoteHeadsetDisco.dll: expected 1 ScalabilityManager site, found {}",
            scal_hits.len()
        ));
    }
    let scal_target = text_ptr.add(scal_hits[0]);
    let scal_tramp = install_detour(scal_target, 15, detour_scal_v3 as *const u8)?;
    ORIG_SCAL_V3.store(scal_tramp as usize, Ordering::Release);
    log_line(&format!(
        "Hooked RemoteHeadsetDisco.dll ScalabilityManager::initializeDisplayParams at {:p} (tramp {:p})",
        scal_target, scal_tramp
    ));

    let send_hits = find_disco_send_invite_accepted(text);
    if send_hits.len() != 1 {
        return Err(format!(
            "RemoteHeadsetDisco.dll: expected 1 sendSessionInviteAccepted site, found {}",
            send_hits.len()
        ));
    }
    let send_target = text_ptr.add(send_hits[0]);
    let send_tramp = install_detour(send_target, 18, detour_disco_send_invite_accepted as *const u8)?;
    ORIG_DISCO_SEND_INVITE_ACCEPTED.store(send_tramp as usize, Ordering::Release);
    log_line(&format!(
        "Hooked RemoteHeadsetDisco.dll XrsTransportServer::sendSessionInviteAccepted at {:p} (tramp {:p})",
        send_target, send_tramp
    ));

    let assert_hits = find_disco_session_did_start_hz_assert(text);
    if assert_hits.len() != 1 {
        return Err(format!(
            "RemoteHeadsetDisco.dll: expected 1 sessionDidStart Hz assert, found {}",
            assert_hits.len()
        ));
    }
    let assert_ptr = text_ptr.add(assert_hits[0]);
    let orig_bytes = patch_bytes_in_memory(assert_ptr, &[0x90, 0x90, 0x90, 0x90, 0x90, 0x90])?;
    log_line(&format!(
        "Patched RemoteHeadsetDisco.dll sessionDidStart Hz assert at {:p} (orig={orig_bytes:02X?})",
        assert_ptr
    ));

    let fps_cap_hits = find_disco_highwind_fps_cap(text);
    if fps_cap_hits.len() != 1 {
        return Err(format!(
            "RemoteHeadsetDisco.dll: expected 1 highwind.ripc fps cap, found {}",
            fps_cap_hits.len()
        ));
    }
    let fps_cap_ptr = text_ptr.add(fps_cap_hits[0]);
    let orig_fps = patch_bytes_in_memory(fps_cap_ptr, &[0xEB, 0x5C])?;
    log_line(&format!(
        "Patched RemoteHeadsetDisco.dll highwind.ripc fps [1,120] cap at {:p} (orig={orig_fps:02X?})",
        fps_cap_ptr
    ));

    let ser_hits = find_disco_serialize_encoder_params(text);
    if ser_hits.len() != 1 {
        return Err(format!(
            "RemoteHeadsetDisco.dll: expected 1 IpcEncoderParamsMemcopyParser::serialize site, found {}",
            ser_hits.len()
        ));
    }
    let ser_target = text_ptr.add(ser_hits[0]);
    let ser_tramp = install_detour(
        ser_target,
        17,
        detour_disco_serialize_encoder_params as *const u8,
    )?;
    ORIG_DISCO_SERIALIZE_ENCODER_PARAMS.store(ser_tramp as usize, Ordering::Release);
    log_line(&format!(
        "Hooked RemoteHeadsetDisco.dll IpcEncoderParamsMemcopyParser::serialize at {:p} (tramp {:p})",
        ser_target, ser_tramp
    ));

    let gpu_create_hits = find_disco_send_gpu_stream_channel_did_create(text);
    if gpu_create_hits.len() != 1 {
        return Err(format!(
            "RemoteHeadsetDisco.dll: expected 1 sendGpuStreamChannelDidCreate site, found {}",
            gpu_create_hits.len()
        ));
    }
    let gpu_create_target = text_ptr.add(gpu_create_hits[0]);
    let gpu_create_tramp = install_detour(
        gpu_create_target,
        20,
        detour_disco_send_gpu_channel_create as *const u8,
    )?;
    ORIG_DISCO_SEND_GPU_CHANNEL_CREATE.store(gpu_create_tramp as usize, Ordering::Release);
    log_line(&format!(
        "Hooked RemoteHeadsetDisco.dll XrsTransportServer::sendGpuStreamChannelDidCreate at {:p} (tramp {:p})",
        gpu_create_target, gpu_create_tramp
    ));
    Ok(())
}

fn install_all_hooks() {
    log_line("ovr_timing_hook.dll attached; searching for RemoteHeadset modules...");
    let v2_name = wide_z("RemoteHeadset.dll");
    let v3_name = wide_z("RemoteHeadsetDisco.dll");
    let mut v2_done = false;
    let mut v3_done = false;

    for _ in 0..60 {
        unsafe {
            if !v2_done {
                let h = GetModuleHandleW(v2_name.as_ptr());
                if h != 0 as HMODULE {
                    match hook_remote_headset_v2(h as *mut u8) {
                        Ok(()) => v2_done = true,
                        Err(e) => {
                            log_line(&format!("ERROR hooking RemoteHeadset.dll: {e}"));
                            v2_done = true;
                        }
                    }
                }
            }
            if !v3_done {
                let h = GetModuleHandleW(v3_name.as_ptr());
                if h != 0 as HMODULE {
                    match hook_remote_headset_v3(h as *mut u8) {
                        Ok(()) => v3_done = true,
                        Err(e) => {
                            log_line(&format!("ERROR hooking RemoteHeadsetDisco.dll: {e}"));
                            v3_done = true;
                        }
                    }
                }
            }
        }
        if v2_done && v3_done {
            break;
        }
        thread::sleep(Duration::from_millis(250));
    }

    log_line(&format!(
        "Initialization finished (RemoteHeadset.dll={v2_done}, RemoteHeadsetDisco.dll={v3_done})."
    ));
}

#[no_mangle]
pub extern "system" fn DllMain(hinst: HMODULE, reason: u32, _reserved: *mut core::ffi::c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        DLL_MODULE.store(hinst as usize, Ordering::Release);
        unsafe {
            DisableThreadLibraryCalls(hinst);
        }
        let _ = thread::spawn(install_all_hooks);
    }
    let _ = CloseHandle;
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_adb_path_and_quest_serial() {
        let sample = r#"{
  "extraRates": [72, 90, 104],
  "adbPath": "D:\\platform-tools\\adb.exe",
  "activeHz": 207
}"#;
        assert_eq!(
            extract_json_string_field(sample, "adbPath").as_deref(),
            Some(r"D:\platform-tools\adb.exe")
        );
        let devs = "List of devices attached\n\
            PHONE1 device product:pixel device:sailfish\n\
            1PASH9 device product:vr_monterey device:monterey\n";
        assert_eq!(parse_preferred_quest_serial(devs).as_deref(), Some("1PASH9"));
        let devs_q3 = "List of devices attached\n\
            2G0YC1 device product:eureka device:eureka\n";
        assert_eq!(parse_preferred_quest_serial(devs_q3).as_deref(), Some("2G0YC1"));
        let devs_qp = "List of devices attached\n\
            2G0YC2 device product:seacliff device:seacliff\n";
        assert_eq!(parse_preferred_quest_serial(devs_qp).as_deref(), Some("2G0YC2"));
    }

    #[test]
    fn adb_sync_cmd_handles_all_three_headsets_and_scaling() {
        let cmd_207 = build_adb_sync_shell_cmd(207, false);
        assert!(cmd_207.contains("monterey"));
        assert!(cmd_207.contains("seacliff"));
        assert!(cmd_207.contains("eureka"));
        assert!(cmd_207.contains("forceDisplayScaling 0"));
        assert!(cmd_207.contains("debug.oculus.refreshRate 207"));

        let cmd_120 = build_adb_sync_shell_cmd(120, false);
        assert!(cmd_120.contains("RESET:$DEV:120:0"));
        assert!(cmd_120.contains("setprop debug.oculus.forceDisplayScaling 0"));

        let cmd_240 = build_adb_sync_shell_cmd(240, true);
        assert!(cmd_240.contains("NEED=1;"));
        assert!(cmd_240.contains("forceDisplayScaling 1"));
        assert!(cmd_240.contains("settings put system peak_refresh_rate 240"));
    }

    #[test]
    fn v2_spoof_invite_hz_only_spoofs_active_synth_rate() {
        LAST_BEST_NATIVE_HZ.store(120, Ordering::Release);
        LAST_SYNTH_HZ.store(0, Ordering::Release);
        assert_eq!(v2_spoof_invite_hz(120), 120);
        assert_eq!(v2_spoof_invite_hz(200), 200);

        LAST_SYNTH_HZ.store(200, Ordering::Release);
        assert_eq!(v2_spoof_invite_hz(200), 120);
        assert_eq!(v2_spoof_invite_hz(120), 120);
        assert_eq!(v2_spoof_invite_hz(165), 165);
    }
}
