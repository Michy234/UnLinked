use std::env;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::config::{APP_VERSION, REPO_LATEST_RELEASE_API};
use crate::win32::{get_oculus_local_dir, random_hex_token, CREATE_NO_WINDOW};

const ALLOWED_DOWNLOAD_PREFIXES: &[&str] = &[
    "https://github.com/Michy234/UnLinked/releases/download/",
    "https://objects.githubusercontent.com/",
];
const ALLOWED_RELEASE_URL_PREFIX: &str = "https://github.com/Michy234/UnLinked/releases/";
const MIN_UPDATE_EXE_BYTES: u64 = 1_000_000;
const MAX_UPDATE_EXE_BYTES: u64 = 64_000_000;

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub current_version: String,
    pub remote_tag: String,
    pub remote_name: String,
    pub changelog: String,
    pub release_url: String,
    pub download_url: String,
    pub asset_size: u64,
    pub expected_sha256: String,
    pub update_available: bool,
    pub checked_at: String,
}

#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub bytes_done: Arc<AtomicU64>,
    pub bytes_total: Arc<AtomicU64>,
    pub finished: Arc<AtomicBool>,
}

impl DownloadProgress {
    pub fn new(total: u64) -> Self {
        Self {
            bytes_done: Arc::new(AtomicU64::new(0)),
            bytes_total: Arc::new(AtomicU64::new(total)),
            finished: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn fraction(&self) -> f32 {
        let total = self.bytes_total.load(Ordering::Acquire);
        let done = self.bytes_done.load(Ordering::Acquire);
        if total == 0 {
            if self.finished.load(Ordering::Acquire) {
                1.0
            } else {
                0.05
            }
        } else {
            (done as f64 / total as f64).clamp(0.0, 1.0) as f32
        }
    }
}

fn system32_tool(name: &str) -> Result<PathBuf, String> {
    let root = env::var("SystemRoot")
        .map_err(|_| "SystemRoot environment variable is missing.".to_string())?;
    let p = PathBuf::from(root).join("System32").join(name);
    if !p.is_file() {
        return Err(format!("Required Windows tool missing: {}", p.display()));
    }
    Ok(p)
}

/// Constant-time comparison to avoid timing side channels on digest verification.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn is_trusted_download_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.contains(['\r', '\n', ' ', '"', '\'']) {
        return false;
    }
    ALLOWED_DOWNLOAD_PREFIXES
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
}

pub fn is_trusted_release_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.contains(['\r', '\n', ' ', '"', '\'']) {
        return false;
    }
    trimmed.starts_with(ALLOWED_RELEASE_URL_PREFIX)
}

/// Reject characters that could inject shell commands into a Windows `.cmd` swap script.
pub fn is_safe_windows_cmd_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    if s.is_empty() || s.len() > 240 {
        return false;
    }
    !s.chars()
        .any(|c| matches!(c, '%' | '"' | '!' | '^' | '&' | '|' | '<' | '>' | '\r' | '\n' | '\0'))
}

/// Verifies the file is a valid x86-64 Windows PE executable (`MZ` + `PE\0\0` + `0x8664`).
pub fn is_valid_x64_pe(path: &Path) -> Result<(), String> {
    let meta = fs::metadata(path).map_err(|e| format!("Failed reading update metadata: {e}"))?;
    let sz = meta.len();
    if !(MIN_UPDATE_EXE_BYTES..=MAX_UPDATE_EXE_BYTES).contains(&sz) {
        return Err(format!("Update file size out of safe bounds ({sz} bytes)."));
    }
    let bytes = fs::read(path).map_err(|e| format!("Failed reading update binary: {e}"))?;
    if bytes.len() < 0x40 || bytes[0] != b'M' || bytes[1] != b'Z' {
        return Err("Downloaded file is not a valid Windows executable (missing MZ).".to_string());
    }
    let pe_off = u32::from_le_bytes([bytes[0x3c], bytes[0x3d], bytes[0x3e], bytes[0x3f]]) as usize;
    if pe_off + 6 > bytes.len() {
        return Err("Downloaded executable has a truncated PE header.".to_string());
    }
    if &bytes[pe_off..pe_off + 4] != b"PE\0\0" {
        return Err("Downloaded file is missing PE signature.".to_string());
    }
    let machine = u16::from_le_bytes([bytes[pe_off + 4], bytes[pe_off + 5]]);
    if machine != 0x8664 {
        return Err(format!("Downloaded executable is not x64 (machine=0x{machine:04x})."));
    }
    Ok(())
}

fn run_hidden(tool: &Path, args: &[&str], timeout_secs: u64) -> Result<(i32, String), String> {
    let tok = random_hex_token(8);
    let tmp = env::temp_dir();
    let out_p = tmp.join(format!("unlinked_upd_out_{tok}.tmp"));
    let err_p = tmp.join(format!("unlinked_upd_err_{tok}.tmp"));

    let out_f = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&out_p)
        .map_err(|e| format!("Failed creating temp stdout file: {e}"))?;
    let err_f = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&err_p)
        .map_err(|e| {
            let _ = fs::remove_file(&out_p);
            format!("Failed creating temp stderr file: {e}")
        })?;

    let mut child = match Command::new(tool)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_f))
        .stderr(Stdio::from(err_f))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = fs::remove_file(&out_p);
            let _ = fs::remove_file(&err_p);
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
                thread::sleep(Duration::from_millis(80));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = fs::remove_file(&out_p);
                let _ = fs::remove_file(&err_p);
                return Err(format!("Failed waiting for {}: {e}", tool.display()));
            }
        }
    };

    let stdout = fs::read(&out_p)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let stderr = fs::read(&err_p)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let _ = fs::remove_file(&out_p);
    let _ = fs::remove_file(&err_p);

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

pub fn file_sha256_hex(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let certutil = system32_tool("certutil.exe").ok()?;
    let p_str = path.to_string_lossy().to_string();
    let (rc, out) = run_hidden(&certutil, &["-hashfile", &p_str, "SHA256"], 20).ok()?;
    if rc != 0 {
        return None;
    }
    for line in out.lines() {
        let cleaned: String = line.chars().filter(|c| c.is_ascii_hexdigit()).collect();
        if cleaned.len() == 64 {
            return Some(cleaned.to_ascii_lowercase());
        }
    }
    None
}

pub fn normalize_sha256_digest(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
        .unwrap_or(trimmed);
    if hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(hex.to_ascii_lowercase())
    } else {
        None
    }
}

pub fn parse_version_tuple(s: &str) -> Option<(u32, u32, u32)> {
    let cleaned = s.trim().trim_start_matches(['v', 'V']);
    let mut parts = cleaned.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
    let patch = parts
        .next()
        .and_then(|p| p.split('-').next())
        .and_then(|p| p.parse::<u32>().ok())
        .unwrap_or(0);
    Some((major, minor, patch))
}

/// Strictly refuses downgrades: only true when remote semantic version > local semantic version.
pub fn is_newer_version(local_version: &str, remote_tag: &str) -> bool {
    if let (Some(rv), Some(lv)) = (parse_version_tuple(remote_tag), parse_version_tuple(local_version)) {
        rv > lv
    } else {
        false
    }
}

pub fn check_for_updates() -> Result<UpdateInfo, String> {
    let curl = system32_tool("curl.exe")?;
    let (rc, body) = run_hidden(
        &curl,
        &[
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--tlsv1.2",
            "--max-redirs",
            "5",
            "--connect-timeout",
            "8",
            "--max-time",
            "15",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: UnLinked-Updater",
            REPO_LATEST_RELEASE_API,
        ],
        18,
    )?;
    if rc != 0 {
        return Err(format!("Could not reach GitHub Releases ({body})"));
    }

    let val: serde_json::Value = serde_json::from_str(&body)
        .map_err(|e| format!("Invalid GitHub Release JSON: {e}"))?;

    if val.get("draft").and_then(|v| v.as_bool()) == Some(true)
        || val.get("prerelease").and_then(|v| v.as_bool()) == Some(true)
    {
        return Err("Latest release is not a stable public release.".to_string());
    }

    let remote_tag = val
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Release is missing tag_name.".to_string())?
        .to_string();
    let remote_name = val
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&remote_tag)
        .to_string();
    let changelog = val
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let release_url = val
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("https://github.com/Michy234/UnLinked/releases/latest")
        .to_string();
    if !is_trusted_release_url(&release_url) {
        return Err("Blocked untrusted release URL from API response.".to_string());
    }

    let assets = val
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "Latest release has no assets.".to_string())?;
    let exe_asset = assets
        .iter()
        .find(|a| a.get("name").and_then(|n| n.as_str()) == Some("UnLinked.exe"))
        .ok_or_else(|| "Latest release is missing UnLinked.exe.".to_string())?;

    let download_url = exe_asset
        .get("browser_download_url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Release asset missing download URL.".to_string())?
        .to_string();
    if !is_trusted_download_url(&download_url) {
        return Err("Blocked untrusted download URL (must be official GitHub HTTPS).".to_string());
    }

    let asset_size = exe_asset.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
    if !(MIN_UPDATE_EXE_BYTES..=MAX_UPDATE_EXE_BYTES).contains(&asset_size) {
        return Err(format!("Refusing release with unexpected asset size ({asset_size} bytes)."));
    }

    // FAIL-CLOSED: require a valid SHA-256 digest from GitHub Releases metadata.
    let expected_sha256 = exe_asset
        .get("digest")
        .and_then(|v| v.as_str())
        .and_then(normalize_sha256_digest)
        .ok_or_else(|| {
            "Refusing update: release asset is missing a verifiable SHA-256 digest.".to_string()
        })?;

    let update_available = is_newer_version(APP_VERSION, &remote_tag);

    Ok(UpdateInfo {
        current_version: APP_VERSION.to_string(),
        remote_tag,
        remote_name,
        changelog,
        release_url,
        download_url,
        asset_size,
        expected_sha256,
        update_available,
        checked_at: "Just now".to_string(),
    })
}

pub fn download_and_verify_update(
    info: &UpdateInfo,
    progress: &DownloadProgress,
) -> Result<PathBuf, String> {
    if !is_trusted_download_url(&info.download_url) {
        return Err("Blocked untrusted update download URL.".to_string());
    }
    if normalize_sha256_digest(&info.expected_sha256).is_none() {
        return Err("Missing valid SHA-256 digest; refusing to download.".to_string());
    }

    let stage_dir = get_oculus_local_dir().join("updates");
    fs::create_dir_all(&stage_dir)
        .map_err(|e| format!("Failed creating updates staging directory: {e}"))?;
    let dest = stage_dir.join(format!("unlinked_upd_{}.exe", random_hex_token(8)));
    if !is_safe_windows_cmd_path(&dest) {
        return Err("Staging path contains unsafe shell characters.".to_string());
    }

    progress.bytes_total.store(info.asset_size, Ordering::Release);
    progress.bytes_done.store(0, Ordering::Release);
    progress.finished.store(false, Ordering::Release);

    let stop_watch = Arc::new(AtomicBool::new(false));
    let stop_c = stop_watch.clone();
    let done_c = progress.bytes_done.clone();
    let dest_c = dest.clone();
    let watcher = thread::spawn(move || {
        while !stop_c.load(Ordering::Acquire) {
            if let Ok(m) = fs::metadata(&dest_c) {
                done_c.store(m.len(), Ordering::Release);
            }
            thread::sleep(Duration::from_millis(60));
        }
    });

    let curl = system32_tool("curl.exe")?;
    let dest_str = dest.to_string_lossy().to_string();
    let res = run_hidden(
        &curl,
        &[
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--tlsv1.2",
            "--max-redirs",
            "5",
            "--retry",
            "2",
            "--connect-timeout",
            "15",
            "--max-time",
            "180",
            "-o",
            &dest_str,
            &info.download_url,
        ],
        190,
    );

    stop_watch.store(true, Ordering::Release);
    let _ = watcher.join();

    let (rc, out) = match res {
        Ok(v) => v,
        Err(e) => {
            let _ = fs::remove_file(&dest);
            return Err(e);
        }
    };
    if rc != 0 || !dest.is_file() {
        let _ = fs::remove_file(&dest);
        return Err(format!("Download failed (rc={rc}): {out}"));
    }

    let actual_size = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
    progress.bytes_done.store(actual_size, Ordering::Release);
    if actual_size != info.asset_size {
        let _ = fs::remove_file(&dest);
        return Err(format!(
            "Downloaded size mismatch ({actual_size} vs expected {} bytes).",
            info.asset_size
        ));
    }

    if let Err(e) = is_valid_x64_pe(&dest) {
        let _ = fs::remove_file(&dest);
        return Err(e);
    }

    let got = file_sha256_hex(&dest).ok_or_else(|| {
        let _ = fs::remove_file(&dest);
        "Failed to compute SHA-256 of downloaded update.".to_string()
    })?;
    if !constant_time_eq(got.as_bytes(), info.expected_sha256.to_ascii_lowercase().as_bytes()) {
        let _ = fs::remove_file(&dest);
        return Err(format!(
            "SHA-256 verification failed!\nExpected: {}\nGot: {got}",
            info.expected_sha256
        ));
    }

    progress.finished.store(true, Ordering::Release);
    Ok(dest)
}

/// Spawns a hardened detached swap helper that waits for this PID to exit,
/// backs up the current exe, swaps in `new_exe`, restores backup on failure, and relaunches.
pub fn spawn_self_replace_and_relaunch(
    new_exe: &Path,
    expected_sha256: &str,
    restart_watcher: bool,
) -> Result<(), String> {
    if !is_valid_x64_pe(new_exe).is_ok() {
        return Err("Update binary failed PE validation before swap.".to_string());
    }
    let exp = normalize_sha256_digest(expected_sha256)
        .ok_or_else(|| "Invalid SHA-256 digest before swap.".to_string())?;
    let got = file_sha256_hex(new_exe)
        .ok_or_else(|| "Could not re-verify update SHA-256 before swap.".to_string())?;
    if !constant_time_eq(got.as_bytes(), exp.as_bytes()) {
        let _ = fs::remove_file(new_exe);
        return Err("Update file changed on disk (SHA-256 mismatch); aborted.".to_string());
    }

    let current_exe = env::current_exe()
        .map_err(|e| format!("Could not resolve current executable path: {e}"))?;
    let bak_path = PathBuf::from(format!("{}.bak", current_exe.to_string_lossy()));
    if !is_safe_windows_cmd_path(&current_exe)
        || !is_safe_windows_cmd_path(new_exe)
        || !is_safe_windows_cmd_path(&bak_path)
    {
        return Err("Executable path contains unsafe characters for automatic update swap.".to_string());
    }

    let pid = std::process::id();
    let script_path = env::temp_dir().join(format!("unlinked_swap_{}.cmd", random_hex_token(8)));
    if !is_safe_windows_cmd_path(&script_path) {
        return Err("Temp directory path contains unsafe characters.".to_string());
    }
    let cur = current_exe.to_string_lossy();
    let src = new_exe.to_string_lossy();
    let bak = bak_path.to_string_lossy();
    let relaunch_args = if restart_watcher {
        "--post-update --restart-watcher"
    } else {
        "--post-update"
    };

    let script = format!(
        "@echo off\r\n\
        setlocal\r\n\
        set RETRIES=0\r\n\
        :wait\r\n\
        tasklist /FI \"PID eq {pid}\" 2>NUL | find \"{pid}\" >NUL\r\n\
        if %ERRORLEVEL%==0 (\r\n\
          ping -n 2 127.0.0.1 >NUL\r\n\
          goto wait\r\n\
        )\r\n\
        copy /Y \"{cur}\" \"{bak}\" >NUL 2>&1\r\n\
        :copytry\r\n\
        copy /Y \"{src}\" \"{cur}\" >NUL 2>&1\r\n\
        if errorlevel 1 (\r\n\
          set /a RETRIES+=1\r\n\
          if %RETRIES% LSS 5 (\r\n\
            ping -n 2 127.0.0.1 >NUL\r\n\
            goto copytry\r\n\
          )\r\n\
          copy /Y \"{bak}\" \"{cur}\" >NUL 2>&1\r\n\
          exit /b 1\r\n\
        )\r\n\
        del /F /Q \"{src}\" >NUL 2>&1\r\n\
        start \"\" \"{cur}\" {relaunch_args}\r\n\
        del /F /Q \"%~f0\" >NUL 2>&1\r\n"
    );
    fs::write(&script_path, script)
        .map_err(|e| format!("Failed writing update swap script: {e}"))?;

    let cmd_exe = system32_tool("cmd.exe")?;
    Command::new(cmd_exe)
        .args(["/C", &script_path.to_string_lossy()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Failed launching update swap script: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_sha256_and_blocks_downgrades() {
        let hex = "75b77f31866cca09ddd7f22deea08141a87f9035cd481342df9cb8b9dd34f048";
        assert_eq!(
            normalize_sha256_digest(&format!("sha256:{hex}")).as_deref(),
            Some(hex)
        );
        assert_eq!(normalize_sha256_digest("not-a-hash"), None);
        assert!(constant_time_eq(hex.as_bytes(), hex.as_bytes()));
        assert!(!constant_time_eq(hex.as_bytes(), &hex.to_uppercase().as_bytes()));

        assert!(is_newer_version("5.0.0", "v5.0.1"));
        assert!(is_newer_version("5.0.0", "v5.1.0"));
        assert!(!is_newer_version("5.0.0", "v5.0.0"));
        assert!(!is_newer_version("5.0.0", "v4.9.9"));
        assert!(!is_newer_version("5.0.0", "latest"));
    }

    #[test]
    fn enforces_url_allowlist_and_cmd_path_safety() {
        assert!(is_trusted_download_url(
            "https://github.com/Michy234/UnLinked/releases/download/v5.0.0/UnLinked.exe"
        ));
        assert!(is_trusted_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset/12345"
        ));
        assert!(!is_trusted_download_url(
            "http://github.com/Michy234/UnLinked/releases/download/v5.0.0/UnLinked.exe"
        ));
        assert!(!is_trusted_download_url("https://evil.example.com/UnLinked.exe"));
        assert!(!is_trusted_download_url(
            "https://github.com/otheruser/UnLinked/releases/download/v5.0.0/UnLinked.exe"
        ));

        assert!(is_trusted_release_url(
            "https://github.com/Michy234/UnLinked/releases/tag/v5.0.0"
        ));
        assert!(!is_trusted_release_url("https://evil.example.com/releases/tag/v5.0.0"));

        assert!(is_safe_windows_cmd_path(Path::new(r"C:\Users\Marco\Downloads\UnLinked.exe")));
        assert!(!is_safe_windows_cmd_path(Path::new(r"C:\Temp\a&calc.exe")));
        assert!(!is_safe_windows_cmd_path(Path::new(r"C:\Temp\%COMSPEC%\x.exe")));
    }
}
