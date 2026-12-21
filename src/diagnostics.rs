use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use crate::win32::get_oculus_local_dir;

#[derive(Debug, Clone, Serialize)]
pub struct TelemetryWindow {
    pub hmd: String,
    pub fps: u32,
    pub budget_ms: f64,
    pub codec: String,
    pub encode_res: String,
    pub bitrate_mbps_p50: f64,
    pub bitrate_mbps_max: u32,
    pub encode_p50_ms: f64,
    pub encode_p95_ms: f64,
    pub transfer_p50_ms: f64,
    pub transfer_p95_ms: f64,
    pub decode_p50_ms: f64,
    pub decode_p75_ms: f64,
    pub decode_p95_ms: f64,
    pub glitches_high_bitrate: u32,
    pub encoder_backups: u32,
    pub lost_pc_presented_frames: u32,
    pub num_completed_frames: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiagnoseReport {
    pub found: bool,
    pub error: Option<String>,
    pub log_path: String,
    pub sessions: Vec<String>,
    pub encoder_backup_drops: usize,
    pub timing_abort_rates: Vec<u32>,
    pub recent_crash_dumps: usize,
    pub windows: Vec<TelemetryWindow>,
    pub findings: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct LogExcerpts {
    pub timing_abort_rates: Vec<u32>,
    pub timing_abort_file: String,
    pub crash_dumps: Vec<String>,
    pub service_files_summary: Vec<String>,
    pub service_raw_tails: Vec<(String, Vec<String>)>,
    pub service_excerpt: Vec<String>,
    pub service_excerpt_file: String,
    pub client_tail: Vec<String>,
    pub client_tail_file: String,
}

fn read_file_lossy(path: &PathBuf) -> Option<String> {
    fs::read(path)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn parse_kv_fields(line: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(idx) = line.find("fields={") else {
        return map;
    };
    let body = line[idx + 8..].trim_end().trim_end_matches('}');
    for part in body.split(", ") {
        if let Some((k, v)) = part.split_once('=') {
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    map
}

fn parse_f64(map: &HashMap<String, String>, key: &str) -> f64 {
    map.get(key)
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0)
}

fn parse_u32(map: &HashMap<String, String>, key: &str) -> u32 {
    parse_f64(map, key).max(0.0) as u32
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

pub fn extract_timing_abort_rates(text: &str) -> Vec<u32> {
    let marker = "No timing info for ";
    let mut rates = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = text[pos..].find(marker) {
        let start = pos + rel + marker.len();
        let digits: String = text[start..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(r) = digits.parse::<u32>() {
            if !rates.contains(&r) {
                rates.push(r);
            }
        }
        pos = start;
    }
    rates
}

pub fn analyze_log_text(log_path: &str, text: &str, latest_timing_errors: &[u32], latest_log_name: &str) -> DiagnoseReport {
    let mut sessions = Vec::new();
    let mut encoder_backup_drops = 0usize;
    let mut windows = Vec::new();

    for line in text.lines() {
        if line.contains("Starting streaming session using") {
            sessions.push(line.trim().to_string());
        } else if line.contains("dropped due to encoder backup")
            && !line.contains("oculus_application_framework_error")
        {
            encoder_backup_drops += 1;
        } else if line.contains("event=oculus_pc_xrs_stats_event") {
            let kv = parse_kv_fields(line);
            if kv.contains_key("num_completed_frames") {
                let fps = parse_u32(&kv, "fps");
                let budget_ms = if fps > 0 { 1000.0 / (fps as f64) } else { 0.0 };
                let w = kv.get("encode_width").map(|s| s.as_str()).unwrap_or("?");
                let h = kv.get("encode_height").map(|s| s.as_str()).unwrap_or("?");
                windows.push(TelemetryWindow {
                    hmd: kv.get("connected_hmd_type").cloned().unwrap_or_else(|| "?".to_string()),
                    fps,
                    budget_ms: round2(budget_ms),
                    codec: kv.get("codec").cloned().unwrap_or_else(|| "?".to_string()),
                    encode_res: format!("{w}x{h}"),
                    bitrate_mbps_p50: round1(parse_f64(&kv, "dynamic_bitrate_mbps_p50")),
                    bitrate_mbps_max: parse_u32(&kv, "encode-bitrate-mbps-max"),
                    encode_p50_ms: round2(parse_f64(&kv, "encode_duration_seconds_p50") * 1000.0),
                    encode_p95_ms: round2(parse_f64(&kv, "encode_duration_seconds_p95") * 1000.0),
                    transfer_p50_ms: round2(parse_f64(&kv, "transmission_duration_seconds_p50") * 1000.0),
                    transfer_p95_ms: round2(parse_f64(&kv, "transmission_duration_seconds_p95") * 1000.0),
                    decode_p50_ms: round2(parse_f64(&kv, "decode_duration_seconds_p50") * 1000.0),
                    decode_p75_ms: round2(parse_f64(&kv, "decode_duration_seconds_p75") * 1000.0),
                    decode_p95_ms: round2(parse_f64(&kv, "decode_duration_seconds_p95") * 1000.0),
                    glitches_high_bitrate: parse_u32(&kv, "num_glitches_with_high_bitrate"),
                    encoder_backups: parse_u32(&kv, "encoder_backups"),
                    lost_pc_presented_frames: parse_u32(&kv, "lost_pc_presented_frames"),
                    num_completed_frames: parse_u32(&kv, "num_completed_frames"),
                });
            }
        }
    }

    let mut findings = Vec::new();
    if !latest_timing_errors.is_empty() {
        let rates_str = latest_timing_errors
            .iter()
            .map(|r| r.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        findings.push(format!(
            "TIMING CONFIG MISMATCH: OVRServer aborted with 'No timing info for {rates_str}' (-6100) in {latest_log_name}. If Meta Horizon Link won't launch or bootloops, click 'Link won't launch? Repair' (or run --fix-launch). Before selecting >72 Hz, ensure the headset timing module (q1_link_104hz on Quest 1, qpro_link_oc on Quest Pro) is installed in Magisk and the headset has been rebooted."
        ));
    }

    if let Some(last) = windows.last() {
        let budget = last.budget_ms;
        if budget > 0.0 {
            if last.fps > 170 {
                findings.push(format!(
                    "ABOVE QUEST 3 DECODER CEILING ({} Hz): Quest 3's XR2 Gen 2 hardware video decoder typically starts dropping/ghosting frames above ~165-170 Hz ({:.2} ms budget). Switching back to 165 Hz with 3104-3664 Encode Width and 150-250 Mbps is recommended.",
                    last.fps, budget
                ));
            }
            if last.decode_p75_ms > budget || last.decode_p95_ms > budget {
                findings.push(format!(
                    "DECODER BOTTLENECK: Quest 3 decode ({:.2} ms p75 / {:.2} ms p95) exceeds {} Hz budget ({:.2} ms). Lower Bitrate (150-250 Mbps) or Encode Width (3104) and ensure 5-slice H.264 is active.",
                    last.decode_p75_ms, last.decode_p95_ms, last.fps, budget
                ));
            }
            if last.encode_p95_ms > budget {
                findings.push(format!(
                    "ENCODER BOTTLENECK: NVENC p95={:.2} ms exceeds frame budget ({:.2} ms). Lower EncodeWidth.",
                    last.encode_p95_ms, budget
                ));
            }
            if last.glitches_high_bitrate > 35 {
                findings.push(format!(
                    "HIGH-BITRATE GLITCHES: {} events/min at {:.0} Mbps.",
                    last.glitches_high_bitrate, last.bitrate_mbps_p50
                ));
            }
        }
        if findings.is_empty() {
            findings.push(format!(
                "OK: decode p95 ({:.2} ms) and encode p95 ({:.2} ms) are within the {:.2} ms frame budget.",
                last.decode_p95_ms, last.encode_p95_ms, budget
            ));
        }
    } else if findings.is_empty() {
        findings.push("No completed 60s XRStreaming telemetry window found in the latest log.".to_string());
    }

    DiagnoseReport {
        found: true,
        error: None,
        log_path: log_path.to_string(),
        sessions,
        encoder_backup_drops,
        timing_abort_rates: latest_timing_errors.to_vec(),
        recent_crash_dumps: 0,
        windows,
        findings,
    }
}

fn list_sorted_logs(dir: &PathBuf, prefix: &str, suffix: &str) -> Vec<(PathBuf, SystemTime)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
            if name.starts_with(prefix) && name.ends_with(suffix) && p.is_file() {
                let mtime = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                files.push((p, mtime));
            }
        }
    }
    files.sort_by(|a, b| b.1.cmp(&a.1));
    files
}

fn is_breakpad_dump_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".dmp") || lower.ends_with(".dmp.processed")
}

fn collect_breakpad_dumps() -> (usize, Vec<String>) {
    let dump_dir = get_oculus_local_dir().join("OVRServerBreakpad");
    let Ok(entries) = fs::read_dir(&dump_dir) else {
        return (0, Vec::new());
    };
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(7 * 86_400))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let mut dumps: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut recent_count = 0usize;
    for entry in entries.flatten() {
        let p = entry.path();
        let is_dmp = p
            .file_name()
            .and_then(|e| e.to_str())
            .is_some_and(is_breakpad_dump_name);
        if !is_dmp || !p.is_file() {
            continue;
        }
        let meta = entry.metadata().ok();
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let mtime = meta
            .and_then(|m| m.modified().ok())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        if mtime >= cutoff {
            recent_count += 1;
        }
        dumps.push((p, size, mtime));
    }
    dumps.sort_by(|a, b| b.2.cmp(&a.2));
    let formatted = dumps
        .into_iter()
        .take(10)
        .map(|(p, size, mtime)| {
            let name = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown.dmp");
            let age_secs = SystemTime::now()
                .duration_since(mtime)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("{name} ({size} bytes, {age_secs}s ago)")
        })
        .collect();
    (recent_count, formatted)
}

fn scan_recent_timing_aborts(files: &[(PathBuf, SystemTime)], limit: usize) -> (Vec<u32>, String) {
    let mut all_rates = Vec::new();
    let mut first_hit_name = String::new();
    for (cand, _) in files.iter().take(limit) {
        if let Some(txt) = read_file_lossy(cand) {
            let rates = extract_timing_abort_rates(&txt);
            if !rates.is_empty() {
                if first_hit_name.is_empty() {
                    first_hit_name = cand
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Service.txt")
                        .to_string();
                }
                for r in rates {
                    if !all_rates.contains(&r) {
                        all_rates.push(r);
                    }
                }
            }
        }
    }
    (all_rates, first_hit_name)
}

pub fn collect_recent_service_and_client_excerpts() -> LogExcerpts {
    let log_dir = get_oculus_local_dir();
    let service_files = list_sorted_logs(&log_dir, "Service_", ".txt");
    let (timing_abort_rates, timing_abort_file) = scan_recent_timing_aborts(&service_files, 5);
    let (_recent_cnt, crash_dumps) = collect_breakpad_dumps();

    let service_files_summary: Vec<String> = service_files
        .iter()
        .take(6)
        .map(|(p, mtime)| {
            let name = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Service.txt");
            let size = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
            let age_secs = SystemTime::now()
                .duration_since(*mtime)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("{name} ({size} bytes, {age_secs}s ago)")
        })
        .collect();

    let mut service_raw_tails = Vec::new();
    let mut service_excerpt = Vec::new();
    let mut service_excerpt_file = String::new();
    for (cand, _) in service_files.iter().take(5) {
        if let Some(txt) = read_file_lossy(cand) {
            if txt.trim().is_empty() {
                continue;
            }
            let fname = cand
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Service.txt")
                .to_string();
            if service_raw_tails.len() < 2 {
                let mut raw_lines: Vec<String> = txt.lines().map(|l| l.to_string()).collect();
                let start = raw_lines.len().saturating_sub(35);
                service_raw_tails.push((fname.clone(), raw_lines.split_off(start)));
            }
            if service_excerpt_file.is_empty() {
                service_excerpt_file = fname;
                let mut matched: Vec<String> = txt
                    .lines()
                    .filter(|line| {
                        line.contains("{!ERROR!}")
                            || line.contains("No timing info")
                            || line.contains("FPSSettingsController")
                            || line.contains("RenderResolutionController")
                            || line.contains("ScalabilityManager")
                            || line.contains("Starting streaming session")
                            || line.contains("restart_service")
                            || line.contains("RemoteHeadset/RefreshRate")
                            || line.contains("ActiveSession")
                    })
                    .map(|l| l.to_string())
                    .collect();
                let start = matched.len().saturating_sub(60);
                service_excerpt = matched.split_off(start);
            }
            if service_raw_tails.len() >= 2 && !service_excerpt_file.is_empty() {
                break;
            }
        }
    }

    let client_files = list_sorted_logs(&log_dir, "Client_", ".txt");
    let mut client_tail = Vec::new();
    let mut client_tail_file = String::new();
    for (cand, _) in client_files.iter().take(5) {
        if let Some(txt) = read_file_lossy(cand) {
            if txt.trim().is_empty() {
                continue;
            }
            client_tail_file = cand
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Client.txt")
                .to_string();
            let mut lines: Vec<String> = txt.lines().map(|l| l.to_string()).collect();
            let start = lines.len().saturating_sub(30);
            client_tail = lines.split_off(start);
            break;
        }
    }

    LogExcerpts {
        timing_abort_rates,
        timing_abort_file,
        crash_dumps,
        service_files_summary,
        service_raw_tails,
        service_excerpt,
        service_excerpt_file,
        client_tail,
        client_tail_file,
    }
}

pub fn apply_crash_dump_finding(rep: &mut DiagnoseReport) {
    if rep.recent_crash_dumps > 0 && rep.timing_abort_rates.is_empty() {
        let msg = format!(
            "CRASH DETECTED: Found {} recent OVRServer crash dump(s) in OVRServerBreakpad. On Quest 1 / Quest Pro with a custom refresh rate (>72 Hz), leaving Rendering Resolution on Automatic (0) triggers an out-of-bounds crash in RemoteHeadset_v55.dll / RemoteHeadset.dll. Click 'Link won't launch? Repair', re-apply the latest UnLinked patch (which locks Automatic resolution to a fixed width on custom Hz), and verify the headset timing module is active.",
            rep.recent_crash_dumps
        );
        if rep.windows.is_empty()
            && rep
                .findings
                .iter()
                .all(|f| f.starts_with("No completed 60s XRStreaming telemetry window"))
        {
            rep.findings = vec![msg];
        } else {
            rep.findings.insert(0, msg);
        }
    }
}

pub fn diagnose_latest_log() -> DiagnoseReport {
    let log_dir = get_oculus_local_dir();
    if !log_dir.is_dir() {
        return DiagnoseReport {
            found: false,
            error: Some(format!("Cannot read log directory {}", log_dir.display())),
            log_path: String::new(),
            sessions: Vec::new(),
            encoder_backup_drops: 0,
            timing_abort_rates: Vec::new(),
            recent_crash_dumps: 0,
            windows: Vec::new(),
            findings: Vec::new(),
        };
    }

    let files = list_sorted_logs(&log_dir, "Service_", ".txt");

    if files.is_empty() {
        return DiagnoseReport {
            found: false,
            error: Some(format!("No Service_*.txt log found in {}", log_dir.display())),
            log_path: String::new(),
            sessions: Vec::new(),
            encoder_backup_drops: 0,
            timing_abort_rates: Vec::new(),
            recent_crash_dumps: 0,
            windows: Vec::new(),
            findings: Vec::new(),
        };
    }

    let (latest_timing_errors, latest_log_name) = scan_recent_timing_aborts(&files, 5);
    let (recent_crash_dumps, _) = collect_breakpad_dumps();

    let mut chosen: Option<(PathBuf, String)> = None;
    for (cand, _) in files.iter().take(5) {
        if let Some(txt) = read_file_lossy(cand) {
            if txt.contains("oculus_pc_xrs_stats_event") && txt.contains("num_completed_frames") {
                chosen = Some((cand.clone(), txt));
                break;
            }
        }
    }

    if chosen.is_none() {
        for (cand, _) in &files {
            if let Some(txt) = read_file_lossy(cand) {
                if !txt.trim().is_empty() {
                    chosen = Some((cand.clone(), txt));
                    break;
                }
            }
        }
    }

    if chosen.is_none() {
        for (cand, _) in &files {
            if let Some(txt) = read_file_lossy(cand) {
                chosen = Some((cand.clone(), txt));
                break;
            }
        }
    }

    let Some((target_path, txt)) = chosen else {
        return DiagnoseReport {
            found: false,
            error: Some(format!(
                "No log in {} could be read (locked by another process or permission denied).",
                log_dir.display()
            )),
            log_path: String::new(),
            sessions: Vec::new(),
            encoder_backup_drops: 0,
            timing_abort_rates: latest_timing_errors,
            recent_crash_dumps,
            windows: Vec::new(),
            findings: Vec::new(),
        };
    };

    let mut rep = analyze_log_text(
        &target_path.to_string_lossy(),
        &txt,
        &latest_timing_errors,
        &latest_log_name,
    );
    rep.recent_crash_dumps = recent_crash_dumps;
    apply_crash_dump_finding(&mut rep);
    rep
}

pub fn format_diagnose_report(diag: &DiagnoseReport) -> String {
    if !diag.found {
        return diag
            .error
            .clone()
            .unwrap_or_else(|| "No log found.".to_string());
    }
    let mut lines = vec![
        format!("Log: {}", diag.log_path),
        format!(
            "Total 'encoder backup' drops in log: {} | Recent crash dumps (7d): {}",
            diag.encoder_backup_drops, diag.recent_crash_dumps
        ),
    ];
    if let Some(last_sess) = diag.sessions.last() {
        let tail: String = if last_sess.len() > 110 {
            last_sess.chars().rev().take(110).collect::<String>().chars().rev().collect()
        } else {
            last_sess.clone()
        };
        lines.push(format!("Last session: {tail}"));
    }
    let start_idx = diag.windows.len().saturating_sub(3);
    for (i, w) in diag.windows[start_idx..].iter().enumerate() {
        lines.push(format!(
            "[Window #{}] {} | {} Hz (budget {:.2} ms) | {} {} @ {:.0} Mbps (max {})",
            i + 1,
            w.hmd,
            w.fps,
            w.budget_ms,
            w.codec,
            w.encode_res,
            w.bitrate_mbps_p50,
            w.bitrate_mbps_max
        ));
        lines.push(format!(
            "   Encode p50/p95: {:.2}/{:.2} ms | Transfer p50/p95: {:.2}/{:.2} ms | Decode p50/p75/p95: {:.2}/{:.2}/{:.2} ms",
            w.encode_p50_ms,
            w.encode_p95_ms,
            w.transfer_p50_ms,
            w.transfer_p95_ms,
            w.decode_p50_ms,
            w.decode_p75_ms,
            w.decode_p95_ms
        ));
        lines.push(format!(
            "   Glitches(high_bitrate)={}, encoder_backups={}, lost_pc_frames={}",
            w.glitches_high_bitrate, w.encoder_backups, w.lost_pc_presented_frames
        ));
    }
    lines.push("Verdict:".to_string());
    for f_msg in &diag.findings {
        lines.push(format!("  * {f_msg}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_timing_abort_and_telemetry_window() {
        let sample = "error! ScalabilityManager.cpp:353 -- No timing info for 104\n\
            info event=oculus_pc_xrs_stats_event fields={connected_hmd_type=monterey, fps=104, \
            encode_duration_seconds_p50=0.0021, encode_duration_seconds_p95=0.0032, \
            transmission_duration_seconds_p50=0.0010, transmission_duration_seconds_p95=0.0015, \
            decode_duration_seconds_p50=0.0040, decode_duration_seconds_p75=0.0050, decode_duration_seconds_p95=0.0060, \
            dynamic_bitrate_mbps_p50=110.0, encode-bitrate-mbps-max=110, num_glitches_with_high_bitrate=0, \
            encoder_backups=0, lost_pc_presented_frames=0, num_completed_frames=6240, encode_width=2352, encode_height=1296, codec=AVC}\n";
        let rates = extract_timing_abort_rates(sample);
        assert_eq!(rates, vec![104]);
        let rep = analyze_log_text("Service_test.txt", sample, &rates, "Service_test.txt");
        assert!(rep.found);
        assert_eq!(rep.windows.len(), 1);
        assert_eq!(rep.windows[0].fps, 104);
        assert!(rep.findings[0].contains("TIMING CONFIG MISMATCH"));
        assert!(rep.findings[0].contains("Link won't launch? Repair"));
        assert!(rep.findings[0].contains("--fix-launch"));
        assert_eq!(rep.timing_abort_rates, vec![104]);
    }

    #[test]
    fn scans_multiple_service_logs_skipping_empty_newest() {
        let base = std::env::temp_dir().join(format!("unlinked_diag_multi_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let empty = base.join("Service_newest.txt");
        let older = base.join("Service_older.txt");
        fs::write(&empty, "").unwrap();
        fs::write(&older, "ScalabilityManager.cpp:353 -- No timing info for 90\nNo timing info for 104\n").unwrap();
        let files = vec![
            (empty, SystemTime::now()),
            (older, SystemTime::now() - Duration::from_secs(10)),
        ];
        let (rates, fname) = scan_recent_timing_aborts(&files, 5);
        let _ = fs::remove_dir_all(&base);
        assert_eq!(rates, vec![90, 104]);
        assert_eq!(fname, "Service_older.txt");
    }

    #[test]
    fn reads_non_utf8_service_log_lossily_for_timing_aborts() {
        let base = std::env::temp_dir().join(format!("unlinked_diag_utf8_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let bad_utf8 = base.join("Service_latin1.txt");
        let mut bytes = b"ERR: propriet\xe8 non valida\n".to_vec();
        bytes.extend_from_slice(b"ScalabilityManager.cpp:353 -- No timing info for 104\n");
        fs::write(&bad_utf8, bytes).unwrap();
        let files = vec![(bad_utf8, SystemTime::now())];
        let (rates, fname) = scan_recent_timing_aborts(&files, 5);
        let _ = fs::remove_dir_all(&base);
        assert_eq!(rates, vec![104]);
        assert_eq!(fname, "Service_latin1.txt");
    }

    #[test]
    fn adds_crash_detected_finding_when_dumps_exist_without_timing_aborts() {
        let mut rep = analyze_log_text("Service_crash.txt", "", &[], "");
        rep.recent_crash_dumps = 2;
        apply_crash_dump_finding(&mut rep);
        assert_eq!(rep.findings.len(), 1);
        let msg = &rep.findings[0];
        assert!(msg.contains("CRASH DETECTED"), "{msg}");
        assert!(msg.contains("RemoteHeadset_v55.dll"), "{msg}");
        assert!(msg.contains("Automatic (0)"), "{msg}");
        assert!(is_breakpad_dump_name("abc.dmp"));
        assert!(is_breakpad_dump_name("abc.dmp.processed"));
        assert!(is_breakpad_dump_name("ABC.DMP.PROCESSED"));
        assert!(!is_breakpad_dump_name("abc.txt"));
    }
}
