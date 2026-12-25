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

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub current_version: String,
    pub remote_tag: String,
    pub remote_name: String,
    pub release_url: String,
    pub download_url: String,
    pub asset_size: u64,
    pub expected_sha256: Option<String>,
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

fn system32_tool(name: &str) -> PathBuf {
    if let Ok(root) = env::var("SystemRoot") {
        let p = PathBuf::from(root).join("System32").join(name);
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from(name)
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
    let certutil = system32_tool("certutil.exe");
    let p_str = path.to_string_lossy().to_string();
    let (rc, out) = run_hidden(&certutil, &["-hashfile", &p_str, "SHA256"], 15).ok()?;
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

pub fn check_for_updates() -> Result<UpdateInfo, String> {
    let curl = system32_tool("curl.exe");
    let (rc, body) = run_hidden(
        &curl,
        &[
            "-fsSL",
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

    let remote_tag = val
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("latest")
        .to_string();
    let remote_name = val
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or(&remote_tag)
        .to_string();
    let release_url = val
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("https://github.com/Michy234/UnLinked/releases/latest")
        .to_string();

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
    let asset_size = exe_asset.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
    let expected_sha256 = exe_asset
        .get("digest")
        .and_then(|v| v.as_str())
        .and_then(normalize_sha256_digest);

    let current_sha256 = env::current_exe().ok().and_then(|p| file_sha256_hex(&p));
    let update_available = is_update_available(
        expected_sha256.as_deref(),
        current_sha256.as_deref(),
        APP_VERSION,
        &remote_tag,
    );

    Ok(UpdateInfo {
        current_version: APP_VERSION.to_string(),
        remote_tag,
        remote_name,
        release_url,
        download_url,
        asset_size,
        expected_sha256,
        update_available,
        checked_at: "Just now".to_string(),
    })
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

pub fn is_update_available(
    remote_sha256: Option<&str>,
    local_sha256: Option<&str>,
    local_version: &str,
    remote_tag: &str,
) -> bool {
    if let (Some(r), Some(l)) = (remote_sha256, local_sha256) {
        return !r.eq_ignore_ascii_case(l);
    }
    if let (Some(rv), Some(lv)) = (parse_version_tuple(remote_tag), parse_version_tuple(local_version)) {
        return rv > lv;
    }
    false
}

pub fn download_and_verify_update(
    info: &UpdateInfo,
    progress: &DownloadProgress,
) -> Result<PathBuf, String> {
    let stage_dir = get_oculus_local_dir().join("updates");
    let _ = fs::create_dir_all(&stage_dir);
    let dest = stage_dir.join("UnLinked_update.exe");
    let _ = fs::remove_file(&dest);

    progress.bytes_total.store(info.asset_size, Ordering::Release);
    progress.bytes_done.store(0, Ordering::Release);
    progress.finished.store(false, Ordering::Release);

    // Background file-size watcher for live smooth M3 wavy progress bar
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

    let curl = system32_tool("curl.exe");
    let dest_str = dest.to_string_lossy().to_string();
    let res = run_hidden(
        &curl,
        &[
            "-fsSL",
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

    let (rc, out) = res?;
    if rc != 0 || !dest.is_file() {
        let _ = fs::remove_file(&dest);
        return Err(format!("Download failed (rc={rc}): {out}"));
    }

    let actual_size = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
    progress.bytes_done.store(actual_size, Ordering::Release);
    if info.asset_size > 0 && actual_size != info.asset_size {
        let _ = fs::remove_file(&dest);
        return Err(format!(
            "Downloaded size mismatch ({actual_size} vs expected {} bytes).",
            info.asset_size
        ));
    }

    if let Some(ref exp) = info.expected_sha256 {
        let got = file_sha256_hex(&dest)
            .ok_or_else(|| "Failed to compute SHA-256 of downloaded update.".to_string())?;
        if !got.eq_ignore_ascii_case(exp) {
            let _ = fs::remove_file(&dest);
            return Err(format!(
                "SHA-256 verification failed!\nExpected: {exp}\nGot: {got}"
            ));
        }
    }

    progress.finished.store(true, Ordering::Release);
    Ok(dest)
}

/// Spawns a tiny detached swap helper that waits for this process to exit,
/// backs up the current exe, swaps in `new_exe`, and relaunches it.
pub fn spawn_self_replace_and_relaunch(new_exe: &Path) -> Result<(), String> {
    let current_exe = env::current_exe()
        .map_err(|e| format!("Could not resolve current executable path: {e}"))?;
    let pid = std::process::id();
    let script_path = env::temp_dir().join(format!("unlinked_swap_{}.cmd", random_hex_token(6)));
    let cur = current_exe.to_string_lossy();
    let src = new_exe.to_string_lossy();
    let bak = format!("{cur}.bak");

    let script = format!(
        "@echo off\r\n\
        setlocal\r\n\
        :wait\r\n\
        tasklist /FI \"PID eq {pid}\" 2>NUL | find \"{pid}\" >NUL\r\n\
        if %ERRORLEVEL%==0 (\r\n\
          ping -n 2 127.0.0.1 >NUL\r\n\
          goto wait\r\n\
        )\r\n\
        copy /Y \"{cur}\" \"{bak}\" >NUL 2>&1\r\n\
        copy /Y \"{src}\" \"{cur}\" >NUL 2>&1\r\n\
        if errorlevel 1 (\r\n\
          copy /Y \"{bak}\" \"{cur}\" >NUL 2>&1\r\n\
          exit /b 1\r\n\
        )\r\n\
        del /F /Q \"{src}\" >NUL 2>&1\r\n\
        start \"\" \"{cur}\"\r\n\
        del /F /Q \"%~f0\" >NUL 2>&1\r\n"
    );
    fs::write(&script_path, script)
        .map_err(|e| format!("Failed writing update swap script: {e}"))?;

    let cmd_exe = system32_tool("cmd.exe");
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
    fn normalizes_sha256_and_compares_versions() {
        let hex = "75b77f31866cca09ddd7f22deea08141a87f9035cd481342df9cb8b9dd34f048";
        assert_eq!(
            normalize_sha256_digest(&format!("sha256:{hex}")).as_deref(),
            Some(hex)
        );
        assert_eq!(normalize_sha256_digest("not-a-hash"), None);

        assert!(is_update_available(
            Some(hex),
            Some("0000000000000000000000000000000000000000000000000000000000000000"),
            "4.1",
            "latest"
        ));
        assert!(!is_update_available(Some(hex), Some(hex), "4.1", "latest"));
        assert!(is_update_available(None, None, "4.1", "v4.2"));
        assert!(!is_update_available(None, None, "4.1", "v4.1.0"));
    }
}
