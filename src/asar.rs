use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::win32::{find_oculus_base, get_oculus_local_dir};

pub const HTML_HOOK_SNIPPET: &str =
    r#"try{require(process.env.LOCALAPPDATA+"\\Oculus\\meta_link_hz_hook.js")}catch(e){}"#;

pub const HTML_CSS_COMMENTS: &[&str] = &[
    "/* Baseline styles. */",
    "/* @skyline-window-background */",
    "/* @skyline-window-highlight */",
    "/* `@polaris-white-alpha-60 */",
    "/* Remove underline from links (we apply this contextually). */",
    "/* Remove default focus styles (we have our own via Polaris). */",
    "/* Mount point for `ReactDOM.render()` */",
    "/* Window border */",
    "/* #m flashing9000 */",
];

pub const HOOK_JS_SOURCE: &str = r#"// Meta Horizon Link Custom Refresh Rate UI Hook (managed by UnLinked)
(function () {
  if (typeof window === "undefined" || window.__metaLinkHzHookLoaded) return;
  window.__metaLinkHzHookLoaded = true;

  var fs, path, cp;
  try {
    fs = require("fs");
    path = require("path");
    cp = require("child_process");
  } catch (e) {
    return;
  }

  var oculusDir = path.join(process.env.LOCALAPPDATA || "", "Oculus");
  var cfgPath = path.join(oculusDir, "meta_link_hz_config.json");
  var logPath = path.join(oculusDir, "unlinked_hook.log");
  var regKey = "HKCU\\Software\\Oculus\\RemoteHeadset";
  var sysRegExe = path.join(process.env.SystemRoot || "C:\\Windows", "System32", "reg.exe");
  var regExe = fs.existsSync(sysRegExe) ? sysRegExe : "reg.exe";
  var lastPayloadLog = "";

  function logHook(msg) {
    try {
      try {
        var st = fs.statSync(logPath);
        if (st.size > 65536) {
          var buf = fs.readFileSync(logPath);
          var keep = buf.slice(Math.max(0, buf.length - 32768));
          var nl = keep.indexOf(10);
          fs.writeFileSync(logPath, nl >= 0 ? keep.slice(nl + 1) : keep);
        }
      } catch (e) {}
      fs.appendFileSync(logPath, "[" + new Date().toISOString() + "] " + String(msg) + "\n", "utf8");
    } catch (e) {}
  }

  logHook("hook loaded (regExe=" + regExe + ")");

  function readConfig() {
    try {
      return JSON.parse(fs.readFileSync(cfgPath, "utf8"));
    } catch (e) {
      return { extraRates: [90, 104], activeHz: null };
    }
  }

  function writeConfig(cfg) {
    try {
      fs.writeFileSync(cfgPath, JSON.stringify(cfg, null, 2), "utf8");
    } catch (e) {
      logHook("writeConfig failed: " + (e && e.message ? e.message : e));
    }
  }

  function readRegHz(cfg) {
    try {
      var out = cp.execFileSync(regExe, ["query", regKey, "/v", "RefreshRate"], {
        encoding: "utf8",
        windowsHide: true,
        timeout: 1500,
      });
      var m = out.match(/RefreshRate\s+REG_DWORD\s+0x([0-9a-fA-F]+)/i);
      if (m) return parseInt(m[1], 16);
    } catch (e) {}
    return cfg && typeof cfg.activeHz === "number" ? cfg.activeHz : null;
  }

  window._h = function (payload) {
    try {
      if (!payload || typeof payload !== "object") return payload;
      var cfg = readConfig();
      var regHz = readRegHz(cfg);
      var extras = Array.isArray(cfg.extraRates) ? cfg.extraRates.slice() : [];
      if (typeof regHz === "number" && regHz >= 60 && regHz <= 180) {
        extras.push(regHz);
      }

      if (payload.availableValues && typeof payload.availableValues === "object") {
        Object.keys(payload.availableValues).forEach(function (hid) {
          var arr = Array.isArray(payload.availableValues[hid])
            ? payload.availableValues[hid].slice()
            : [72];
          var seen = {};
          arr.concat(extras).forEach(function (v) {
            var n = Number(v);
            if (Number.isFinite(n) && n >= 60 && n <= 180) {
              seen[Math.round(n)] = true;
            }
          });
          payload.availableValues[hid] = Object.keys(seen)
            .map(Number)
            .sort(function (a, b) { return a - b; });
        });
      }

      if (typeof regHz === "number" && regHz >= 60 && regHz <= 180 && payload.settings && typeof payload.settings === "object") {
        Object.keys(payload.settings).forEach(function (hid) {
          payload.settings[hid] = regHz;
        });
      }

      var sig = JSON.stringify({
        availableValues: payload.availableValues || null,
        settings: payload.settings || null,
        regHz: regHz,
      });
      if (sig !== lastPayloadLog) {
        lastPayloadLog = sig;
        logHook("_h payload=" + sig);
      }
    } catch (e) {
      logHook("_h error: " + (e && e.message ? e.message : e));
    }
    return payload;
  };

  function syncHeadsetAdb(cfg, hz) {
    try {
      if (!cfg || typeof cfg.adbPath !== "string" || !cfg.adbPath || !fs.existsSync(cfg.adbPath)) {
        logHook("adb sync skipped (no valid adbPath in config)");
        return;
      }
      var cmd = "setprop debug.oculus.allRefreshRates 1; setprop debug.oculus.refreshRate " + hz +
        "; settings put system peak_refresh_rate " + hz +
        "; settings put system min_refresh_rate " + hz;
      if (cfg.headsetFamily === "quest1") {
        cmd = "setprop debug.oculus.allRefreshRates 1; setprop debug.oculus.refreshRate " + hz +
          "; setprop debug.sf.refresh_rate " + hz +
          "; settings put system peak_refresh_rate " + hz +
          "; settings put system min_refresh_rate " + hz +
          "; settings put global peak_refresh_rate " + hz +
          "; settings put global min_refresh_rate " + hz;
      }
      cp.execFile(cfg.adbPath, ["shell", cmd], { windowsHide: true, timeout: 4000 }, function (err, _stdout, stderr) {
        if (err) {
          logHook("adb sync failed for " + hz + "Hz: " + (err.message || err) + (stderr ? " | " + String(stderr).trim() : ""));
        } else {
          logHook("adb sync ok for " + hz + "Hz");
        }
      });
    } catch (e) {
      logHook("adb sync error: " + (e && e.message ? e.message : e));
    }
  }

  window._s = async function (fps, _headsetId, resWidth) {
    try {
      var hz = Math.round(Number(fps));
      if (!Number.isFinite(hz) || hz < 60 || hz > 180) {
        logHook("_s ignored invalid fps=" + String(fps));
        return;
      }
      logHook("_s requested hz=" + hz + (resWidth !== undefined ? " resWidth=" + resWidth : ""));
      var cfg = readConfig();
      if (hz === 72) {
        try {
          cp.execFileSync(regExe, ["delete", regKey, "/v", "RefreshRate", "/f"], {
            windowsHide: true,
            timeout: 1500,
          });
          logHook("reg delete RefreshRate ok");
        } catch (e) {
          logHook("reg delete RefreshRate err: " + (e && e.message ? e.message : e));
        }
        cfg.activeHz = null;
      } else {
        cp.execFileSync(
          regExe,
          ["add", regKey, "/v", "RefreshRate", "/t", "REG_DWORD", "/d", String(hz), "/f"],
          { windowsHide: true, timeout: 1500 }
        );
        logHook("reg add RefreshRate=" + hz + " ok");
        cfg.activeHz = hz;
        var arr = Array.isArray(cfg.extraRates) ? cfg.extraRates : [];
        if (arr.indexOf(hz) === -1) {
          arr.push(hz);
          cfg.extraRates = arr.sort(function (a, b) { return a - b; });
        }
      }
      writeConfig(cfg);
      syncHeadsetAdb(cfg, hz);
    } catch (e) {
      logHook("_s error: " + (e && e.message ? e.message : e));
    }
  };
})();
"#;

pub struct JsPatchSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub old_variants: &'static [&'static [u8]],
    pub new_bytes: &'static [u8],
}

const CONFIRM_SAVE_PREV_V2: &[u8] = concat!(
    r#"d=0;"#,
    "                                                                                                                                                                     ",
    r#"try{a.length>1&&t!==i&&(this.setState({loading:!0}),top._s&&await _s(i,e.id),await(0,m.default)("/hardware/set_fps_settings",{headsetId:e.id,fps:i}).catch(()=>{}),s=!0),n!==r&&(this.setState({loading:!0}),await(0,u.setRenderResolution)(e.id,r),s=!0)"#
).as_bytes();

const CONFIRM_SAVE_NEW: &[u8] = concat!(
    r#"d=0;"#,
    "                                                                                                                              ",
    r#"try{const _r=r||(i===72?0:l[0]||2880);a.length>1&&t!==i&&(this.setState({loading:!0}),top._s&&await _s(i,e.id,_r),await(0,m.default)("/hardware/set_fps_settings",{headsetId:e.id,fps:i}).catch(()=>{}),s=!0),n!==_r&&(this.setState({loading:!0}),await(0,u.setRenderResolution)(e.id,_r),s=!0)"#
).as_bytes();

pub const ASAR_JS_PATCHES: &[JsPatchSpec] = &[
    JsPatchSpec {
        id: "fps_push_hook",
        label: "Inject unlocked refresh rates + active Hz into FPS_SETTINGS",
        old_variants: &[
            br#"{payloadType:"FPS_SETTINGS"},e=>{const t=[U({id:f.default.id},e)];(0,c.dispatch)(new D.RecordConstruct(f.default.getStoreKey(),t))}"#,
        ],
        new_bytes: br#"{payloadType:"FPS_SETTINGS"},e=>{c.dispatch(new D.RecordConstruct(f.default.getStoreKey(),[U({id:f.default.id},top._h?_h(e):e)])) }"#,
    },
    JsPatchSpec {
        id: "confirm_save_hook",
        label: "Sync UI refresh-rate selection to registry, convert Automatic resolution to fixed width on custom Hz & ignore IPC error",
        old_variants: &[
            br#"d=(0,p.logInfo)("Skyline",{selected_refresh_rate:i,selected_render_resolution:`${l[0]}x${l[1]}`,is_automatic_resolution:this._isAutomaticResolution(),type:"oculus_skyline_devices_set_advanced_gpp_settings"});try{a.length>2&&t!==i&&(this.setState({loading:!0}),await(0,m.default)("/hardware/set_fps_settings",{headsetId:e.id,fps:i}),s=!0),n!==r&&(this.setState({loading:!0}),await(0,u.setRenderResolution)(e.id,r),s=!0)"#,
            br#"d=(0,p.logInfo)("Skyline",{selected_refresh_rate:i,selected_render_resolution:`${l[0]}x${l[1]}`,is_automatic_resolution:this._isAutomaticResolution(),type:"oculus_skyline_devices_set_advanced_gpp_settings"});try{a.length>1&&t!==i&&(this.setState({loading:!0}),await(0,m.default)("/hardware/set_fps_settings",{headsetId:e.id,fps:i}),s=!0),n!==r&&(this.setState({loading:!0}),await(0,u.setRenderResolution)(e.id,r),s=!0)"#,
            CONFIRM_SAVE_PREV_V2,
        ],
        new_bytes: CONFIRM_SAVE_NEW,
    },
    JsPatchSpec {
        id: "allow_non_usb3_rates",
        label: "Keep refresh-rate selector unlocked on any connection (USB/Air Link)",
        old_variants: &[b"P||1===e.length;"],
        new_bytes: b"P||e.length>0  ;",
    },
    JsPatchSpec {
        id: "rec_fallback_toggle",
        label: "Fallback recommendations[72] on toggle automatic",
        old_variants: &[b"n?n[a.toString()]:t[0][0]"],
        new_bytes: b"n&&(n[a]||n[72])||t[0][0]",
    },
    JsPatchSpec {
        id: "rec_fallback_getres",
        label: "Fallback recommendations[72] in _getResolution",
        old_variants: &[b"this._isAutomaticResolution()?t[n.toString()]:a"],
        new_bytes: b"this._isAutomaticResolution()?t[n]||t[72]:a    ",
    },
    JsPatchSpec {
        id: "rec_fallback_mult",
        label: "Fallback recommendations[72] in _resolutionMultiplierLabel",
        old_variants: &[b"Number(n/e[t.toString()])"],
        new_bytes: b"Number(n/(e[t]||e[72]))  ",
    },
    JsPatchSpec {
        id: "rec_fallback_render",
        label: "Fallback recommendations[72] in render()",
        old_variants: &[b"g=f?l[d.toString()]:u,v=this._getResolutionIndex(g),k=this._getResolutionIndex(l[d.toString()])"],
        new_bytes: b"g=f?l[d]||l[72]:u,v=this._getResolutionIndex(g),k=this._getResolutionIndex(l[d]||l[72])        ",
    },
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiHookConfig {
    #[serde(rename = "extraRates")]
    pub extra_rates: Vec<u32>,
    #[serde(rename = "activeHz")]
    pub active_hz: Option<u32>,
    #[serde(rename = "headsetFamily", default)]
    pub headset_family: Option<String>,
    #[serde(rename = "adbPath", default)]
    pub adb_path: Option<String>,
    #[serde(default)]
    pub hook_exists: bool,
    #[serde(default)]
    pub hook_path: String,
    #[serde(default)]
    pub config_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AsarStatus {
    pub exists: bool,
    pub path: String,
    pub error: Option<String>,
    pub backup_exists: bool,
    pub version: String,
    pub patched: usize,
    pub pending: usize,
    pub unknown: usize,
    pub total: usize,
    pub details: Vec<(String, String)>,
}

struct PendingAsarPlan {
    status: AsarStatus,
    html_edit: Option<(u64, Vec<u8>)>,
    js_off: u64,
    js_sz: usize,
    js_edits: Vec<(usize, &'static [u8])>,
}

pub fn get_ui_hook_paths() -> (PathBuf, PathBuf) {
    let dir = get_oculus_local_dir();
    (
        dir.join("meta_link_hz_hook.js"),
        dir.join("meta_link_hz_config.json"),
    )
}

pub fn read_ui_hook_config() -> UiHookConfig {
    let (hook_js, cfg_path) = get_ui_hook_paths();
    let mut cfg = UiHookConfig {
        extra_rates: vec![90, 104],
        active_hz: None,
        headset_family: None,
        adb_path: None,
        hook_exists: hook_js.is_file(),
        hook_path: hook_js.to_string_lossy().to_string(),
        config_path: cfg_path.to_string_lossy().to_string(),
    };
    if let Ok(raw) = fs::read_to_string(&cfg_path) {
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            if let Some(arr) = val.get("extraRates").and_then(|v| v.as_array()) {
                cfg.extra_rates = arr
                    .iter()
                    .filter_map(|x| x.as_u64().map(|n| n as u32))
                    .collect();
            }
            cfg.active_hz = val.get("activeHz").and_then(|v| v.as_u64()).map(|n| n as u32);
            cfg.headset_family = val
                .get("headsetFamily")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            cfg.adb_path = val
                .get("adbPath")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
        }
    }
    cfg
}

pub fn write_ui_hook_files(
    extra_rates: &[u32],
    active_hz: Option<u32>,
    headset_family: Option<&str>,
    adb_path: Option<&str>,
) -> Result<(), String> {
    let (hook_js, cfg_path) = get_ui_hook_paths();
    let mut clean: Vec<u32> = extra_rates
        .iter()
        .copied()
        .filter(|&r| (60..=180).contains(&r))
        .collect();
    if let Some(hz) = active_hz {
        if (60..=180).contains(&hz) && !clean.contains(&hz) {
            clean.push(hz);
        }
    }
    clean.sort_unstable();
    clean.dedup();

    fs::write(&hook_js, HOOK_JS_SOURCE)
        .map_err(|e| format!("Failed to write {}: {e}", hook_js.display()))?;
    let json_val = serde_json::json!({
        "extraRates": clean,
        "activeHz": active_hz,
        "headsetFamily": headset_family,
        "adbPath": adb_path,
    });
    let serialized = serde_json::to_string_pretty(&json_val)
        .map_err(|e| format!("Failed to serialize UI hook config: {e}"))?;
    fs::write(&cfg_path, serialized)
        .map_err(|e| format!("Failed to write {}: {e}", cfg_path.display()))?;
    Ok(())
}

pub fn clear_ui_hook_active_hz() -> Result<bool, String> {
    let (_hook_js, cfg_path) = get_ui_hook_paths();
    if !cfg_path.is_file() {
        return Ok(false);
    }
    let cfg = read_ui_hook_config();
    if cfg.active_hz.is_none() {
        return Ok(false);
    }
    let json_val = serde_json::json!({
        "extraRates": cfg.extra_rates,
        "activeHz": Value::Null,
        "headsetFamily": cfg.headset_family,
        "adbPath": cfg.adb_path,
    });
    let serialized = serde_json::to_string_pretty(&json_val)
        .map_err(|e| format!("Failed to serialize UI hook config: {e}"))?;
    fs::write(&cfg_path, serialized)
        .map_err(|e| format!("Failed to update {}: {e}", cfg_path.display()))?;
    Ok(true)
}

pub fn remove_ui_hook_files() -> Vec<String> {
    let mut removed = Vec::new();
    let (hook_js, cfg_path) = get_ui_hook_paths();
    for p in [hook_js, cfg_path] {
        if p.is_file() && fs::remove_file(&p).is_ok() {
            removed.push(p.to_string_lossy().to_string());
        }
    }
    removed
}

pub fn find_app_asar(explicit: Option<&str>) -> PathBuf {
    if let Some(p) = explicit {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let mut cands = Vec::new();
    if let Some(base) = find_oculus_base() {
        cands.push(
            base.join("Support")
                .join("oculus-client")
                .join("resources")
                .join("app.asar"),
        );
    }
    cands.push(PathBuf::from(
        r"C:\Program Files\Oculus\Support\oculus-client\resources\app.asar",
    ));
    cands.push(PathBuf::from(
        r"C:\Program Files\Meta Horizon\Support\oculus-client\resources\app.asar",
    ));
    for c in &cands {
        if c.is_file() {
            return c.clone();
        }
    }
    cands.into_iter().next().unwrap()
}

fn locate_asar_file(file: &mut fs::File, rel_parts: &[&str]) -> Result<(u64, usize), String> {
    file.seek(SeekFrom::Start(0))
        .map_err(|e| format!("ASAR seek failed: {e}"))?;
    let mut hdr = [0u8; 16];
    file.read_exact(&mut hdr)
        .map_err(|e| format!("Failed to read ASAR header: {e}"))?;
    let json_size = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as usize;
    if json_size == 0 || json_size > 64 * 1024 * 1024 {
        return Err(format!("Invalid ASAR header size: {json_size}"));
    }
    let mut json_buf = vec![0u8; json_size];
    file.read_exact(&mut json_buf)
        .map_err(|e| format!("Failed to read ASAR index: {e}"))?;
    let mut node: Value =
        serde_json::from_slice(&json_buf).map_err(|e| format!("Invalid ASAR JSON: {e}"))?;

    for part in rel_parts {
        node = node
            .get("files")
            .and_then(|f| f.get(*part))
            .cloned()
            .ok_or_else(|| format!("Entry '{part}' missing inside app.asar"))?;
    }

    let offset_str = node
        .get("offset")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Missing offset in ASAR entry".to_string())?;
    let offset: u64 = offset_str
        .parse()
        .map_err(|_| format!("Invalid ASAR offset '{offset_str}'"))?;
    let size = node
        .get("size")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "Missing size in ASAR entry".to_string())? as usize;

    let base = 16u64 + (((json_size as u64) + 3) & !3);
    Ok((base + offset, size))
}

fn edit_outside_code<F>(html: &str, mut edit: F) -> String
where
    F: FnMut(&str) -> String,
{
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut pos = 0usize;

    while pos < html.len() {
        let next_script = lower[pos..].find("<script");
        let next_style = lower[pos..].find("<style");
        let next = match (next_script, next_style) {
            (Some(a), Some(b)) => Some((pos + a.min(b), a <= b)),
            (Some(a), None) => Some((pos + a, true)),
            (None, Some(b)) => Some((pos + b, false)),
            (None, None) => None,
        };
        let Some((tag_start, is_script)) = next else {
            out.push_str(&edit(&html[pos..]));
            break;
        };
        if tag_start > pos {
            out.push_str(&edit(&html[pos..tag_start]));
        }
        let close_tag = if is_script { "</script>" } else { "</style>" };
        if let Some(rel_end) = lower[tag_start..].find(close_tag) {
            let block_end = tag_start + rel_end + close_tag.len();
            out.push_str(&html[tag_start..block_end]);
            pos = block_end;
        } else {
            out.push_str(&html[tag_start..]);
            break;
        }
    }
    out
}

pub fn free_html_room(input: &str, need: usize) -> (String, usize) {
    let mut text = input.to_string();
    let mut freed = 0usize;

    for comment in HTML_CSS_COMMENTS {
        let count = text.matches(comment).count();
        if count > 0 {
            freed += count * comment.len();
            text = text.replace(comment, "");
        }
    }
    if freed >= need {
        return (text, freed);
    }

    text = edit_outside_code(&text, |chunk| {
        let mut res = String::with_capacity(chunk.len());
        let mut p = 0usize;
        while p < chunk.len() {
            if let Some(s) = chunk[p..].find("<!--") {
                res.push_str(&chunk[p..p + s]);
                let after = p + s + 4;
                if let Some(e) = chunk[after..].find("-->") {
                    freed += 4 + e + 3;
                    p = after + e + 3;
                } else {
                    res.push_str(&chunk[p + s..]);
                    p = chunk.len();
                }
            } else {
                res.push_str(&chunk[p..]);
                break;
            }
        }
        res
    });
    if freed >= need {
        return (text, freed);
    }

    text = edit_outside_code(&text, |chunk| {
        let mut res = String::with_capacity(chunk.len());
        let mut ws_run = 0usize;
        for ch in chunk.chars() {
            if ch.is_ascii_whitespace() {
                ws_run += 1;
                if ws_run == 1 {
                    res.push(ch);
                } else {
                    freed += 1;
                }
            } else {
                ws_run = 0;
                res.push(ch);
            }
        }
        res
    });

    (text, freed)
}

pub fn build_patched_main_html(raw_html: &[u8]) -> (&'static str, Option<Vec<u8>>, String) {
    if raw_html
        .windows(HTML_HOOK_SNIPPET.len())
        .any(|w| w == HTML_HOOK_SNIPPET.as_bytes())
    {
        return ("PATCHED", None, "main.html hook script present".to_string());
    }

    let text = String::from_utf8_lossy(raw_html).into_owned();
    let target = "performance.mark('mark_html_loaded');";
    if !text.contains(target) {
        return (
            "MISMATCH",
            None,
            "mark_html_loaded anchor missing in main.html".to_string(),
        );
    }

    let insertion = format!("{HTML_HOOK_SNIPPET}\n      ");
    let need = insertion.len();
    let (trimmed, freed) = free_html_room(&text, need);
    if freed < need {
        return (
            "MISMATCH",
            None,
            format!(
                "main.html has only {freed} of {need} spare bytes (client build differs)"
            ),
        );
    }

    let patched_text = trimmed.replacen(target, &format!("{insertion}{target}"), 1);
    let mut encoded = patched_text.into_bytes();
    if encoded.len() > raw_html.len() {
        return (
            "MISMATCH",
            None,
            format!("main.html overflow by {} bytes", encoded.len() - raw_html.len()),
        );
    }
    let diff = raw_html.len() - encoded.len();
    if diff > 0 {
        let end_tag = b"</html>";
        if let Some(pos) = encoded
            .windows(end_tag.len())
            .rposition(|w| w == end_tag)
        {
            let mut padded = Vec::with_capacity(raw_html.len());
            padded.extend_from_slice(&encoded[..pos]);
            padded.resize(padded.len() + diff, b' ');
            padded.extend_from_slice(&encoded[pos..]);
            encoded = padded;
        } else {
            encoded.resize(encoded.len() + diff, b' ');
        }
    }

    if encoded.len() != raw_html.len() {
        return (
            "MISMATCH",
            None,
            "main.html byte length mismatch after padding".to_string(),
        );
    }

    (
        "UNPATCHED",
        Some(encoded),
        "main.html ready for V2 hook injection".to_string(),
    )
}

fn count_subslice(haystack: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() || haystack.len() < needle.len() {
        return 0;
    }
    let mut count = 0usize;
    let mut i = 0usize;
    while i + needle.len() <= haystack.len() {
        if &haystack[i..i + needle.len()] == needle {
            count += 1;
            i += needle.len();
        } else {
            i += 1;
        }
    }
    count
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn plan_asar_patches(asar_path: &Path) -> PendingAsarPlan {
    let path_str = asar_path.to_string_lossy().to_string();
    let total = 1 + ASAR_JS_PATCHES.len();
    let backup_exists = PathBuf::from(format!("{path_str}.bak")).is_file();

    if !asar_path.is_file() {
        return PendingAsarPlan {
            status: AsarStatus {
                exists: false,
                path: path_str,
                error: Some("app.asar not found".to_string()),
                backup_exists,
                version: "missing".to_string(),
                patched: 0,
                pending: 0,
                unknown: 0,
                total,
                details: Vec::new(),
            },
            html_edit: None,
            js_off: 0,
            js_sz: 0,
            js_edits: Vec::new(),
        };
    }

    let read_res = (|| -> Result<(u64, Vec<u8>, u64, Vec<u8>), String> {
        let mut f = fs::File::open(asar_path)
            .map_err(|e| format!("Could not open app.asar: {e}"))?;
        let (html_off, html_sz) = locate_asar_file(&mut f, &["output", "main.html"])?;
        let (js_off, js_sz) = locate_asar_file(&mut f, &["output", "main.js"])?;
        let mut raw_html = vec![0u8; html_sz];
        f.seek(SeekFrom::Start(html_off))
            .map_err(|e| format!("ASAR seek main.html failed: {e}"))?;
        f.read_exact(&mut raw_html)
            .map_err(|e| format!("ASAR read main.html failed: {e}"))?;
        let mut raw_js = vec![0u8; js_sz];
        f.seek(SeekFrom::Start(js_off))
            .map_err(|e| format!("ASAR seek main.js failed: {e}"))?;
        f.read_exact(&mut raw_js)
            .map_err(|e| format!("ASAR read main.js failed: {e}"))?;
        Ok((html_off, raw_html, js_off, raw_js))
    })();

    let (html_off, raw_html, js_off, raw_js) = match read_res {
        Ok(v) => v,
        Err(e) => {
            return PendingAsarPlan {
                status: AsarStatus {
                    exists: true,
                    path: path_str,
                    error: Some(e),
                    backup_exists,
                    version: "error".to_string(),
                    patched: 0,
                    pending: 0,
                    unknown: 0,
                    total,
                    details: Vec::new(),
                },
                html_edit: None,
                js_off: 0,
                js_sz: 0,
                js_edits: Vec::new(),
            };
        }
    };

    let mut details = Vec::new();
    let mut js_edits = Vec::new();
    let mut patched = 0usize;
    let mut pending = 0usize;
    let mut unknown = 0usize;

    let (html_state, new_html, html_msg) = build_patched_main_html(&raw_html);
    details.push((html_state.to_string(), html_msg));
    match html_state {
        "PATCHED" => patched += 1,
        "UNPATCHED" => pending += 1,
        _ => unknown += 1,
    }
    let html_edit = new_html.map(|b| (html_off, b));

    for spec in ASAR_JS_PATCHES {
        let c_new = count_subslice(&raw_js, spec.new_bytes);
        if c_new == 1 {
            patched += 1;
            details.push(("PATCHED".to_string(), format!("{}: {}", spec.id, spec.label)));
            continue;
        }
        let mut matched: Option<(&[u8], usize)> = None;
        let mut len_error = false;
        for &old_b in spec.old_variants {
            if old_b.len() != spec.new_bytes.len() {
                unknown += 1;
                details.push((
                    "MISMATCH".to_string(),
                    format!(
                        "{}: internal length mismatch {} vs {}",
                        spec.id,
                        old_b.len(),
                        spec.new_bytes.len()
                    ),
                ));
                len_error = true;
                break;
            }
            if count_subslice(&raw_js, old_b) == 1 {
                if let Some(pos) = find_subslice(&raw_js, old_b) {
                    matched = Some((old_b, pos));
                    break;
                }
            }
        }
        if len_error {
            continue;
        }
        if let Some((_old_b, pos)) = matched {
            pending += 1;
            js_edits.push((pos, spec.new_bytes));
            details.push(("UNPATCHED".to_string(), format!("{}: {}", spec.id, spec.label)));
        } else {
            unknown += 1;
            details.push((
                "MISMATCH".to_string(),
                format!("{}: pattern missing (new={c_new})", spec.id),
            ));
        }
    }

    let version = if unknown > 0 {
        "mismatch"
    } else if patched == total {
        "v2"
    } else if patched >= 4 && pending > 0 {
        "v1-upgrade-available"
    } else {
        "stock"
    }
    .to_string();

    PendingAsarPlan {
        status: AsarStatus {
            exists: true,
            path: path_str,
            error: None,
            backup_exists,
            version,
            patched,
            pending,
            unknown,
            total,
            details,
        },
        html_edit,
        js_off,
        js_sz: raw_js.len(),
        js_edits,
    }
}

pub fn check_asar_status(asar_path: &Path) -> AsarStatus {
    plan_asar_patches(asar_path).status
}

pub fn apply_asar_patch(asar_path: &Path) -> Result<String, String> {
    let plan = plan_asar_patches(asar_path);
    if !plan.status.exists {
        return Err(format!("app.asar not found: {}", asar_path.display()));
    }
    if let Some(err) = plan.status.error {
        return Err(format!("Could not read app.asar: {err}"));
    }
    if plan.status.unknown > 0 {
        let bad: Vec<String> = plan
            .status
            .details
            .iter()
            .filter(|(s, _)| s == "MISMATCH")
            .map(|(_, d)| d.clone())
            .collect();
        return Err(format!("Pattern mismatch in app.asar: {}", bad.join("; ")));
    }
    if plan.status.pending == 0 {
        return Ok(format!(
            "Meta Horizon UI is already up to date (V2 {}/{}).",
            plan.status.patched, plan.status.total
        ));
    }

    let bak_path = PathBuf::from(format!("{}.bak", asar_path.display()));
    if !bak_path.is_file() {
        fs::copy(asar_path, &bak_path)
            .map_err(|e| format!("Failed to create app.asar.bak backup: {e}"))?;
    }

    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(asar_path)
        .map_err(|e| format!("Cannot open app.asar for writing (admin rights required): {e}"))?;

    let mut applied = 0usize;
    if let Some((html_off, new_html)) = plan.html_edit {
        f.seek(SeekFrom::Start(html_off))
            .map_err(|e| format!("Seek main.html failed: {e}"))?;
        f.write_all(&new_html)
            .map_err(|e| format!("Write main.html failed: {e}"))?;
        applied += 1;
    }

    if !plan.js_edits.is_empty() {
        let mut js_buf = vec![0u8; plan.js_sz];
        f.seek(SeekFrom::Start(plan.js_off))
            .map_err(|e| format!("Seek main.js failed: {e}"))?;
        f.read_exact(&mut js_buf)
            .map_err(|e| format!("Read main.js failed: {e}"))?;
        for (idx, new_bytes) in &plan.js_edits {
            js_buf[*idx..*idx + new_bytes.len()].copy_from_slice(new_bytes);
            applied += 1;
        }
        f.seek(SeekFrom::Start(plan.js_off))
            .map_err(|e| format!("Seek main.js write failed: {e}"))?;
        f.write_all(&js_buf)
            .map_err(|e| format!("Write main.js failed: {e}"))?;
    }

    f.flush().map_err(|e| format!("Flush app.asar failed: {e}"))?;
    Ok(format!(
        "Applied {applied} V2 patches to the Meta Horizon UI ({}).",
        asar_path.display()
    ))
}

pub fn revert_asar_patch(asar_path: &Path) -> Result<String, String> {
    let bak_path = PathBuf::from(format!("{}.bak", asar_path.display()));
    if !bak_path.is_file() {
        return Err(format!("Backup not found: {}", bak_path.display()));
    }
    fs::copy(&bak_path, asar_path)
        .map_err(|e| format!("Failed to restore {}: {e}", asar_path.display()))?;
    Ok(format!(
        "Restored {} from {}.",
        asar_path.display(),
        bak_path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_patch_lengths_match_exactly() {
        for spec in ASAR_JS_PATCHES {
            for &old_b in spec.old_variants {
                assert_eq!(
                    old_b.len(),
                    spec.new_bytes.len(),
                    "patch '{}' length mismatch",
                    spec.id
                );
            }
        }
    }

    #[test]
    fn html_patch_preserves_length_with_css_comments() {
        let html = format!(
            "<html><head><style>{}</style><script>\n      performance.mark('mark_html_loaded');\n    </script></head><body></body></html>",
            HTML_CSS_COMMENTS.join("\n")
        );
        let raw = html.as_bytes();
        let (st, patched, msg) = build_patched_main_html(raw);
        assert_eq!(st, "UNPATCHED", "{msg}");
        let bytes = patched.unwrap();
        assert_eq!(bytes.len(), raw.len());
        let (st2, _, _) = build_patched_main_html(&bytes);
        assert_eq!(st2, "PATCHED");
    }

    #[test]
    fn html_patch_falls_back_to_comments_and_whitespace() {
        let html = "<html><head><!-- this is a long HTML comment padding space inside main.html header for newer client builds --><style>body{margin:0;}</style><script>\n      performance.mark('mark_html_loaded');\n    </script></head><body>   \n   </body></html>";
        let raw = html.as_bytes();
        let (st, patched, msg) = build_patched_main_html(raw);
        assert_eq!(st, "UNPATCHED", "{msg}");
        let bytes = patched.unwrap();
        assert_eq!(bytes.len(), raw.len());
        assert!(std::str::from_utf8(&bytes).unwrap().contains(HTML_HOOK_SNIPPET));
    }

    #[test]
    fn confirm_save_hook_upgrades_stock_and_prev_v2_safely() {
        let spec = ASAR_JS_PATCHES
            .iter()
            .find(|s| s.id == "confirm_save_hook")
            .expect("confirm_save_hook must exist");
        assert_eq!(spec.old_variants.len(), 3);
        let new_str = std::str::from_utf8(spec.new_bytes).unwrap();
        assert!(new_str.contains("const _r=r||(i===72?0:l[0]||2880);"));
        assert!(new_str.contains("_s(i,e.id,_r)"));
        assert!(new_str.contains("setRenderResolution)(e.id,_r)"));
        assert_eq!(new_str.len(), 418);
        for &old_b in spec.old_variants {
            assert_eq!(old_b.len(), 418);
        }
    }
}
