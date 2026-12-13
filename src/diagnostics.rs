use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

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
    pub windows: Vec<TelemetryWindow>,
    pub findings: Vec<String>,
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
            "TIMING CONFIG MISMATCH: OVRServer aborted with 'No timing info for {rates_str}' (-6100) in {latest_log_name}. If Meta Horizon Link fails to launch, click 'Fix: Meta Horizon Link won't launch' (or run --fix-launch) and verify the Quest 1 q1_link_104hz module is installed before requesting >72 Hz."
        ));
    }

    if let Some(last) = windows.last() {
        let budget = last.budget_ms;
        if budget > 0.0 {
            if last.decode_p75_ms > budget || last.decode_p95_ms > budget {
                findings.push(format!(
                    "DECODER BOTTLENECK: headset decode ({:.2} ms p75 / {:.2} ms p95) exceeds {} Hz budget ({:.2} ms). Lower BitrateMbps or EncodeWidth.",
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
        windows,
        findings,
    }
}

pub fn diagnose_latest_log() -> DiagnoseReport {
    let log_dir = get_oculus_local_dir();
    let entries = match fs::read_dir(&log_dir) {
        Ok(rd) => rd,
        Err(e) => {
            return DiagnoseReport {
                found: false,
                error: Some(format!("Cannot read log directory {}: {e}", log_dir.display())),
                log_path: String::new(),
                sessions: Vec::new(),
                encoder_backup_drops: 0,
                windows: Vec::new(),
                findings: Vec::new(),
            };
        }
    };

    let mut files: Vec<(PathBuf, SystemTime)> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
            if name.starts_with("Service_") && name.ends_with(".txt") && p.is_file() {
                let mtime = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                files.push((p, mtime));
            }
        }
    }
    files.sort_by(|a, b| b.1.cmp(&a.1));

    if files.is_empty() {
        return DiagnoseReport {
            found: false,
            error: Some(format!("No Service_*.txt log found in {}", log_dir.display())),
            log_path: String::new(),
            sessions: Vec::new(),
            encoder_backup_drops: 0,
            windows: Vec::new(),
            findings: Vec::new(),
        };
    }

    let mut latest_timing_errors = Vec::new();
    let mut latest_log_name = String::new();
    for (cand, _) in &files {
        if let Ok(txt) = fs::read_to_string(cand) {
            latest_timing_errors = extract_timing_abort_rates(&txt);
            latest_log_name = cand
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Service.txt")
                .to_string();
            break;
        }
    }

    let mut chosen: Option<(PathBuf, String)> = None;
    for (cand, _) in files.iter().take(5) {
        if let Ok(txt) = fs::read_to_string(cand) {
            if txt.contains("oculus_pc_xrs_stats_event") && txt.contains("num_completed_frames") {
                chosen = Some((cand.clone(), txt));
                break;
            }
        }
    }

    if chosen.is_none() {
        for (cand, _) in &files {
            if let Ok(txt) = fs::read_to_string(cand) {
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
            windows: Vec::new(),
            findings: Vec::new(),
        };
    };

    analyze_log_text(
        &target_path.to_string_lossy(),
        &txt,
        &latest_timing_errors,
        &latest_log_name,
    )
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
            "Total 'encoder backup' drops in log: {}",
            diag.encoder_backup_drops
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
        assert!(rep.findings[0].contains("--fix-launch"));
    }
}
