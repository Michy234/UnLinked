use serde_json::{json, Value};
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::adb::{deploy_q1_timing_module, extract_q1_module_and_open_folder};
use crate::asar::{check_asar_status, read_ui_hook_config, remove_ui_hook_files, write_ui_hook_files};
use crate::config::{Q1_MODULE_ZIP, UI_HTML, ICON_ICO, ICON_PNG};
use crate::diagnostics::diagnose_latest_log;
use crate::ops::{
    apply_configuration, fix_link_wont_launch, get_full_status, reset_to_stock, ApplyRequest,
};
use crate::win32::{open_url_default_browser, random_hex_token, read_hkcu_remote_headset, run_elevated_ops, ElevatedOps};

struct ServerState {
    asar_path: PathBuf,
    adb_path: Option<String>,
    token: String,
    port: u16,
    last_ping: Mutex<Instant>,
    connected_once: AtomicBool,
    shutdown: AtomicBool,
}

fn find_app_browser() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ];
    candidates.into_iter().map(PathBuf::from).find(|p| p.is_file())
}

fn send_response(stream: &mut TcpStream, status: u16, reason: &str, content_type: &str, body: &[u8]) {
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn send_json(stream: &mut TcpStream, status: u16, val: &Value) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Internal Server Error",
    };
    let bytes = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
    send_response(stream, status, reason, "application/json; charset=utf-8", &bytes);
}

fn parse_as_u32(v: Option<&Value>) -> Option<u32> {
    let val = v?;
    if val.is_null() {
        return None;
    }
    if let Some(n) = val.as_u64() {
        return u32::try_from(n).ok();
    }
    if let Some(n) = val.as_i64() {
        return if n >= 0 { u32::try_from(n).ok() } else { None };
    }
    if let Some(f) = val.as_f64() {
        return if f >= 0.0 && f.is_finite() { Some(f.round() as u32) } else { None };
    }
    if let Some(s) = val.as_str() {
        let t = s.trim();
        if t.is_empty() {
            return None;
        }
        if let Ok(n) = t.parse::<u32>() {
            return Some(n);
        }
        if let Ok(f) = t.parse::<f64>() {
            if f >= 0.0 && f.is_finite() {
                return Some(f.round() as u32);
            }
        }
    }
    None
}

fn check_origin(headers: &[(String, String)], port: u16) -> Result<(), &'static str> {
    let expected = format!("http://127.0.0.1:{port}");
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("origin") {
            if v.trim() != expected {
                return Err("Cross-origin request refused.");
            }
        }
    }
    Ok(())
}

fn is_authorized(headers: &[(String, String)], state: &ServerState) -> Result<(), (u16, &'static str)> {
    if let Err(msg) = check_origin(headers, state.port) {
        return Err((403, msg));
    }
    let token_hdr = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("x-api-token"))
        .map(|(_, v)| v.trim())
        .unwrap_or("");
    if token_hdr != state.token {
        return Err((403, "Missing or invalid API token."));
    }
    Ok(())
}

fn handle_client(mut stream: TcpStream, state: Arc<ServerState>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let Ok(clone_stream) = stream.try_clone() else { return };
    let mut reader = BufReader::new(clone_stream);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");
    let path = raw_target.split('?').next().unwrap_or("/");

    let mut headers: Vec<(String, String)> = Vec::new();
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).unwrap_or(0);
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let val = v.trim().to_string();
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = val.parse::<usize>().unwrap_or(0).min(1024 * 1024);
            }
            headers.push((k.trim().to_string(), val));
        }
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 && reader.read_exact(&mut body).is_err() {
        return;
    }

    match (method, path) {
        ("GET", "/" | "/index.html" | "/ui.html") => {
            let html = String::from_utf8_lossy(UI_HTML).replace("__API_TOKEN__", &state.token);
            send_response(&mut stream, 200, "OK", "text/html; charset=utf-8", html.as_bytes());
        }
        ("GET", "/icon.png") => {
            send_response(&mut stream, 200, "OK", "image/png", ICON_PNG);
        }
        ("GET", "/favicon.ico") => {
            send_response(&mut stream, 200, "OK", "image/x-icon", ICON_ICO);
        }
        ("GET", "/api/status") => {
            if let Err((code, msg)) = is_authorized(&headers, &state) {
                send_json(&mut stream, code, &json!({ "ok": false, "logs": [msg] }));
                return;
            }
            if let Ok(mut lp) = state.last_ping.lock() {
                *lp = Instant::now();
            }
            state.connected_once.store(true, Ordering::Relaxed);
            let st = get_full_status(&state.asar_path, state.adb_path.as_deref());
            match serde_json::to_value(st) {
                Ok(v) => send_json(&mut stream, 200, &v),
                Err(e) => send_json(&mut stream, 500, &json!({ "ok": false, "error": e.to_string() })),
            }
        }
        ("GET", "/api/diagnose") => {
            if let Err((code, msg)) = is_authorized(&headers, &state) {
                send_json(&mut stream, code, &json!({ "ok": false, "logs": [msg] }));
                return;
            }
            if let Ok(mut lp) = state.last_ping.lock() {
                *lp = Instant::now();
            }
            let diag = diagnose_latest_log();
            match serde_json::to_value(diag) {
                Ok(v) => send_json(&mut stream, 200, &v),
                Err(e) => send_json(&mut stream, 500, &json!({ "ok": false, "error": e.to_string() })),
            }
        }
        ("POST", "/api/shutdown") => {
            // Allow same-origin sendBeacon or valid X-Api-Token
            if check_origin(&headers, state.port).is_err() && is_authorized(&headers, &state).is_err() {
                send_json(&mut stream, 403, &json!({ "ok": false, "logs": ["Forbidden."] }));
                return;
            }
            send_json(&mut stream, 200, &json!({ "ok": true }));
            state.shutdown.store(true, Ordering::Relaxed);
        }
        ("POST", "/api/heartbeat") => {
            if let Err((code, msg)) = is_authorized(&headers, &state) {
                send_json(&mut stream, code, &json!({ "ok": false, "logs": [msg] }));
                return;
            }
            if let Ok(mut lp) = state.last_ping.lock() {
                *lp = Instant::now();
            }
            state.connected_once.store(true, Ordering::Relaxed);
            send_json(&mut stream, 200, &json!({ "ok": true }));
        }
        ("POST", "/api/apply") => {
            if let Err((code, msg)) = is_authorized(&headers, &state) {
                send_json(&mut stream, code, &json!({ "ok": false, "logs": [msg] }));
                return;
            }
            let payload: Value = if body.is_empty() {
                json!({})
            } else {
                match serde_json::from_slice(&body) {
                    Ok(v) => v,
                    Err(e) => {
                        send_json(&mut stream, 400, &json!({ "ok": false, "logs": [format!("Invalid JSON payload: {e}")] }));
                        return;
                    }
                }
            };

            let hz = parse_as_u32(payload.get("hz"));
            if hz.map_or(true, |h| !(60..=120).contains(&h)) {
                send_json(
                    &mut stream,
                    400,
                    &json!({
                        "ok": false,
                        "logs": ["Refresh rate must be a number from 60 to 120 Hz."],
                        "status": get_full_status(&state.asar_path, state.adb_path.as_deref()),
                    }),
                );
                return;
            }

            let bitrate = parse_as_u32(payload.get("bitrate"));
            let encode_width = parse_as_u32(payload.get("encode_width"));
            let hevc = Some(parse_as_u32(payload.get("hevc")).unwrap_or(0));
            let num_slices = Some(parse_as_u32(payload.get("num_slices")).unwrap_or(5));
            let asw_disabled = Some(if payload.get("asw_disabled").and_then(|v| v.as_bool()).unwrap_or(true) { 1 } else { 0 });
            let patch_ui = payload.get("patch_ui").and_then(|v| v.as_bool()).unwrap_or(true);
            let apply_adb = payload.get("apply_adb").and_then(|v| v.as_bool()).unwrap_or(true);
            let restart_service = payload.get("restart_service").and_then(|v| v.as_bool()).unwrap_or(true);
            let headset_family = payload
                .get("headset_family")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let ui_rates = payload.get("ui_rates").and_then(|v| v.as_array()).map(|arr| {
                arr.iter()
                    .filter_map(|x| parse_as_u32(Some(x)))
                    .collect::<Vec<_>>()
            });

            let req = ApplyRequest {
                hz,
                bitrate,
                dbr: Some(0),
                dbr_max: Some(0),
                encode_width,
                hevc,
                num_slices,
                asw_disabled,
                patch_ui,
                apply_adb,
                restart_service,
                ui_rates,
                headset_family,
                allow_offline: false,
                force: false,
                adb_only: false,
            };

            let (ok, logs) = apply_configuration(req, &state.asar_path, state.adb_path.as_deref());
            let status = get_full_status(&state.asar_path, state.adb_path.as_deref());
            send_json(&mut stream, 200, &json!({ "ok": ok, "logs": logs, "status": status }));
        }
        ("POST", "/api/reset") => {
            if let Err((code, msg)) = is_authorized(&headers, &state) {
                send_json(&mut stream, code, &json!({ "ok": false, "logs": [msg] }));
                return;
            }
            let payload: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
            let revert_ui = payload.get("revert_ui").and_then(|v| v.as_bool()).unwrap_or(true);
            let restart_service = payload.get("restart_service").and_then(|v| v.as_bool()).unwrap_or(true);
            let (ok, logs) = reset_to_stock(revert_ui, restart_service, 0, &state.asar_path);
            let status = get_full_status(&state.asar_path, state.adb_path.as_deref());
            send_json(&mut stream, 200, &json!({ "ok": ok, "logs": logs, "status": status }));
        }
        ("POST", "/api/fix-launch") => {
            if let Err((code, msg)) = is_authorized(&headers, &state) {
                send_json(&mut stream, code, &json!({ "ok": false, "logs": [msg] }));
                return;
            }
            let (ok, logs) = fix_link_wont_launch(true);
            let status = get_full_status(&state.asar_path, state.adb_path.as_deref());
            send_json(&mut stream, 200, &json!({ "ok": ok, "logs": logs, "status": status }));
        }
        ("POST", "/api/patch-ui") => {
            if let Err((code, msg)) = is_authorized(&headers, &state) {
                send_json(&mut stream, code, &json!({ "ok": false, "logs": [msg] }));
                return;
            }
            let payload: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
            let extra_rates: Vec<u32> = payload
                .get("ui_rates")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|x| parse_as_u32(Some(x))).collect())
                .unwrap_or_else(|| vec![90, 104]);
            let reg = read_hkcu_remote_headset();
            if let Err(e) = write_ui_hook_files(&extra_rates, reg.refresh_rate) {
                send_json(&mut stream, 200, &json!({ "ok": false, "logs": [e] }));
                return;
            }
            let asar_info = check_asar_status(&state.asar_path);
            let (ok, logs) = if asar_info.pending == 0 && asar_info.unknown == 0 && asar_info.exists {
                (true, vec![format!("Meta Horizon UI is already patched (V2 {}/{}).", asar_info.patched, asar_info.total)])
            } else {
                let ops = ElevatedOps {
                    asar_action: Some("patch".to_string()),
                    asar_path: Some(state.asar_path.to_string_lossy().to_string()),
                    ..Default::default()
                };
                match run_elevated_ops(&ops) {
                    Ok(m) => (true, m),
                    Err(e) => (false, e.lines().map(|s| s.to_string()).collect()),
                }
            };
            let status = get_full_status(&state.asar_path, state.adb_path.as_deref());
            send_json(&mut stream, 200, &json!({ "ok": ok, "logs": logs, "status": status }));
        }
        ("POST", "/api/revert-ui") => {
            if let Err((code, msg)) = is_authorized(&headers, &state) {
                send_json(&mut stream, code, &json!({ "ok": false, "logs": [msg] }));
                return;
            }
            let ops = ElevatedOps {
                asar_action: Some("revert".to_string()),
                asar_path: Some(state.asar_path.to_string_lossy().to_string()),
                ..Default::default()
            };
            let (ok, logs) = match run_elevated_ops(&ops) {
                Ok(m) => {
                    let _ = remove_ui_hook_files();
                    let _ = read_ui_hook_config();
                    (true, m)
                }
                Err(e) => (false, e.lines().map(|s| s.to_string()).collect()),
            };
            let status = get_full_status(&state.asar_path, state.adb_path.as_deref());
            send_json(&mut stream, 200, &json!({ "ok": ok, "logs": logs, "status": status }));
        }
        ("POST", "/api/install-q1-module") => {
            if let Err((code, msg)) = is_authorized(&headers, &state) {
                send_json(&mut stream, code, &json!({ "ok": false, "logs": [msg] }));
                return;
            }
            let _ = Q1_MODULE_ZIP.len();
            let (ok, logs) = match deploy_q1_timing_module(state.adb_path.as_deref()) {
                Ok(m) => (true, vec![m]),
                Err(e) => (false, vec![e]),
            };
            let status = get_full_status(&state.asar_path, state.adb_path.as_deref());
            send_json(&mut stream, 200, &json!({ "ok": ok, "logs": logs, "status": status }));
        }
        ("POST", "/api/open-q1-folder") => {
            if let Err((code, msg)) = is_authorized(&headers, &state) {
                send_json(&mut stream, code, &json!({ "ok": false, "logs": [msg] }));
                return;
            }
            match extract_q1_module_and_open_folder() {
                Ok(dir) => send_json(&mut stream, 200, &json!({ "ok": true, "logs": [format!("Opened folder {}", dir.display())] })),
                Err(e) => send_json(&mut stream, 200, &json!({ "ok": false, "logs": [e] })),
            }
        }
        _ => {
            send_response(&mut stream, 404, "Not Found", "text/plain; charset=utf-8", b"Not Found");
        }
    }
}

pub fn launch_web_gui(asar_path: &Path, adb_path: Option<&str>, serve_only: bool) -> i32 {
    let listener = match TcpListener::bind("127.0.0.1:0") {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Failed to bind local web UI server: {e}");
            return 1;
        }
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    let _ = listener.set_nonblocking(true);

    let state = Arc::new(ServerState {
        asar_path: asar_path.to_path_buf(),
        adb_path: adb_path.map(|s| s.to_string()),
        token: random_hex_token(24),
        port,
        last_ping: Mutex::new(Instant::now()),
        connected_once: AtomicBool::new(false),
        shutdown: AtomicBool::new(false),
    });

    let accept_state = Arc::clone(&state);
    let accept_handle = thread::spawn(move || {
        while !accept_state.shutdown.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let s = Arc::clone(&accept_state);
                    thread::spawn(move || handle_client(stream, s));
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(_) => break,
            }
        }
    });

    let url = format!("http://127.0.0.1:{port}/");
    if serve_only {
        println!("LISTENING {url}");
        let started = Instant::now();
        while !state.shutdown.load(Ordering::Relaxed) {
            if !state.connected_once.load(Ordering::Relaxed) && started.elapsed() > Duration::from_secs(30) {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        state.shutdown.store(true, Ordering::Relaxed);
        let _ = accept_handle.join();
        return 0;
    }

    let profile_dir = env::temp_dir().join(format!("unlinked_ui_{}", random_hex_token(6)));
    let _ = fs::create_dir_all(&profile_dir);
    let mut browser_proc: Option<Child> = None;

    if let Some(browser_exe) = find_app_browser() {
        browser_proc = Command::new(browser_exe)
            .args([
                &format!("--app={url}"),
                &format!("--user-data-dir={}", profile_dir.display()),
                "--window-size=1020,760",
                "--no-first-run",
                "--no-default-browser-check",
            ])
            .spawn()
            .ok();
    }
    if browser_proc.is_none() {
        open_url_default_browser(&url);
    }

    let started = Instant::now();
    while !state.shutdown.load(Ordering::Relaxed) {
        if let Some(ref mut child) = browser_proc {
            if let Ok(Some(_)) = child.try_wait() {
                if !state.connected_once.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(500));
                    if !state.connected_once.load(Ordering::Relaxed) {
                        break;
                    }
                } else if state.last_ping.lock().map(|t| t.elapsed() > Duration::from_secs(4)).unwrap_or(false) {
                    break;
                }
            }
        }
        if !state.connected_once.load(Ordering::Relaxed) && started.elapsed() > Duration::from_secs(60) {
            break;
        }
        if state.connected_once.load(Ordering::Relaxed)
            && state.last_ping.lock().map(|t| t.elapsed() > Duration::from_secs(10)).unwrap_or(false)
        {
            break;
        }
        thread::sleep(Duration::from_millis(350));
    }

    state.shutdown.store(true, Ordering::Relaxed);
    let _ = accept_handle.join();
    let _ = fs::remove_dir_all(&profile_dir);
    0
}
