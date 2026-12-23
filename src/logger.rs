use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::asar::read_ui_hook_config;
use crate::config::{APP_TITLE, APP_VERSION};
use crate::diagnostics::{
    collect_recent_service_and_client_excerpts, diagnose_latest_log, format_diagnose_report,
};
use crate::ops::get_full_status;
use crate::win32::{find_oculus_base, get_oculus_local_dir, is_admin};

const MAX_APP_LOG_BYTES: u64 = 256 * 1024;
const TRIM_APP_LOG_BYTES: usize = 128 * 1024;

static LOG_LOCK: Mutex<()> = Mutex::new(());

pub fn app_log_path() -> PathBuf {
    get_oculus_local_dir().join("unlinked.log")
}

pub fn hook_log_path() -> PathBuf {
    get_oculus_local_dir().join("unlinked_hook.log")
}

/// Converts Unix seconds into UTC `(display, compact)` strings:
/// `("YYYY-MM-DD HH:MM:SS", "YYYYMMDD_HHMMSS")`.
pub fn format_utc_timestamp_from_secs(secs: u64) -> (String, String) {
    let days = (secs / 86_400) as i64;
    let day_secs = secs % 86_400;
    let hour = day_secs / 3_600;
    let minute = (day_secs % 3_600) / 60;
    let second = day_secs % 60;

    // Howard Hinnant's civil_from_days algorithm (Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if month <= 2 { 1 } else { 0 };

    let display = format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}");
    let compact = format!("{year:04}{month:02}{day:02}_{hour:02}{minute:02}{second:02}");
    (display, compact)
}

pub fn format_utc_timestamp(t: SystemTime) -> (String, String) {
    let secs = t
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_utc_timestamp_from_secs(secs)
}

fn log_event_to(path: &Path, category: &str, message: &str) {
    let _guard = LOG_LOCK.lock().ok();
    if let Ok(meta) = fs::metadata(path) {
        if meta.len() > MAX_APP_LOG_BYTES {
            if let Ok(bytes) = fs::read(path) {
                let keep_start = bytes.len().saturating_sub(TRIM_APP_LOG_BYTES);
                // Advance to next newline to keep lines intact.
                let start = bytes[keep_start..]
                    .iter()
                    .position(|&b| b == b'\n')
                    .map(|p| keep_start + p + 1)
                    .unwrap_or(keep_start);
                let _ = fs::write(path, &bytes[start..]);
            }
        }
    }
    let (ts, _) = format_utc_timestamp(SystemTime::now());
    let single_line = message.replace(['\r', '\n'], " ");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "[{ts}Z] [{category}] {single_line}");
    }
}

pub fn log_event(category: &str, message: &str) {
    log_event_to(&app_log_path(), category, message);
}

pub fn log_lines(category: &str, lines: &[String]) {
    for line in lines {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            log_event(category, trimmed);
        }
    }
}

pub fn redact_username_for(text: &str, username: &str) -> String {
    let user = username.trim();
    if user.is_empty() {
        return text.to_string();
    }
    let mut out = text.to_string();
    for (needle, replacement) in [
        (format!(r"\Users\{user}"), r"\Users\<USER>".to_string()),
        (format!(r"\\Users\\{user}"), r"\\Users\\<USER>".to_string()),
        (format!("/Users/{user}"), "/Users/<USER>".to_string()),
    ] {
        let needle_lower = needle.to_ascii_lowercase();
        let mut result = String::with_capacity(out.len());
        let mut pos = 0usize;
        let out_lower = out.to_ascii_lowercase();
        while let Some(rel) = out_lower[pos..].find(&needle_lower) {
            let start = pos + rel;
            let end = start + needle.len();
            let boundary_ok = out[end..]
                .chars()
                .next()
                .map(|c| matches!(c, '\\' | '/' | ' ' | '\t' | '\r' | '\n' | '"' | '\'' | ',' | ';' | ')' | ']' | ':' | '}'))
                .unwrap_or(true);
            result.push_str(&out[pos..start]);
            if boundary_ok {
                result.push_str(&replacement);
            } else {
                result.push_str(&out[start..end]);
            }
            pos = end;
        }
        result.push_str(&out[pos..]);
        out = result;
    }
    out
}

pub fn redact_usernames(text: &str, names: &[&str]) -> String {
    let mut seen: Vec<String> = Vec::new();
    let mut out = text.to_string();
    for &raw in names {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if seen.iter().any(|s| s == &lower) {
            continue;
        }
        seen.push(lower);
        out = redact_username_for(&out, trimmed);
    }
    out
}

pub fn redact_username(text: &str) -> String {
    let mut owned: Vec<String> = Vec::new();
    if let Ok(u) = env::var("USERNAME") {
        owned.push(u);
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        if let Some(name) = Path::new(&profile).file_name().and_then(|s| s.to_str()) {
            owned.push(name.to_string());
        }
    }
    let refs: Vec<&str> = owned.iter().map(|s| s.as_str()).collect();
    redact_usernames(text, &refs)
}

fn read_tail_lines(path: &Path, max_lines: usize) -> Vec<String> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].to_vec()
}

pub fn build_support_log(asar_path: &Path, adb_path: Option<&str>) -> String {
    let (ts, _) = format_utc_timestamp(SystemTime::now());
    let status = get_full_status(asar_path, adb_path);
    let diag = diagnose_latest_log();
    let excerpts = collect_recent_service_and_client_excerpts();
    let hook_cfg = read_ui_hook_config();
    let oculus_env = env::var("OculusBase").unwrap_or_else(|_| "(unset)".to_string());
    let detected_base = find_oculus_base()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "(not found)".to_string());
    let opt_u32 = |v: Option<u32>| v.map(|x| x.to_string()).unwrap_or_else(|| "None".to_string());
    let opt_u64 = |v: Option<u64>| v.map(|x| x.to_string()).unwrap_or_else(|| "None".to_string());
    let opt_bool = |v: Option<bool>| match v {
        Some(true) => "true",
        Some(false) => "false",
        None => "unknown",
    };

    let mut out = Vec::new();
    out.push(format!("=== {APP_TITLE} v{APP_VERSION} Support Log ==="));
    out.push(format!("Generated (UTC): {ts}Z"));
    out.push(format!("Elevated (admin): {}", is_admin()));
    out.push(format!("Patch installed: {}", status.patch_installed));
    out.push(format!("OVRService state: {}", status.ovr_service));
    out.push(format!("OculusBase env: {oculus_env}"));
    out.push(format!("Detected Oculus base: {detected_base}"));
    out.push(format!(
        "HKCU\\Software\\Oculus\\RemoteHeadset: RefreshRate={}, BitrateMbps={}, DBR={}, DBRMax={}, EncodeWidth={}, HEVC={}, NumSlices={}",
        opt_u32(status.registry.refresh_rate),
        opt_u32(status.registry.bitrate_mbps),
        opt_u32(status.registry.dbr),
        opt_u32(status.registry.dbr_max),
        opt_u32(status.registry.encode_width),
        opt_u32(status.registry.hevc),
        opt_u32(status.registry.num_slices),
    ));
    out.push(format!(
        "HKLM\\Software\\Oculus\\AswDisabled: {}",
        opt_u32(status.asw_disabled)
    ));

    out.push(String::new());
    out.push("=== Meta Horizon Client app.asar ===".to_string());
    out.push(format!("Path: {}", status.asar.path));
    out.push(format!(
        "Exists: {} | Backup exists: {} | Version: {} | {}/{} patched, {} pending, {} unknown",
        status.asar.exists,
        status.asar.backup_exists,
        status.asar.version,
        status.asar.patched,
        status.asar.total,
        status.asar.pending,
        status.asar.unknown
    ));
    if let Some(err) = &status.asar.error {
        out.push(format!("Error: {err}"));
    }
    for (state, detail) in &status.asar.details {
        out.push(format!("  [{state}] {detail}"));
    }

    out.push(String::new());
    out.push("=== UI Hook Files ===".to_string());
    let hook_js_path = PathBuf::from(&hook_cfg.hook_path);
    let hook_js_size = fs::metadata(&hook_js_path).map(|m| m.len()).ok();
    out.push(format!(
        "meta_link_hz_hook.js: exists={}, size={} bytes ({})",
        hook_cfg.hook_exists,
        opt_u64(hook_js_size),
        hook_cfg.hook_path
    ));
    out.push(format!("meta_link_hz_config.json ({}):", hook_cfg.config_path));
    match fs::read_to_string(&hook_cfg.config_path) {
        Ok(raw) => out.push(raw.trim_end().to_string()),
        Err(e) => out.push(format!("  (unreadable: {e})")),
    }

    out.push(String::new());
    out.push("=== ADB Headset Status ===".to_string());
    let a = &status.adb;
    out.push(format!("adb_found: {}", a.adb_found));
    out.push(format!("adb_path: {}", a.adb_path.as_deref().unwrap_or("None")));
    out.push(format!("connected: {}", a.connected));
    out.push(format!("supported: {}", a.supported));
    out.push(format!("device_code: {}", a.device_code.as_deref().unwrap_or("None")));
    out.push(format!("device_name: {}", a.device_name.as_deref().unwrap_or("None")));
    out.push(format!("panel_max_fps: {}", opt_u32(a.panel_max_fps)));
    out.push(format!("xrs_hmdconfig_size: {}", opt_u64(a.xrs_hmdconfig_size)));
    out.push(format!("retimed_boot_detected: {}", opt_bool(a.retimed_boot_detected)));
    out.push(format!("q1_boot_kind: {:?}", a.q1_boot_kind));
    out.push(format!("timing_module_installed: {}", opt_bool(a.timing_module_installed)));
    out.push(format!("timing_module_pending_reboot: {}", a.timing_module_pending_reboot));
    out.push(format!("root_available: {} (method: {:?})", a.root_available, a.root_method));
    out.push(format!("magisk_path: {}", a.magisk_path.as_deref().unwrap_or("None")));
    out.push(format!("oc_module: {}", a.oc_module.as_deref().unwrap_or("None")));
    out.push(format!(
        "refresh_rate: {} | all_refresh_rates: {} | sf_refresh_rate: {}",
        if a.refresh_rate.is_empty() { "(unset)" } else { &a.refresh_rate },
        if a.all_refresh_rates.is_empty() { "(unset)" } else { &a.all_refresh_rates },
        if a.sf_refresh_rate.is_empty() { "(unset)" } else { &a.sf_refresh_rate },
    ));
    out.push(format!(
        "verified_boot_state: {}",
        if a.verified_boot_state.is_empty() { "(unset)" } else { &a.verified_boot_state }
    ));
    if let Some(err) = &a.error {
        out.push(format!("error: {err}"));
    }

    out.push(String::new());
    out.push("=== Diagnostics Summary ===".to_string());
    out.push(format_diagnose_report(&diag));
    out.push(format!(
        "Timing abort rates (last 5 Service logs): {:?} (latest file: {})",
        excerpts.timing_abort_rates,
        if excerpts.timing_abort_file.is_empty() {
            "(none)"
        } else {
            &excerpts.timing_abort_file
        }
    ));

    out.push(String::new());
    out.push("=== OVRServerBreakpad Crash Dumps (newest 10) ===".to_string());
    if excerpts.crash_dumps.is_empty() {
        out.push("  (none)".to_string());
    } else {
        for d in &excerpts.crash_dumps {
            out.push(format!("  {d}"));
        }
    }

    out.push(String::new());
    out.push("=== Recent Service Logs (newest 6) ===".to_string());
    if excerpts.service_files_summary.is_empty() {
        out.push("  (none)".to_string());
    } else {
        for s in &excerpts.service_files_summary {
            out.push(format!("  {s}"));
        }
    }

    out.push(String::new());
    out.push("=== Raw Service Log Tails (last 35 lines of newest 2 non-empty logs) ===".to_string());
    if excerpts.service_raw_tails.is_empty() {
        out.push("  (none)".to_string());
    } else {
        for (fname, lines) in &excerpts.service_raw_tails {
            out.push(format!("--- {fname} ---"));
            out.extend(lines.iter().cloned());
        }
    }

    out.push(String::new());
    out.push(format!(
        "=== Service Log Excerpt (last 60 matches from {}) ===",
        if excerpts.service_excerpt_file.is_empty() {
            "(none)"
        } else {
            &excerpts.service_excerpt_file
        }
    ));
    if excerpts.service_excerpt.is_empty() {
        out.push("  (no matching lines)".to_string());
    } else {
        for line in &excerpts.service_excerpt {
            out.push(line.clone());
        }
    }

    out.push(String::new());
    out.push(format!(
        "=== Client Log Tail (last 30 lines from {}) ===",
        if excerpts.client_tail_file.is_empty() {
            "(none)"
        } else {
            &excerpts.client_tail_file
        }
    ));
    if excerpts.client_tail.is_empty() {
        out.push("  (none)".to_string());
    } else {
        for line in &excerpts.client_tail {
            out.push(line.clone());
        }
    }

    out.push(String::new());
    out.push("=== unlinked.log (last 100 lines) ===".to_string());
    let app_tail = read_tail_lines(&app_log_path(), 100);
    if app_tail.is_empty() {
        out.push("  (empty or missing)".to_string());
    } else {
        out.extend(app_tail);
    }

    out.push(String::new());
    out.push("=== unlinked_hook.log (last 100 lines) ===".to_string());
    let hook_tail = read_tail_lines(&hook_log_path(), 100);
    if hook_tail.is_empty() {
        out.push("  (empty or missing)".to_string());
    } else {
        out.extend(hook_tail);
    }

    redact_username(&out.join("\n"))
}

pub fn export_support_log(
    asar_path: &Path,
    adb_path: Option<&str>,
    out_override: Option<&Path>,
) -> Result<PathBuf, String> {
    let content = build_support_log(asar_path, adb_path);
    let (_, compact_ts) = format_utc_timestamp(SystemTime::now());
    let filename = format!("UnLinked_Support_Log_{compact_ts}.txt");

    let target = if let Some(explicit) = out_override {
        if let Some(parent) = explicit.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        fs::write(explicit, &content)
            .map_err(|e| format!("Failed to write support log to {}: {e}", explicit.display()))?;
        explicit.to_path_buf()
    } else {
        let mut written: Option<PathBuf> = None;
        if let Some(profile) = env::var_os("USERPROFILE") {
            let desktop = PathBuf::from(profile).join("Desktop");
            if desktop.is_dir() {
                let p = desktop.join(&filename);
                if fs::write(&p, &content).is_ok() {
                    written = Some(p);
                }
            }
        }
        if let Some(p) = written {
            p
        } else {
            let fallback = get_oculus_local_dir().join(&filename);
            fs::write(&fallback, &content).map_err(|e| {
                format!(
                    "Failed to write support log to {}: {e}",
                    fallback.display()
                )
            })?;
            fallback
        }
    };

    log_event(
        "EXPORT",
        &format!("Saved support log to {}", target.display()),
    );
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_utc_timestamp_accurately() {
        assert_eq!(
            format_utc_timestamp_from_secs(0),
            ("1970-01-01 00:00:00".to_string(), "19700101_000000".to_string())
        );
        // 2026-12-20 01:22:56 UTC
        assert_eq!(
            format_utc_timestamp_from_secs(1_797_729_776),
            ("2026-12-20 01:22:56".to_string(), "20261220_012256".to_string())
        );
    }

    #[test]
    fn redacts_username_case_insensitively() {
        let sample = r"Path C:\Users\Alice\AppData\Local\Oculus and c:\users\alice\Desktop\log.txt and C:\\Users\\Alice\\AppData and C:\Users\AliceBob\file.txt and /Users/ALICE/test";
        let got = redact_username_for(sample, "Alice");
        assert!(got.contains(r"C:\Users\<USER>\AppData\Local\Oculus"), "{got}");
        assert!(got.contains(r"c:\Users\<USER>\Desktop\log.txt"), "{got}");
        assert!(got.contains(r"C:\\Users\\<USER>\\AppData"), "{got}");
        assert!(got.contains(r"C:\Users\AliceBob\file.txt"), "{got}");
        assert!(got.contains("/Users/<USER>/test"), "{got}");

        let multi = r"C:\Users\marco\AppData\Local\Oculus and C:\\Users\\marco\\Desktop and /Users/michy234/file";
        let got_multi = redact_usernames(multi, &["michy234", "marco", "MARCO"]);
        assert_eq!(
            got_multi,
            r"C:\Users\<USER>\AppData\Local\Oculus and C:\\Users\\<USER>\\Desktop and /Users/<USER>/file"
        );
    }

    #[test]
    fn trims_app_log_when_over_limit() {
        let tmp = env::temp_dir().join(format!(
            "unlinked_logger_trim_test_{}.log",
            std::process::id()
        ));
        let seed = "x".repeat(260 * 1024) + "\n";
        fs::write(&tmp, seed).expect("seed temp log");
        log_event_to(&tmp, "TEST", "after trim");
        let after = fs::read_to_string(&tmp).expect("read trimmed log");
        let _ = fs::remove_file(&tmp);
        assert!(after.len() < 150 * 1024, "expected trimmed size, got {}", after.len());
        assert!(after.contains("[TEST] after trim"));
    }
}
