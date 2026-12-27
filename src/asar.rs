use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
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

pub const HOOK_JS_SOURCE: &str = r##"// Meta Horizon Link Custom Refresh Rate UI Hook (managed by UnLinked)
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

  var DEFAULT_Q1_RATES = [72, 90, 104];
  var DEFAULT_QPRO_RATES = [72, 90, 100, 110, 120, 144, 165, 180];
  var DEFAULT_Q3_RATES = [144, 165, 200, 207, 240];
  var SCALING_THRESHOLD_HZ = 207;
  var MIN_HZ = 60;
  var MAX_HZ = 240;

  var lastPayloadLog = "";
  var knownFamilyById = {};
  var lastQ3Id = null;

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

  logHook("hook loaded v4.1 (coexisting q1/qpro/q3, regExe=" + regExe + ")");

  function readConfig() {
    try {
      var cfg = JSON.parse(fs.readFileSync(cfgPath, "utf8"));
      if (!cfg || typeof cfg !== "object") cfg = {};
      if (!Array.isArray(cfg.extraRates)) cfg.extraRates = DEFAULT_Q1_RATES.slice();
      if (!Array.isArray(cfg.qproExtraRates)) cfg.qproExtraRates = DEFAULT_QPRO_RATES.slice();
      if (!Array.isArray(cfg.q3ExtraRates)) cfg.q3ExtraRates = DEFAULT_Q3_RATES.slice();
      if (!cfg.activeHzMap || typeof cfg.activeHzMap !== "object") cfg.activeHzMap = {};
      return cfg;
    } catch (e) {
      return {
        extraRates: DEFAULT_Q1_RATES.slice(),
        qproExtraRates: DEFAULT_QPRO_RATES.slice(),
        q3ExtraRates: DEFAULT_Q3_RATES.slice(),
        enabledHeadsets: ["quest1", "questpro", "quest3"],
        activeHz: null,
        activeHzMap: {},
        customHz: null,
      };
    }
  }

  function getEnabledHeadsets(cfg) {
    if (cfg && Array.isArray(cfg.enabledHeadsets)) return cfg.enabledHeadsets;
    if (cfg && typeof cfg.headsetFamily === "string" && cfg.headsetFamily) {
      return [cfg.headsetFamily];
    }
    return ["quest1", "questpro", "quest3"];
  }

  function isHeadsetEnabled(cfg, fam) {
    return getEnabledHeadsets(cfg).indexOf(fam) >= 0;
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

  function classifyHeadset(hid, arr) {
    var list = Array.isArray(arr) ? arr.map(Number).filter(Number.isFinite) : [];
    var has80 = list.indexOf(80) >= 0;
    var has120 = list.indexOf(120) >= 0;
    var hasQProMarker = list.indexOf(100) >= 0 || list.indexOf(110) >= 0 || list.indexOf(180) >= 0;
    var hasQ1Marker = list.indexOf(104) >= 0;
    var maxVal = list.length ? Math.max.apply(null, list) : 72;

    var fam = null;
    if (hasQProMarker || (has80 && !has120 && maxVal <= 90)) {
      fam = "questpro";
    } else if (has120) {
      fam = "quest3";
    } else if (hasQ1Marker || maxVal <= 72 || (!has80 && maxVal <= 90)) {
      fam = "quest1";
    } else if (knownFamilyById[hid]) {
      fam = knownFamilyById[hid];
    } else {
      fam = "quest1";
    }
    knownFamilyById[hid] = fam;
    if (fam === "quest3") lastQ3Id = hid;
    return fam;
  }

  function maxHzForFamily(fam) {
    if (fam === "quest3") return 240;
    if (fam === "questpro") return 180;
    return 104;
  }

  function extrasForFamily(cfg, fam) {
    if (fam === "quest3") {
      var q3 = Array.isArray(cfg.q3ExtraRates) ? cfg.q3ExtraRates.slice() : DEFAULT_Q3_RATES.slice();
      var customHz = typeof cfg.customHz === "number" ? Math.round(cfg.customHz) : null;
      if (customHz && customHz >= MIN_HZ && customHz <= MAX_HZ && q3.indexOf(customHz) === -1) {
        q3.push(customHz);
      }
      return q3;
    }
    if (fam === "questpro") {
      return Array.isArray(cfg.qproExtraRates) ? cfg.qproExtraRates.slice() : DEFAULT_QPRO_RATES.slice();
    }
    return Array.isArray(cfg.extraRates) ? cfg.extraRates.slice() : DEFAULT_Q1_RATES.slice();
  }

  function scalingForHz(hz) {
    return hz > SCALING_THRESHOLD_HZ ? 1 : 0;
  }

  var STREAM_KEYS = ["BitrateMbps", "DBR", "DBRMax", "EncodeWidth", "AppWidth", "HEVC", "NumSlices"];

  function readRegStreamOverrides() {
    var out = {};
    for (var i = 0; i < STREAM_KEYS.length; i++) {
      var k = STREAM_KEYS[i];
      var v = readRegDword(regKey, k);
      if (v !== null && Number.isFinite(v)) out[k] = v;
    }
    return out;
  }

  function isLikelyQ3Stream(ov) {
    if (!ov || typeof ov !== "object") return false;
    if (ov.NumSlices === 5) return true;
    if (typeof ov.EncodeWidth === "number" && ov.EncodeWidth >= 2784) return true;
    if (typeof ov.BitrateMbps === "number" && ov.BitrateMbps >= 150) return true;
    return false;
  }

  function applyRegStreamOverrides(ov) {
    var src = ov && typeof ov === "object" ? ov : {};
    for (var i = 0; i < STREAM_KEYS.length; i++) {
      var k = STREAM_KEYS[i];
      if (typeof src[k] === "number" && Number.isFinite(src[k])) {
        try {
          cp.execFileSync(regExe, ["add", regKey, "/v", k, "/t", "REG_DWORD", "/d", String(Math.round(src[k])), "/f"], {
            windowsHide: true,
            timeout: 1500,
          });
        } catch (e) {}
      } else {
        try {
          cp.execFileSync(regExe, ["delete", regKey, "/v", k, "/f"], {
            windowsHide: true,
            timeout: 1500,
          });
        } catch (e) {}
      }
    }
  }

  var DEFAULT_Q1_STREAM = {
    EncodeWidth: 2064,
    BitrateMbps: 120,
    DBR: 0,
    DBRMax: 250,
    HEVC: 0,
    NumSlices: 5
  };

  function swapStreamProfileForFamily(cfg, fam) {
    if (!cfg || (fam !== "quest1" && fam !== "questpro" && fam !== "quest3")) return false;
    if (!cfg.streamMap || typeof cfg.streamMap !== "object") cfg.streamMap = {};
    if (!cfg.streamMap.quest3 && cfg.q3StreamBackup && typeof cfg.q3StreamBackup === "object") {
      cfg.streamMap.quest3 = Object.assign({}, cfg.q3StreamBackup);
    }
    var prevFam = typeof cfg.activeStreamFamily === "string" ? cfg.activeStreamFamily.toLowerCase() : null;
    if (prevFam === fam) return false;

    var curOv = readRegStreamOverrides();
    if (prevFam === "quest1" || prevFam === "questpro" || prevFam === "quest3") {
      if (Object.keys(curOv).length > 0) {
        cfg.streamMap[prevFam] = curOv;
      } else {
        delete cfg.streamMap[prevFam];
      }
    } else if (isLikelyQ3Stream(curOv)) {
      cfg.streamMap.quest3 = curOv;
    }

    var targetOv;
    if (fam === "quest1") {
      var q1Saved = cfg.streamMap.quest1;
      if (q1Saved && typeof q1Saved === "object" && Object.keys(q1Saved).length > 0) {
        targetOv = q1Saved;
      } else {
        targetOv = Object.assign({}, DEFAULT_Q1_STREAM);
        cfg.streamMap.quest1 = Object.assign({}, DEFAULT_Q1_STREAM);
      }
    } else {
      targetOv = cfg.streamMap[fam] && typeof cfg.streamMap[fam] === "object" ? cfg.streamMap[fam] : {};
    }
    applyRegStreamOverrides(targetOv);
    cfg.activeStreamFamily = fam;
    writeConfig(cfg);
    logHook("stream profile swap: " + (prevFam || "none") + " -> " + fam + " target=" + JSON.stringify(targetOv));
    return true;
  }

  window._h = function (payload) {
    try {
      if (!payload || typeof payload !== "object") return payload;
      var cfg = readConfig();
      var enabled = getEnabledHeadsets(cfg);
      var regHz = readRegHz(cfg);
      var famByHid = {};
      var detectedFams = [];

      if (payload.availableValues && typeof payload.availableValues === "object") {
        Object.keys(payload.availableValues).forEach(function (hid) {
          var arr = Array.isArray(payload.availableValues[hid])
            ? payload.availableValues[hid].slice()
            : [72];
          var fam = classifyHeadset(hid, arr);
          famByHid[hid] = fam;
          if (detectedFams.indexOf(fam) < 0) detectedFams.push(fam);
          if (enabled.indexOf(fam) < 0) return;

          var famMax = maxHzForFamily(fam);
          var extras = extrasForFamily(cfg, fam);
          var mapHz = cfg.activeHzMap && typeof cfg.activeHzMap[fam] === "number" ? cfg.activeHzMap[fam] : null;
          if (mapHz && mapHz >= MIN_HZ && mapHz <= famMax) extras.push(mapHz);
          if (typeof regHz === "number" && regHz >= MIN_HZ && regHz <= famMax && extras.indexOf(regHz) >= 0) {
            // Keep selected rate visible if it belongs to this headset's enabled range
          }

          var seen = {};
          arr.concat(extras).forEach(function (v) {
            var n = Number(v);
            if (Number.isFinite(n) && n >= MIN_HZ && n <= famMax) {
              seen[Math.round(n)] = true;
            }
          });
          payload.availableValues[hid] = Object.keys(seen)
            .map(Number)
            .sort(function (a, b) { return a - b; });
        });
      }

      // Per-headset isolation: never let Quest 3's 5-slice/EncodeWidth/Bitrate overrides leak onto Quest 1 or Quest Pro.
      if (detectedFams.length === 1) {
        var activeFam = detectedFams[0];
        if (swapStreamProfileForFamily(cfg, activeFam)) {
          cfg = readConfig();
        }
        var targetFamHz = cfg.activeHzMap && typeof cfg.activeHzMap[activeFam] === "number" ? cfg.activeHzMap[activeFam] : null;
        if (typeof regHz === "number" && regHz > maxHzForFamily(activeFam)) {
          if (targetFamHz && targetFamHz >= MIN_HZ && targetFamHz <= maxHzForFamily(activeFam)) {
            try {
              cp.execFileSync(regExe, ["add", regKey, "/v", "RefreshRate", "/t", "REG_DWORD", "/d", String(targetFamHz), "/f"], { windowsHide: true, timeout: 1500 });
              regHz = targetFamHz;
              cfg.activeHz = targetFamHz;
              cfg.headsetFamily = activeFam;
              writeConfig(cfg);
              logHook("clamped RefreshRate for " + activeFam + " -> " + targetFamHz + "Hz");
            } catch (e) {}
          } else {
            try {
              cp.execFileSync(regExe, ["delete", regKey, "/v", "RefreshRate", "/f"], { windowsHide: true, timeout: 1500 });
              regHz = null;
              cfg.activeHz = null;
              cfg.headsetFamily = activeFam;
              writeConfig(cfg);
              logHook("cleared out-of-range RefreshRate for " + activeFam);
            } catch (e) {}
          }
        } else if (
          targetFamHz &&
          targetFamHz >= MIN_HZ &&
          targetFamHz <= maxHzForFamily(activeFam) &&
          cfg.headsetFamily &&
          cfg.headsetFamily !== activeFam &&
          regHz !== targetFamHz
        ) {
          try {
            cp.execFileSync(regExe, ["add", regKey, "/v", "RefreshRate", "/t", "REG_DWORD", "/d", String(targetFamHz), "/f"], { windowsHide: true, timeout: 1500 });
            regHz = targetFamHz;
            cfg.activeHz = targetFamHz;
            cfg.headsetFamily = activeFam;
            writeConfig(cfg);
            logHook("restored RefreshRate for " + activeFam + " -> " + targetFamHz + "Hz");
          } catch (e) {}
        }
      }

      if (payload.settings && typeof payload.settings === "object") {
        Object.keys(payload.settings).forEach(function (hid) {
          var avail = payload.availableValues && payload.availableValues[hid];
          var fam = famByHid[hid] || classifyHeadset(hid, avail);
          if (enabled.indexOf(fam) < 0) return;
          var famMax = maxHzForFamily(fam);
          var mapHz = cfg.activeHzMap && typeof cfg.activeHzMap[fam] === "number" ? cfg.activeHzMap[fam] : null;
          var chosen = (mapHz && mapHz >= MIN_HZ && mapHz <= famMax) ? mapHz : (typeof regHz === "number" && regHz >= MIN_HZ && regHz <= famMax ? regHz : null);
          if (chosen && (!Array.isArray(avail) || avail.indexOf(chosen) >= 0)) {
            payload.settings[hid] = chosen;
          }
        });
      }

      var sig = JSON.stringify({
        enabled: enabled,
        famByHid: famByHid,
        availableValues: payload.availableValues || null,
        settings: payload.settings || null,
        regHz: regHz,
        activeHzMap: cfg.activeHzMap || {},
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

  function resolveAdbExe(cfg) {
    var cands = [];
    if (cfg && typeof cfg.adbPath === "string" && cfg.adbPath.trim()) {
      cands.push(cfg.adbPath.trim());
    }
    cands.push(path.join(oculusDir, "adb.exe"));
    cands.push(path.join(oculusDir, "platform-tools", "adb.exe"));
    var pathVar = process.env.PATH || "";
    pathVar.split(path.delimiter).forEach(function (dir) {
      if (dir && dir.trim()) cands.push(path.join(dir.trim(), "adb.exe"));
    });
    if (process.env.LOCALAPPDATA) {
      cands.push(path.join(process.env.LOCALAPPDATA, "Android", "Sdk", "platform-tools", "adb.exe"));
      cands.push(path.join(process.env.LOCALAPPDATA, "SideQuest", "platform-tools", "adb.exe"));
    }
    if (process.env.USERPROFILE) {
      cands.push(path.join(process.env.USERPROFILE, "platform-tools", "adb.exe"));
    }
    cands.push("C:\\platform-tools\\adb.exe");
    for (var i = 0; i < cands.length; i++) {
      try {
        if (fs.existsSync(cands[i])) return cands[i];
      } catch (e) {}
    }
    return null;
  }

  function pickQuestSerial(devicesOut) {
    var lines = String(devicesOut || "").split(/\r?\n/).slice(1);
    for (var i = 0; i < lines.length; i++) {
      var line = lines[i].trim();
      if (!line) continue;
      var parts = line.split(/\s+/);
      if (parts.length < 2 || parts[1] !== "device") continue;
      var low = line.toLowerCase();
      if (
        low.indexOf("device:monterey") >= 0 ||
        low.indexOf("device:seacliff") >= 0 ||
        low.indexOf("device:eureka") >= 0 ||
        low.indexOf("product:vr_monterey") >= 0 ||
        low.indexOf("product:seacliff") >= 0 ||
        low.indexOf("product:eureka") >= 0
      ) {
        return parts[0];
      }
    }
    return null;
  }

  function syncHeadsetAdb(cfg, hz) {
    try {
      var adbExe = resolveAdbExe(cfg);
      if (!adbExe) {
        logHook("adb sync skipped (adb.exe not found)");
        return;
      }
      var scaling = scalingForHz(hz);
      var cmd =
        "DEV=$(getprop ro.product.device); " +
        "setprop debug.oculus.allRefreshRates 1; " +
        "setprop debug.oculus.refreshRate " + hz + "; " +
        "if [ \"$DEV\" = \"eureka\" ]; then " +
        "setprop debug.oculus.forceDisplayScaling " + scaling + "; " +
        "elif [ \"$DEV\" = \"monterey\" ]; then " +
        "setprop debug.sf.refresh_rate " + hz + " 2>/dev/null || true; " +
        "settings put global peak_refresh_rate " + hz + " 2>/dev/null || true; " +
        "settings put global min_refresh_rate " + hz + " 2>/dev/null || true; " +
        "settings put system peak_refresh_rate " + hz + " 2>/dev/null || true; " +
        "settings put system min_refresh_rate " + hz + " 2>/dev/null || true; " +
        "Q1CAL='FB=/sys/class/graphics/fb0; " +
        "if [ -w \"$FB/blank\" ] && [ -w \"$FB/dynamic_fps\" ]; then " +
        "MAX=$(awk -F= \"/^max_fps=/{print \\$2}\" \"$FB/msm_fb_panel_info\" 2>/dev/null | tr -d \" \\r\\n\"); " +
        "if [ -z \"$MAX\" ] || [ " + hz + " -le \"$MAX\" ]; then " +
        "PREV=$(cat /dev/.q1_link_panel_calibrated 2>/dev/null | tr -d \" \\r\\n\"); " +
        "CUR=$(cat \"$FB/dynamic_fps\" 2>/dev/null | tr -d \" \\r\\n\"); " +
        "NEED=0; " +
        "if [ \"$PREV\" != \"" + hz + "\" ]; then NEED=1; fi; " +
        "if [ -n \"$CUR\" ] && [ \"$CUR\" != \"" + hz + "\" ]; then NEED=1; fi; " +
        "if [ \"$NEED\" -eq 1 ]; then " +
        "WA=0; grep -q alive \"$FB/msm_fb_panel_status\" 2>/dev/null && WA=1; " +
        "if [ \"$WA\" -eq 0 ]; then echo 0 > \"$FB/blank\" 2>/dev/null || true; sleep 0.25; fi; " +
        "echo " + hz + " > \"$FB/dynamic_fps\" 2>/dev/null || true; " +
        "echo 4 > \"$FB/blank\" 2>/dev/null || true; sleep 0.45; " +
        "echo " + hz + " > \"$FB/dynamic_fps\" 2>/dev/null || true; " +
        "echo 0 > \"$FB/blank\" 2>/dev/null || true; sleep 0.35; " +
        "echo " + hz + " > \"$FB/dynamic_fps\" 2>/dev/null || true; " +
        "if [ \"$WA\" -eq 0 ]; then sleep 0.2; echo 4 > \"$FB/blank\" 2>/dev/null || true; fi; " +
        "echo " + hz + " > /dev/.q1_link_panel_calibrated; echo CAL; fi; fi; fi'; " +
        "if [ \"$(id -u)\" = \"0\" ]; then sh -c \"$Q1CAL\"; " +
        "elif command -v su >/dev/null 2>&1; then su -c \"$Q1CAL\" 2>/dev/null || true; fi; " +
        "elif [ \"$DEV\" = \"seacliff\" ]; then " +
        "setprop debug.sf.refresh_rate " + hz + " 2>/dev/null || true; " +
        "settings put global peak_refresh_rate " + hz + " 2>/dev/null || true; " +
        "settings put global min_refresh_rate " + hz + " 2>/dev/null || true; " +
        "settings put system peak_refresh_rate " + hz + " 2>/dev/null || true; " +
        "settings put system min_refresh_rate " + hz + " 2>/dev/null || true; " +
        "fi; " +
        "echo OK:$DEV:" + hz + ":" + scaling;

      cp.execFile(adbExe, ["devices", "-l"], { windowsHide: true, timeout: 3000 }, function (devErr, devOut) {
        if (devErr) {
          logHook("adb devices failed for " + hz + "Hz: " + (devErr.message || devErr));
          return;
        }
        var serial = pickQuestSerial(devOut);
        if (!serial) {
          logHook("adb sync skipped for " + hz + "Hz (no Quest connected)");
          return;
        }
        cp.execFile(adbExe, ["-s", serial, "shell", cmd], { windowsHide: true, timeout: 7000 }, function (err, stdout, stderr) {
          if (err) {
            logHook("adb sync failed [" + serial + "] for " + hz + "Hz: " + (err.message || err) + (stderr ? " | " + String(stderr).trim() : ""));
          } else {
            logHook("adb sync ok [" + serial + "] " + String(stdout || "").trim());
          }
        });
      });
    } catch (e) {
      logHook("adb sync error: " + (e && e.message ? e.message : e));
    }
  }

  function isWatcherAlive() {
    try {
      var pidPath = path.join(oculusDir, "unlinked_watch.pid");
      if (!fs.existsSync(pidPath)) return false;
      var pid = parseInt(String(fs.readFileSync(pidPath, "utf8")).trim(), 10);
      if (!Number.isFinite(pid) || pid <= 0) return false;
      process.kill(pid, 0);
      return true;
    } catch (e) {
      return false;
    }
  }

  function restartLinkDetached(cfg) {
    var now = Date.now();
    if (window.__q3LastRestartAt && now - window.__q3LastRestartAt < 6000) {
      logHook("restartLinkDetached debounced (" + (now - window.__q3LastRestartAt) + "ms since last)");
      return false;
    }
    var exe = resolveUnlinkedExe(cfg);
    if (!exe) {
      logHook("restartLinkDetached skipped: UnLinked.exe path not registered");
      return false;
    }
    window.__q3LastRestartAt = now;
    try {
      var child = cp.spawn(exe, ["--restart-link-service"], {
        detached: true,
        stdio: "ignore",
        windowsHide: true,
      });
      if (child && typeof child.unref === "function") child.unref();
      logHook("spawned detached --restart-link-service via " + exe);
      return true;
    } catch (e) {
      window.__q3LastRestartAt = 0;
      logHook("restartLinkDetached error: " + (e && e.message ? e.message : e));
      return false;
    }
  }

  window._s = async function (fps, headsetId, resWidth, skipAutoRestart) {
    try {
      var hz = Math.round(Number(fps));
      if (!Number.isFinite(hz) || hz < MIN_HZ || hz > MAX_HZ) {
        logHook("_s ignored invalid fps=" + String(fps));
        return;
      }
      var scaling = scalingForHz(hz);
      logHook("_s requested hz=" + hz + " scaling=" + scaling + (headsetId ? " hid=" + headsetId : "") + (resWidth !== undefined ? " resWidth=" + resWidth : ""));
      var cfg = readConfig();
      var fam = (headsetId && knownFamilyById[headsetId]) || (hz > 180 ? "quest3" : (cfg.headsetFamily || "quest1"));
      if (!cfg.activeHzMap || typeof cfg.activeHzMap !== "object") cfg.activeHzMap = {};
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
        cfg.headsetFamily = fam;
        delete cfg.activeHzMap[fam];
      } else {
        cp.execFileSync(
          regExe,
          ["add", regKey, "/v", "RefreshRate", "/t", "REG_DWORD", "/d", String(hz), "/f"],
          { windowsHide: true, timeout: 1500 }
        );
        if (fam === "quest3" && hz > 120) {
          if (!cfg.streamMap || typeof cfg.streamMap !== "object") cfg.streamMap = {};
          var q3Ov = cfg.streamMap.quest3 && typeof cfg.streamMap.quest3 === "object" ? Object.assign({}, cfg.streamMap.quest3) : {};
          q3Ov.NumSlices = 5;
          q3Ov.HEVC = 0;
          cfg.streamMap.quest3 = q3Ov;
          cfg.activeStreamFamily = "quest3";
          try {
            cp.execFileSync(regExe, ["add", regKey, "/v", "NumSlices", "/t", "REG_DWORD", "/d", "5", "/f"], { windowsHide: true, timeout: 1500 });
            cp.execFileSync(regExe, ["add", regKey, "/v", "HEVC", "/t", "REG_DWORD", "/d", "0", "/f"], { windowsHide: true, timeout: 1500 });
          } catch (e) {}
        }
        logHook("reg add RefreshRate=" + hz + " ok (fam=" + fam + ")");
        cfg.activeHz = hz;
        cfg.headsetFamily = fam;
        cfg.activeHzMap[fam] = hz;
        if (fam === "quest3" && isHeadsetEnabled(cfg, "quest3") && hz > 104) {
          var q3Arr = Array.isArray(cfg.q3ExtraRates) ? cfg.q3ExtraRates : DEFAULT_Q3_RATES.slice();
          if (DEFAULT_Q3_RATES.indexOf(hz) === -1) {
            cfg.customHz = hz;
          }
          if (q3Arr.indexOf(hz) === -1) {
            q3Arr.push(hz);
            cfg.q3ExtraRates = q3Arr.sort(function (a, b) { return a - b; });
          }
        }
      }
      writeConfig(cfg);
      syncHeadsetAdb(cfg, hz);
      updateCustomBoxStatus();

      // Preset radio save in Meta Horizon Link triggers set_fps_settings, which restarts OVRServer_x64.exe.
      // If the Keep Active watcher isn't running, OVRServer restarts without ovr_timing_hook.dll and hits -6100.
      if (fam === "quest3" && hz > 120 && resWidth !== undefined && !skipAutoRestart && !isWatcherAlive()) {
        restartLinkDetached(cfg);
      }
    } catch (e) {
      logHook("_s error: " + (e && e.message ? e.message : e));
    }
  };

  function updateCustomBoxStatus() {
    try {
      var input = document.getElementById("q3-custom-hz-input");
      var badge = document.getElementById("q3-custom-hz-badge");
      if (!input) return;
      var hz = Math.round(Number(input.value));
      var valid = Number.isFinite(hz) && hz >= MIN_HZ && hz <= MAX_HZ;
      input.style.borderColor = valid ? "rgba(255,255,255,0.22)" : "#ff6b6b";
      if (badge) {
        if (valid && hz > SCALING_THRESHOLD_HZ) {
          badge.textContent = "Scaled";
          badge.style.display = "inline";
        } else {
          badge.style.display = "none";
        }
      }
    } catch (e) {}
  }

  function enableNativeSaveButton() {
    try {
      var saveBtn = getNativeSaveButton();
      if (!saveBtn) return;
      saveBtn.disabled = false;
      saveBtn.removeAttribute("disabled");
      saveBtn.setAttribute("aria-disabled", "false");
      saveBtn.classList.remove("button--disabled");
      saveBtn.style.pointerEvents = "auto";
      saveBtn.style.opacity = "1";
    } catch (e) {}
  }

  function getNativeSaveButton() {
    var btns = document.querySelectorAll(".graphics-preferences__modal-buttons button");
    if (!btns || !btns.length) return null;
    for (var i = 0; i < btns.length; i++) {
      if (btns[i].classList.contains("button--primary")) return btns[i];
    }
    for (var j = 0; j < btns.length; j++) {
      if (!btns[j].classList.contains("button--secondary")) return btns[j];
    }
    return btns[btns.length - 1];
  }

  function attachNativeSaveListener() {
    var saveBtn = getNativeSaveButton();
    if (!saveBtn || saveBtn.__q3SaveBound) return;
    saveBtn.__q3SaveBound = true;
    saveBtn.addEventListener("click", async function (ev) {
      try {
        var customRadio = document.getElementById("q3-custom-hz-radio");
        var customInput = document.getElementById("q3-custom-hz-input");
        var cfg = readConfig();
        var useCustom = !!(customRadio && customRadio.checked && customInput);
        var needRestart = !!window.__q3PendingEncodeRestart;
        if (useCustom) {
          var hz = Math.round(Number(customInput.value));
          if (!Number.isFinite(hz) || hz < MIN_HZ || hz > MAX_HZ) {
            ev.preventDefault();
            ev.stopPropagation();
            customInput.style.borderColor = "#ff6b6b";
            return;
          }
          ev.preventDefault();
          ev.stopPropagation();
          window.__q3PendingEncodeRestart = false;
          await window._s(hz, lastQ3Id, undefined, true);
          updateQ3HzWarning(hz);
          restartLinkDetached(cfg);
          return;
        }
        if (needRestart) {
          window.__q3PendingEncodeRestart = false;
          if (!isWatcherAlive()) {
            restartLinkDetached(cfg);
          } else {
            logHook("native save: watcher alive, skipping duplicate restartLinkDetached");
          }
        }
      } catch (e) {
        logHook("native save hook error: " + (e && e.message ? e.message : e));
      }
    }, true);
  }

  function syncCustomRadioVisual() {
    var customRadio = document.getElementById("q3-custom-hz-radio");
    var dot = document.getElementById("q3-custom-hz-dot");
    var inner = document.getElementById("q3-custom-hz-dot-inner");
    if (!customRadio || !dot || !inner) return;
    if (customRadio.checked) {
      dot.style.background = "#3D76F7";
      inner.style.opacity = "1";
    } else {
      dot.style.background = "rgba(255,255,255,0.22)";
      inner.style.opacity = "0";
    }
  }

  function detectModalFamily(optionsDiv, cfg) {
    var radios = optionsDiv ? optionsDiv.querySelectorAll('input[type="radio"]') : [];
    var vals = [];
    for (var i = 0; i < radios.length; i++) {
      if (radios[i].id === "q3-custom-hz-radio") continue;
      var n = Number(radios[i].value);
      if (Number.isFinite(n) && n > 0) vals.push(n);
    }
    if (vals.length > 0) {
      var has120 = vals.indexOf(120) >= 0;
      var has104 = vals.indexOf(104) >= 0;
      var hasQPro = vals.indexOf(100) >= 0 || vals.indexOf(110) >= 0 || vals.indexOf(180) >= 0;
      var maxV = Math.max.apply(null, vals);
      if (maxV > 180 || (has120 && !hasQPro)) return "quest3";
      if (hasQPro) return "questpro";
      if (has104 || maxV <= 104) return "quest1";
    }
    if (cfg && typeof cfg.activeStreamFamily === "string") return cfg.activeStreamFamily.toLowerCase();
    return (cfg && cfg.headsetFamily) || "quest1";
  }

  function injectCustomHzWidget() {
    try {
      var existing = document.getElementById("q3-custom-hz-box");
      var existingAdv = document.getElementById("q3-adv-box");
      var existingWarn = document.getElementById("q3-hz-warn");
      var cfg = readConfig();
      var optionsDiv = document.querySelector(".graphics-preferences__modal-refresh-rate-options");
      if (!optionsDiv) return;

      var modalFam = detectModalFamily(optionsDiv, cfg);
      if (!isHeadsetEnabled(cfg, modalFam)) {
        if (existing && existing.parentNode) existing.parentNode.removeChild(existing);
        if (existingWarn && existingWarn.parentNode) existingWarn.parentNode.removeChild(existingWarn);
        if (existingAdv && existingAdv.parentNode) existingAdv.parentNode.removeChild(existingAdv);
        return;
      }

      attachNativeSaveListener();

      var refLabel =
        document.querySelector(".graphics-preferences__modal-graphics-performance-slider-label") ||
        document.querySelector(".graphics-preferences__modal-graphics-performance-label") ||
        document.querySelector(".graphics-preferences__modal-refresh-rate-label");
      var refCs = refLabel ? window.getComputedStyle(refLabel) : null;
      var refBtn = document.querySelector(".graphics-preferences__modal-buttons button");
      var refBtnCs = refBtn ? window.getComputedStyle(refBtn) : null;
      var optCs = window.getComputedStyle(optionsDiv);
      var ml = (optCs && optCs.marginLeft && optCs.marginLeft !== "0px") ? optCs.marginLeft : "16px";
      var mr = (optCs && optCs.marginRight && optCs.marginRight !== "0px") ? optCs.marginRight : "16px";

      // Ensure stream profile matches this headset when modal opens
      if (swapStreamProfileForFamily(cfg, modalFam)) {
        cfg = readConfig();
      } else if (modalFam === "quest1") {
        var q1Cur = cfg.streamMap && cfg.streamMap.quest1;
        var hasQ1Saved = !!(q1Cur && typeof q1Cur === "object" && Object.keys(q1Cur).length > 0);
        if (!hasQ1Saved && Object.keys(readRegStreamOverrides()).length === 0) {
          if (!cfg.streamMap || typeof cfg.streamMap !== "object") cfg.streamMap = {};
          cfg.streamMap.quest1 = Object.assign({}, DEFAULT_Q1_STREAM);
          cfg.activeStreamFamily = "quest1";
          applyRegStreamOverrides(DEFAULT_Q1_STREAM);
          writeConfig(cfg);
          logHook("seeded default Quest 1 stream profile: " + JSON.stringify(DEFAULT_Q1_STREAM));
        }
      }

      // Quest 1 / Quest Pro: NO Custom Hz row and NO >165 Hz warning — ONLY the per-headset Advanced submenu!
      if (modalFam !== "quest3") {
        if (existing && existing.parentNode) existing.parentNode.removeChild(existing);
        if (existingWarn && existingWarn.parentNode) existingWarn.parentNode.removeChild(existingWarn);
        if (existingAdv && existingAdv.dataset && existingAdv.dataset.fam !== modalFam && existingAdv.parentNode) {
          existingAdv.parentNode.removeChild(existingAdv);
          existingAdv = null;
        }
        if (cfg.uiMode === "app") {
          if (existingAdv && existingAdv.parentNode) existingAdv.parentNode.removeChild(existingAdv);
          return;
        }
        if (!existingAdv) {
          injectQuest3WarningAndAdvanced(optionsDiv, optionsDiv, refCs, refBtnCs, ml, mr, modalFam);
        }
        return;
      }

      // Quest 3: Custom Hz inline radio + >165 Hz warning + Advanced submenu
      if (existingAdv && existingAdv.dataset && existingAdv.dataset.fam !== "quest3" && existingAdv.parentNode) {
        existingAdv.parentNode.removeChild(existingAdv);
        existingAdv = null;
      }
      if (existing) {
        if (cfg.uiMode === "app") {
          if (existingAdv && existingAdv.parentNode) existingAdv.parentNode.removeChild(existingAdv);
        } else if (!existingAdv) {
          injectQuest3WarningAndAdvanced(optionsDiv, existing, refCs, refBtnCs, ml, mr, "quest3");
        }
        return;
      }

      if (!document.getElementById("q3-custom-hz-style")) {
        var st = document.createElement("style");
        st.id = "q3-custom-hz-style";
        st.textContent =
          "#q3-custom-hz-input::-webkit-outer-spin-button," +
          "#q3-custom-hz-input::-webkit-inner-spin-button{-webkit-appearance:none;margin:0;}" +
          "#q3-custom-hz-input:focus{border-color:#3D76F7!important;}";
        document.head.appendChild(st);
      }

      // Measure native radio label styling to align inline Custom Hz radio identically
      var nativeRadioLabel = optionsDiv.querySelector("label");
      var nativeRadioCs = nativeRadioLabel ? window.getComputedStyle(nativeRadioLabel) : null;

      var cfgRead = readConfig();
      var regHz = readRegHz(cfgRead);
      var isCustomInitial =
        typeof cfgRead.customHz === "number" &&
        DEFAULT_Q3_RATES.indexOf(cfgRead.customHz) === -1 &&
        [72, 80, 90, 120].indexOf(cfgRead.customHz) === -1;
      var initialHz = (typeof cfgRead.customHz === "number" ? cfgRead.customHz : (typeof regHz === "number" && regHz > 120 ? regHz : ""));

      // Inline native radio row: (o) [ 180 ] Hz  — matches Marco's sketch & Meta's radio list
      var box = document.createElement("label");
      box.id = "q3-custom-hz-box";
      box.setAttribute("aria-label", "Custom Hz");
      box.style.cssText =
        "display:flex;align-items:center;gap:10px;cursor:pointer;" +
        "margin:0;padding:0;background:transparent;border:none;" +
        "font-family:" + (nativeRadioCs ? nativeRadioCs.fontFamily : (refCs ? refCs.fontFamily : "inherit")) + ";" +
        "font-size:" + (nativeRadioCs ? nativeRadioCs.fontSize : "14px") + ";" +
        "font-weight:" + (nativeRadioCs ? nativeRadioCs.fontWeight : "600") + ";" +
        "color:" + (nativeRadioCs ? nativeRadioCs.color : "#ffffff") + ";";

      var customRadio = document.createElement("input");
      customRadio.id = "q3-custom-hz-radio";
      customRadio.type = "radio";
      customRadio.value = "custom";
      customRadio.checked = isCustomInitial && regHz === cfgRead.customHz;
      customRadio.style.cssText = "position:absolute;opacity:0;width:0;height:0;pointer-events:none;";

      var dot = document.createElement("span");
      dot.id = "q3-custom-hz-dot";
      dot.style.cssText =
        "position:relative;display:inline-flex;align-items:center;justify-content:center;flex-shrink:0;" +
        "width:16px;height:16px;border-radius:50%;background:rgba(255,255,255,0.22);transition:background-color 150ms;";
      var dotInner = document.createElement("span");
      dotInner.id = "q3-custom-hz-dot-inner";
      dotInner.style.cssText =
        "width:6px;height:6px;border-radius:50%;background:#ffffff;opacity:0;transition:opacity 150ms;";
      dot.appendChild(dotInner);

      var input = document.createElement("input");
      input.id = "q3-custom-hz-input";
      input.type = "number";
      input.min = String(MIN_HZ);
      input.max = String(MAX_HZ);
      input.step = "1";
      input.placeholder = "Hz";
      input.value = initialHz === "" ? "" : String(initialHz);
      input.title = "Custom Hz (" + MIN_HZ + "–" + MAX_HZ + ")";
      input.style.cssText =
        "width:58px;height:28px;padding:0 6px;box-sizing:border-box;" +
        "border-radius:5.33px;border:1px solid rgba(255,255,255,0.22);" +
        "background:rgba(0,0,0,0.24);color:#ffffff;" +
        "font-family:inherit;font-size:13px;font-weight:600;text-align:center;outline:none;";

      var unitLbl = document.createElement("span");
      unitLbl.textContent = "Hz";
      unitLbl.style.cssText = "color:inherit;font-size:inherit;font-weight:inherit;";

      var badge = document.createElement("span");
      badge.id = "q3-custom-hz-badge";
      badge.style.cssText = "display:none;font-size:12px;font-weight:400;color:rgba(255,255,255,0.6);margin-left:2px;";
      badge.textContent = "Scaled";

      function selectCustomRadio() {
        customRadio.checked = true;
        var nativeRadios = optionsDiv.querySelectorAll('input[type="radio"]');
        for (var j = 0; j < nativeRadios.length; j++) {
          if (nativeRadios[j] !== customRadio) nativeRadios[j].checked = false;
        }
        syncCustomRadioVisual();
        var hzVal = Math.round(Number(input.value));
        if (Number.isFinite(hzVal) && hzVal >= MIN_HZ && hzVal <= MAX_HZ) {
          updateQ3HzWarning(hzVal);
          enableNativeSaveButton();
        }
      }

      customRadio.addEventListener("change", function () {
        if (customRadio.checked) selectCustomRadio();
      });
      dot.addEventListener("click", function (ev) {
        ev.preventDefault();
        ev.stopPropagation();
        selectCustomRadio();
        input.focus();
      });
      input.addEventListener("focus", function () {
        selectCustomRadio();
      });
      input.addEventListener("input", function () {
        updateCustomBoxStatus();
        selectCustomRadio();
      });
      input.addEventListener("keydown", function (ev) {
        if (ev.key === "Enter") {
          ev.preventDefault();
          var saveBtn = getNativeSaveButton();
          if (saveBtn && !saveBtn.disabled) saveBtn.click();
        }
      });

      optionsDiv.addEventListener("change", function (ev) {
        try {
          var t = ev && ev.target;
          if (t && t.type === "radio" && t !== customRadio) {
            customRadio.checked = false;
            syncCustomRadioVisual();
            var val = Math.round(Number(t.value));
            if (Number.isFinite(val) && val >= MIN_HZ && val <= MAX_HZ) {
              updateQ3HzWarning(val);
            }
          }
        } catch (e) {}
      });

      box.appendChild(customRadio);
      box.appendChild(dot);
      box.appendChild(input);
      box.appendChild(unitLbl);
      box.appendChild(badge);

      // Append directly inside the native refresh-rate radio list!
      optionsDiv.appendChild(box);
      syncCustomRadioVisual();
      updateCustomBoxStatus();
      injectQuest3WarningAndAdvanced(optionsDiv, optionsDiv, refCs, refBtnCs, ml, mr, "quest3");
      attachNativeSaveListener();
      logHook("injected inline native radio Custom Hz row");
    } catch (e) {
      logHook("injectCustomHzWidget error: " + (e && e.message ? e.message : e));
    }
  }

  function readRegDword(keyPath, valName) {
    try {
      var out = cp.execFileSync(regExe, ["query", keyPath, "/v", valName], {
        encoding: "utf8",
        windowsHide: true,
        timeout: 1500,
      });
      var re = new RegExp(valName + "\\s+REG_DWORD\\s+0x([0-9a-fA-F]+)", "i");
      var m = out.match(re);
      if (m) return parseInt(m[1], 16);
    } catch (e) {}
    return null;
  }

  function readPredState() {
    try {
      var p = path.join(process.env.LOCALAPPDATA || "", "LinkPred", "pred_state.json");
      var obj = JSON.parse(fs.readFileSync(p, "utf8"));
      if (obj && typeof obj === "object") return obj;
    } catch (e) {}
    return { preset: "off", custom_offset_ms: 0.0 };
  }

  function resolveUnlinkedExe(cfg) {
    if (cfg && typeof cfg.unlinkedExePath === "string" && cfg.unlinkedExePath.trim()) {
      try {
        if (fs.existsSync(cfg.unlinkedExePath.trim())) return cfg.unlinkedExePath.trim();
      } catch (e) {}
    }
    return null;
  }

  function runUnlinkedCli(cfg, args, cb) {
    var exe = resolveUnlinkedExe(cfg);
    if (!exe) {
      if (cb) cb(new Error("UnLinked.exe path not registered yet - open UnLinked once."), "");
      return false;
    }
    try {
      cp.execFile(exe, args, { windowsHide: true, timeout: 60000 }, function (err, stdout, stderr) {
        var out = String(stdout || "").trim() || String(stderr || "").trim();
        if (err) {
          logHook("cli " + args.join(" ") + " failed: " + (err.message || err) + (out ? " | " + out : ""));
          if (cb) cb(err, out);
        } else {
          logHook("cli " + args.join(" ") + " ok: " + out);
          if (cb) cb(null, out);
        }
      });
      return true;
    } catch (e) {
      if (cb) cb(e, "");
      return false;
    }
  }

  function updateQ3HzWarning(hz) {
    try {
      var warn = document.getElementById("q3-hz-warn");
      var warnText = document.getElementById("q3-hz-warn-text");
      if (!warn || !warnText) return;
      var n = Math.round(Number(hz));
      if (!Number.isFinite(n) || n <= 165) {
        warn.style.display = "none";
        return;
      }
      var budget = (1000.0 / n).toFixed(2);
      if (n > 170) {
        warn.style.borderColor = "rgba(226,109,118,0.55)";
        warnText.textContent = n + " Hz (" + budget + " ms/frame): may stutter or ghost above ~170 Hz.";
      } else {
        warn.style.borderColor = "rgba(223,162,89,0.55)";
        warnText.textContent = n + " Hz (" + budget + " ms/frame): near decoder limit.";
      }
      warn.style.display = "flex";
    } catch (e) {}
  }

  function writeFamilyStreamKeys(fam, updates) {
    try {
      var cfg = readConfig();
      if (!cfg.streamMap || typeof cfg.streamMap !== "object") cfg.streamMap = {};
      var cur = cfg.streamMap[fam] && typeof cfg.streamMap[fam] === "object"
        ? Object.assign({}, cfg.streamMap[fam])
        : {};
      Object.keys(updates).forEach(function (k) {
        var val = updates[k];
        if (val === null || val === undefined) {
          delete cur[k];
          try {
            cp.execFileSync(regExe, ["delete", regKey, "/v", k, "/f"], { windowsHide: true, timeout: 1500 });
          } catch (e) {}
        } else {
          var n = Math.round(Number(val));
          cur[k] = n;
          try {
            cp.execFileSync(regExe, ["add", regKey, "/v", k, "/t", "REG_DWORD", "/d", String(n), "/f"], { windowsHide: true, timeout: 1500 });
          } catch (e) {}
        }
      });
      if (Object.keys(cur).length > 0) cfg.streamMap[fam] = cur;
      else delete cfg.streamMap[fam];
      cfg.activeStreamFamily = fam;
      writeConfig(cfg);
      return true;
    } catch (e) {
      logHook("writeFamilyStreamKeys error: " + (e && e.message ? e.message : e));
      return false;
    }
  }

  function injectQuest3WarningAndAdvanced(optionsDiv, customBox, refCs, refBtnCs, ml, mr, modalFam) {
    try {
      if (!customBox || !customBox.parentNode) return;
      var fam = (modalFam === "quest1" || modalFam === "questpro" || modalFam === "quest3") ? modalFam : "quest3";
      var isQ3 = fam === "quest3";
      var isQ1 = fam === "quest1";
      var cfg = readConfig();
      var fontFam = refCs ? refCs.fontFamily : "'Segoe UI','San Francisco',-apple-system,BlinkMacSystemFont,'Arial',sans-serif";
      var txtCol = "#ffffff";
      var mutedCol = "rgba(255,255,255,0.6)";
      var lineCol = "rgba(255,255,255,0.1)";
      var metaBlue = "#3D76F7";       // sampled directly from Meta Link radio/slider fill
      var metaPrimary = "#005bb7";    // exact .button primary color from app.asar
      var metaToggleOn = "#00A6FF";   // sampled directly from real Quest 3 drawer toggle switch
      var metaSecBg = "rgba(255,255,255,0.2)"; // exact .button--secondary from app.asar
      var btnRad = "5.33px";          // exact .button border-radius from app.asar
      var btnBg = metaSecBg;
      var btnBdr = "0";
      var chevronDownSvg = '<svg width="12" height="12" viewBox="0 0 12 12" fill="none" style="margin-left:5px;vertical-align:-1px;"><path d="M2.5 4.5L6 8L9.5 4.5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>';
      var chevronRightSvg = '<svg width="12" height="12" viewBox="0 0 12 12" fill="none" style="margin-left:5px;vertical-align:-1px;"><path d="M4.5 2.5L8 6L4.5 9.5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>';

      if (!document.getElementById("q3-adv-style")) {
        var advSt = document.createElement("style");
        advSt.id = "q3-adv-style";
        advSt.textContent =
          "#q3-adv-box input[type=range]{-webkit-appearance:none;appearance:none;width:100%;height:2px;border-radius:1px;background:rgba(255,255,255,0.2);outline:none;cursor:pointer;margin:8px 0;}" +
          "#q3-adv-box input[type=range]::-webkit-slider-thumb{-webkit-appearance:none;appearance:none;width:12px;height:12px;border-radius:50%;background:#ffffff;border:0;cursor:pointer;}" +
          "#q3-adv-box button:hover{filter:brightness(1.14);}" +
          "#q3-adv-box button:active{filter:brightness(0.92);}" +
          "#q3-hz-warn button:hover{filter:brightness(1.14);}" +
          "#q3-adv-box .q3-toggle{position:relative;display:inline-flex;align-items:center;width:40px;height:22px;border-radius:999px;border:0;padding:2px;box-sizing:border-box;cursor:pointer;transition:background-color 150ms ease;}" +
          "#q3-adv-box .q3-toggle-knob{width:18px;height:18px;border-radius:50%;background:#ffffff;transition:transform 150ms ease;pointer-events:none;}";
        document.head.appendChild(advSt);
      }

      if (isQ3 && !document.getElementById("q3-hz-warn")) {
        var warn = document.createElement("div");
        warn.id = "q3-hz-warn";
        warn.style.cssText =
          "display:none;align-items:center;justify-content:space-between;gap:12px;" +
          "margin:0 " + mr + " 14px " + ml + ";padding:8px 12px;border-radius:" + btnRad + ";" +
          "background:rgba(230,16,16,0.12);border:1px solid rgba(230,16,16,0.38);" +
          "font-family:" + fontFam + ";font-size:12.5px;line-height:1.35;color:#ff8080;";

        var warnText = document.createElement("span");
        warnText.id = "q3-hz-warn-text";
        warnText.style.cssText = "flex:1;";

        var dropBtn = document.createElement("button");
        dropBtn.type = "button";
        dropBtn.textContent = "165 Hz";
        dropBtn.style.cssText =
          "flex-shrink:0;height:28px;padding:0 14px;border-radius:" + btnRad + ";border:0;cursor:pointer;" +
          "background:" + metaPrimary + ";color:#ffffff;font-family:" + fontFam + ";font-size:12.5px;font-weight:600;transition:background-color 150ms;";
        dropBtn.addEventListener("click", async function (ev) {
          ev.preventDefault();
          ev.stopPropagation();
          var inp = document.getElementById("q3-custom-hz-input");
          if (inp) {
            inp.value = "165";
            updateCustomBoxStatus();
          }
          var cr = document.getElementById("q3-custom-hz-radio");
          if (cr) {
            cr.checked = false;
            syncCustomRadioVisual();
          }
          dropBtn.disabled = true;
          dropBtn.textContent = "...";
          await window._s(165, lastQ3Id, undefined, true);
          updateQ3HzWarning(165);
          var restarted = runUnlinkedCli(readConfig(), ["--restart-link-service"], function () {
            dropBtn.disabled = false;
            dropBtn.textContent = "165 Hz";
          });
          if (!restarted) {
            dropBtn.disabled = false;
            dropBtn.textContent = "165 Hz";
          }
        });

        warn.appendChild(warnText);
        warn.appendChild(dropBtn);
        customBox.parentNode.insertBefore(warn, customBox.nextSibling);

        optionsDiv.addEventListener("change", function (ev) {
          var t = ev && ev.target;
          if (t && t.type === "radio") updateQ3HzWarning(Number(t.value));
        });
        var cinp = document.getElementById("q3-custom-hz-input");
        if (cinp) {
          cinp.addEventListener("input", function () { updateQ3HzWarning(Number(cinp.value)); });
        }
        var initRegHz = readRegHz(cfg);
        if (typeof initRegHz === "number") updateQ3HzWarning(initRegHz);
      }

      // Per-headset "Advanced" submenu directly inside Meta Horizon Link (when uiMode is not "app")
      var existingAdv = document.getElementById("q3-adv-box");
      if (cfg.uiMode === "app") {
        if (existingAdv && existingAdv.parentNode) existingAdv.parentNode.removeChild(existingAdv);
        return;
      }
      if (existingAdv) return;

      var wrap = document.createElement("div");
      wrap.id = "q3-adv-box";
      wrap.dataset.fam = fam;
      wrap.style.cssText =
        "margin:" + (isQ3 ? "0" : "10px") + " " + mr + " 14px " + ml + ";padding:0;background:transparent;border:none;" +
        "font-family:" + fontFam + ";color:" + txtCol + ";";

      var hdr = document.createElement("div");
      hdr.style.cssText =
        "display:flex;align-items:center;justify-content:space-between;padding:4px 0;";

      var advLbl = document.createElement("span");
      advLbl.textContent = "Advanced";
      advLbl.style.cssText =
        "font-size:" + (refCs ? refCs.fontSize : "14px") + ";" +
        "font-weight:" + (refCs ? refCs.fontWeight : "400") + ";" +
        "color:" + txtCol + ";";

      var toggleBtn = document.createElement("button");
      toggleBtn.id = "q3-adv-toggle";
      toggleBtn.type = "button";
      toggleBtn.innerHTML = "Show" + chevronRightSvg;
      toggleBtn.style.cssText =
        "display:inline-flex;align-items:center;height:28px;padding:0 12px;cursor:pointer;border-radius:" + btnRad + ";" +
        "border:" + btnBdr + ";background:" + btnBg + ";color:" + txtCol + ";" +
        "font-family:" + fontFam + ";font-size:13px;font-weight:600;transition:background-color 150ms;";

      hdr.appendChild(advLbl);
      hdr.appendChild(toggleBtn);
      wrap.appendChild(hdr);

      var panel = document.createElement("div");
      panel.id = "q3-adv-panel";
      panel.style.cssText =
        "display:none;margin-top:10px;padding:14px 0 8px 0;background:transparent;" +
        "border-top:1px solid " + lineCol + ";border-bottom:1px solid " + lineCol + ";" +
        "font-size:14px;line-height:1.35;";

      // Read strictly from this headset's own profile in streamMap
      var famProf = (cfg.streamMap && cfg.streamMap[fam] && typeof cfg.streamMap[fam] === "object")
        ? cfg.streamMap[fam]
        : (cfg.activeStreamFamily === fam ? readRegStreamOverrides() : {});

      var curEncRaw = typeof famProf.EncodeWidth === "number" ? famProf.EncodeWidth : null;
      var curEnc = isQ3
        ? (curEncRaw === null ? 3664 : (curEncRaw === 0 ? null : curEncRaw))
        : (curEncRaw === 0 ? null : curEncRaw);
      var bpsMin = isQ3 ? 100 : 50;
      var bpsMax = isQ1 ? 250 : 300;
      var curBpsRaw = typeof famProf.BitrateMbps === "number" ? famProf.BitrateMbps : null;
      var curBps = isQ3
        ? Math.max(bpsMin, Math.min(bpsMax, curBpsRaw || 200))
        : (curBpsRaw ? Math.max(bpsMin, Math.min(bpsMax, curBpsRaw)) : null);
      var curHevc = typeof famProf.HEVC === "number" ? famProf.HEVC : null;
      var curSlices = typeof famProf.NumSlices === "number" ? famProf.NumSlices : null;
      var curDbr = typeof famProf.DBR === "number" ? famProf.DBR === 1 : null;
      var curAswDis = readRegDword("HKLM\\Software\\Oculus", "AswDisabled");
      var curAswOn = curAswDis === 0;
      var predSt = readPredState();
      var curPred = String(predSt.preset || "off").toLowerCase();
      var curPredOff = Number(predSt.custom_offset_ms || 0);
      if (!Number.isFinite(curPredOff)) curPredOff = 0;

      function paintRangeTrack(el) {
        var mn = Number(el.min || 0);
        var mx = Number(el.max || 100);
        var v = Number(el.value || mn);
        var pct = mx > mn ? ((v - mn) / (mx - mn)) * 100 : 0;
        el.style.background =
          "linear-gradient(to right, " + metaBlue + " 0%, " + metaBlue + " " + pct + "%, rgba(255,255,255,0.2) " + pct + "%, rgba(255,255,255,0.2) 100%)";
      }

      var statusEl = document.createElement("div");
      statusEl.style.cssText = "font-size:12px;color:" + mutedCol + ";min-height:16px;";
      function setStatus(msg, col) {
        statusEl.textContent = msg;
        statusEl.style.color = col || mutedCol;
      }

      function makeChipRow(items, getActive, onPick) {
        var row = document.createElement("div");
        row.style.cssText =
          "display:flex;gap:3px;padding:3px;border-radius:" + btnRad + ";" +
          "background:rgba(255,255,255,0.08);border:0;";
        var btns = [];
        function refresh() {
          var act = getActive();
          for (var k = 0; k < btns.length; k++) {
            var isSel = btns[k].val === act;
            btns[k].el.style.background = isSel ? metaBlue : "transparent";
            btns[k].el.style.color = isSel ? "#ffffff" : mutedCol;
            btns[k].el.style.fontWeight = isSel ? "600" : "400";
          }
        }
        items.forEach(function (it) {
          var b = document.createElement("button");
          b.type = "button";
          b.textContent = it.label;
          b.style.cssText =
            "flex:1;height:28px;border:0;border-radius:3.5px;cursor:pointer;font-family:" + fontFam + ";font-size:12.5px;transition:background-color 150ms,color 150ms;";
          b.addEventListener("click", function (ev) {
            ev.preventDefault();
            ev.stopPropagation();
            onPick(it.val);
            refresh();
          });
          row.appendChild(b);
          btns.push({ val: it.val, el: b });
        });
        refresh();
        return { row: row, refresh: refresh };
      }

      // Quest 1 / Quest Pro: Codec & Slices controls (per-headset, never locked to Q3's 5-slice H.264)
      if (!isQ3) {
        var codecHdr = document.createElement("div");
        codecHdr.style.cssText = "display:flex;justify-content:space-between;align-items:center;margin-bottom:8px;";
        var codecTitle = document.createElement("span");
        codecTitle.textContent = "Video Codec";
        codecTitle.style.cssText = "font-size:14px;font-weight:400;color:" + txtCol + ";";
        var codecMeta = document.createElement("span");
        codecMeta.style.cssText = "font-size:12.5px;color:" + mutedCol + ";";
        function updateCodecHint() {
          codecMeta.textContent = curHevc === null ? "Auto (default)" : (curHevc === 1 ? "HEVC (H.265)" : "H.264 (AVC)");
        }
        codecHdr.appendChild(codecTitle);
        codecHdr.appendChild(codecMeta);
        panel.appendChild(codecHdr);
        var codecChips = makeChipRow(
          [
            { label: "Auto", val: null },
            { label: "H.264", val: 0 },
            { label: "HEVC", val: 1 },
          ],
          function () { return curHevc; },
          function (val) {
            curHevc = val;
            updateCodecHint();
            writeFamilyStreamKeys(fam, { HEVC: val });
            window.__q3PendingEncodeRestart = true;
            enableNativeSaveButton();
            setStatus("Saved. Click Ok / Save & Restart.", mutedCol);
          }
        );
        updateCodecHint();
        panel.appendChild(codecChips.row);

        var sliceHdr = document.createElement("div");
        sliceHdr.style.cssText = "display:flex;justify-content:space-between;align-items:center;margin:14px 0 8px 0;";
        var sliceTitle = document.createElement("span");
        sliceTitle.textContent = "Encoding Slices";
        sliceTitle.style.cssText = "font-size:14px;font-weight:400;color:" + txtCol + ";";
        var sliceMeta = document.createElement("span");
        sliceMeta.style.cssText = "font-size:12.5px;color:" + mutedCol + ";";
        function updateSliceHint() {
          if (curSlices === null) sliceMeta.textContent = "Auto (default)";
          else sliceMeta.textContent = curSlices + (curSlices === 1 ? " slice" : " slices");
        }
        sliceHdr.appendChild(sliceTitle);
        sliceHdr.appendChild(sliceMeta);
        panel.appendChild(sliceHdr);
        var sliceChips = makeChipRow(
          [
            { label: "Auto", val: null },
            { label: "1", val: 1 },
            { label: "2", val: 2 },
            { label: "3", val: 3 },
            { label: "4", val: 4 },
            { label: "5", val: 5 },
          ],
          function () { return curSlices; },
          function (val) {
            curSlices = val;
            updateSliceHint();
            writeFamilyStreamKeys(fam, { NumSlices: val });
            window.__q3PendingEncodeRestart = true;
            enableNativeSaveButton();
            setStatus("Saved. Click Ok / Save & Restart.", mutedCol);
          }
        );
        updateSliceHint();
        panel.appendChild(sliceChips.row);
      }

      // 1. Encode Width (per-headset presets!)
      var encHdr = document.createElement("div");
      encHdr.style.cssText = "display:flex;justify-content:space-between;align-items:center;margin:" + (isQ3 ? "0" : "14px") + " 0 8px 0;";
      var encTitle = document.createElement("span");
      encTitle.textContent = "Encode Width";
      encTitle.style.cssText = "font-size:14px;font-weight:400;color:" + txtCol + ";";
      var encMeta = document.createElement("span");
      encMeta.style.cssText = "font-size:12.5px;color:" + mutedCol + ";";
      encHdr.appendChild(encTitle);
      encHdr.appendChild(encMeta);
      panel.appendChild(encHdr);

      function updateEncHint() {
        if (curEnc === null) encMeta.textContent = "Default";
        else if (isQ1) {
          encMeta.textContent = curEnc <= 2064 ? "104 Hz sweet spot" : (curEnc <= 2352 ? "Balanced" : "Heavy for Q1");
        } else if (curEnc <= 3200) encMeta.textContent = "Recommended >144 Hz";
        else if (curEnc <= 3700) encMeta.textContent = "Balanced";
        else encMeta.textContent = "Heavy >120 Hz";
      }

      var encItems = isQ1
        ? [
            { label: "Auto", val: null },
            { label: "1824", val: 1824 },
            { label: "2064", val: 2064 },
            { label: "2352", val: 2352 },
            { label: "2784", val: 2784 },
          ]
        : [
            { label: "Auto", val: null },
            { label: "2784", val: 2784 },
            { label: "3104", val: 3104 },
            { label: "3664", val: 3664 },
            { label: "4096", val: 4096 },
          ];

      var encChips = makeChipRow(
        encItems,
        function () { return curEnc; },
        function (val) {
          curEnc = val;
          updateEncHint();
          window.__q3PendingEncodeRestart = true;
          enableNativeSaveButton();
          if (isQ3) {
            writeFamilyStreamKeys("quest3", { EncodeWidth: val === null ? 0 : val, NumSlices: 5, HEVC: 0 });
          } else {
            writeFamilyStreamKeys(fam, { EncodeWidth: val });
          }
          setStatus("Saved. Click Ok / Save & Restart.", mutedCol);
        }
      );
      updateEncHint();
      panel.appendChild(encChips.row);

      // 2. Bitrate (per-headset range & chips!)
      var bpsHdr = document.createElement("div");
      bpsHdr.style.cssText = "display:flex;justify-content:space-between;align-items:center;margin:16px 0 8px 0;";
      var bpsTitle = document.createElement("span");
      bpsTitle.textContent = "Bitrate";
      bpsTitle.style.cssText = "font-size:14px;font-weight:400;color:" + txtCol + ";";
      var bpsValEl = document.createElement("span");
      bpsValEl.style.cssText = "font-size:12.5px;color:" + mutedCol + ";";
      bpsHdr.appendChild(bpsTitle);
      bpsHdr.appendChild(bpsValEl);
      panel.appendChild(bpsHdr);

      function updateBpsHint() {
        if (isQ3) bpsValEl.textContent = curBps + " Mbps · H.264 5-slice";
        else if (curBps === null) bpsValEl.textContent = "Auto (default)";
        else bpsValEl.textContent = curBps + " Mbps";
      }

      var bpsSlider = document.createElement("input");
      bpsSlider.type = "range";
      bpsSlider.min = String(bpsMin);
      bpsSlider.max = String(bpsMax);
      bpsSlider.step = isQ3 ? "10" : "5";
      bpsSlider.value = String(curBps === null ? (isQ1 ? 100 : 150) : curBps);
      bpsSlider.style.cssText = "margin:10px 0 2px 0;";

      function applyBitrate(val) {
        if (val === null) {
          curBps = null;
          bpsSlider.value = String(isQ1 ? 100 : 150);
          paintRangeTrack(bpsSlider);
          updateBpsHint();
          writeFamilyStreamKeys(fam, { BitrateMbps: null, DBRMax: null });
          window.__q3PendingEncodeRestart = true;
          enableNativeSaveButton();
          setStatus("Bitrate set to Auto.", txtCol);
          return;
        }
        curBps = Math.max(bpsMin, Math.min(bpsMax, Math.round(Number(val))));
        bpsSlider.value = String(curBps);
        paintRangeTrack(bpsSlider);
        updateBpsHint();
        if (isQ3) {
          writeFamilyStreamKeys("quest3", { BitrateMbps: curBps, DBR: 0, DBRMax: 300, HEVC: 0, NumSlices: 5 });
        } else {
          writeFamilyStreamKeys(fam, { BitrateMbps: curBps, DBR: curDbr ? 1 : 0, DBRMax: bpsMax });
        }
        window.__q3PendingEncodeRestart = true;
        enableNativeSaveButton();
        setStatus("Bitrate set to " + curBps + " Mbps.", txtCol);
      }

      var bpsItems = isQ3
        ? [
            { label: "150", val: 150 },
            { label: "200", val: 200 },
            { label: "250", val: 250 },
            { label: "300", val: 300 },
          ]
        : (isQ1
            ? [
                { label: "Auto", val: null },
                { label: "100", val: 100 },
                { label: "120", val: 120 },
                { label: "150", val: 150 },
                { label: "200", val: 200 },
              ]
            : [
                { label: "Auto", val: null },
                { label: "150", val: 150 },
                { label: "200", val: 200 },
                { label: "250", val: 250 },
                { label: "300", val: 300 },
              ]);

      var bpsChips = makeChipRow(
        bpsItems,
        function () { return curBps; },
        function (val) { applyBitrate(val); }
      );
      bpsSlider.addEventListener("input", function () {
        curBps = Number(bpsSlider.value);
        paintRangeTrack(bpsSlider);
        updateBpsHint();
        bpsChips.refresh();
      });
      bpsSlider.addEventListener("change", function () {
        applyBitrate(bpsSlider.value);
        bpsChips.refresh();
      });
      updateBpsHint();
      paintRangeTrack(bpsSlider);
      panel.appendChild(bpsChips.row);
      panel.appendChild(bpsSlider);

      // Quest 1 / Quest Pro: Dynamic Bitrate (DBR) toggle
      if (!isQ3) {
        var dbrRow = document.createElement("div");
        dbrRow.style.cssText =
          "display:flex;align-items:center;justify-content:space-between;gap:12px;" +
          "margin-top:14px;padding:12px 0;border-top:1px solid " + lineCol + ";";
        var dbrLbl = document.createElement("span");
        dbrLbl.textContent = "Dynamic Bitrate";
        dbrLbl.style.cssText = "font-size:14px;font-weight:400;color:" + txtCol + ";";
        var dbrToggle = document.createElement("button");
        dbrToggle.type = "button";
        dbrToggle.className = "q3-toggle";
        dbrToggle.setAttribute("role", "switch");
        var dbrKnob = document.createElement("span");
        dbrKnob.className = "q3-toggle-knob";
        dbrToggle.appendChild(dbrKnob);
        function syncDbrToggle() {
          var on = !!curDbr;
          dbrToggle.style.backgroundColor = on ? metaToggleOn : "rgba(255,255,255,0.28)";
          dbrKnob.style.transform = on ? "translateX(18px)" : "translateX(0)";
          dbrToggle.setAttribute("aria-checked", on ? "true" : "false");
        }
        syncDbrToggle();
        dbrToggle.addEventListener("click", function (ev) {
          ev.preventDefault();
          ev.stopPropagation();
          curDbr = !curDbr;
          syncDbrToggle();
          writeFamilyStreamKeys(fam, { DBR: curDbr ? 1 : 0 });
          window.__q3PendingEncodeRestart = true;
          enableNativeSaveButton();
          setStatus(curDbr ? "Dynamic Bitrate enabled." : "Dynamic Bitrate disabled.", txtCol);
        });
        dbrRow.appendChild(dbrLbl);
        dbrRow.appendChild(dbrToggle);
        panel.appendChild(dbrRow);
      }

      // 3. Async Spacewarp (ASW) — native Meta Horizon Link pill Toggle Switch
      var aswRow = document.createElement("div");
      aswRow.style.cssText =
        "display:flex;align-items:center;justify-content:space-between;gap:12px;" +
        "margin-top:14px;padding:12px 0;border-top:1px solid " + lineCol + ";border-bottom:1px solid " + lineCol + ";";
      var aswLbl = document.createElement("span");
      aswLbl.textContent = "Async Spacewarp (ASW)";
      aswLbl.style.cssText = "font-size:14px;font-weight:400;color:" + txtCol + ";";

      var aswToggle = document.createElement("button");
      aswToggle.type = "button";
      aswToggle.className = "q3-toggle";
      aswToggle.setAttribute("role", "switch");
      var aswKnob = document.createElement("span");
      aswKnob.className = "q3-toggle-knob";
      aswToggle.appendChild(aswKnob);

      function syncAswToggle() {
        aswToggle.style.backgroundColor = curAswOn ? metaToggleOn : "rgba(255,255,255,0.28)";
        aswKnob.style.transform = curAswOn ? "translateX(18px)" : "translateX(0)";
        aswToggle.setAttribute("aria-checked", curAswOn ? "true" : "false");
      }
      syncAswToggle();
      aswToggle.addEventListener("click", function (ev) {
        ev.preventDefault();
        ev.stopPropagation();
        curAswOn = !curAswOn;
        syncAswToggle();
        setStatus("Updating ASW...", mutedCol);
        runUnlinkedCli(readConfig(), ["--set-asw", curAswOn ? "on" : "off"], function (err, out) {
          setStatus(err ? ("Error: " + (out || err.message)) : (out || "ASW updated."), err ? "#ff8080" : txtCol);
        });
      });
      aswRow.appendChild(aswLbl);
      aswRow.appendChild(aswToggle);
      panel.appendChild(aswRow);

      // 4. Controller Prediction (LinkPred)
      var predHdr = document.createElement("div");
      predHdr.style.cssText = "display:flex;justify-content:space-between;align-items:center;margin:14px 0 8px 0;";
      var predTitle = document.createElement("span");
      predTitle.textContent = "Controller Prediction";
      predTitle.style.cssText = "font-size:14px;font-weight:400;color:" + txtCol + ";";
      var predLive = document.createElement("span");
      predLive.textContent = "Live";
      predLive.style.cssText = "font-size:12.5px;color:" + mutedCol + ";";
      predHdr.appendChild(predTitle);
      predHdr.appendChild(predLive);
      panel.appendChild(predHdr);

      var customPredRow = document.createElement("div");
      customPredRow.style.cssText = "display:none;align-items:center;gap:10px;margin-top:10px;";
      var predSlider = document.createElement("input");
      predSlider.type = "range";
      predSlider.min = "-25";
      predSlider.max = "50";
      predSlider.step = "0.5";
      predSlider.value = String(curPredOff);
      predSlider.style.cssText = "flex:1;";
      var predValLbl = document.createElement("span");
      predValLbl.style.cssText = "font-size:12.5px;min-width:56px;text-align:right;color:" + txtCol + ";";
      predValLbl.textContent = (curPredOff >= 0 ? "+" : "") + curPredOff.toFixed(1) + " ms";
      paintRangeTrack(predSlider);
      predSlider.addEventListener("input", function () {
        curPredOff = Number(predSlider.value);
        paintRangeTrack(predSlider);
        predValLbl.textContent = (curPredOff >= 0 ? "+" : "") + curPredOff.toFixed(1) + " ms";
      });
      predSlider.addEventListener("change", function () {
        curPredOff = Number(predSlider.value);
        runUnlinkedCli(readConfig(), ["--pred-preset", "custom", "--pred-offset", curPredOff.toFixed(2)], function (err, out) {
          setStatus(err ? ("Error: " + (out || err.message)) : "Prediction updated.", err ? "#ff8080" : txtCol);
        });
      });
      customPredRow.appendChild(predSlider);
      customPredRow.appendChild(predValLbl);

      function syncCustomPredRow() {
        customPredRow.style.display = curPred === "custom" ? "flex" : "none";
      }

      var predChips = makeChipRow(
        [
          { label: "Default", val: "off" },
          { label: "72 Hz", val: "72" },
          { label: "90 Hz", val: "90" },
          { label: "120 Hz", val: "120" },
          { label: "144 Hz", val: "144" },
          { label: "Custom", val: "custom" },
        ],
        function () { return curPred; },
        function (val) {
          curPred = val;
          syncCustomPredRow();
          var cliArgs = val === "custom"
            ? ["--pred-preset", "custom", "--pred-offset", curPredOff.toFixed(2)]
            : ["--pred-preset", val];
          runUnlinkedCli(readConfig(), cliArgs, function (err, out) {
            setStatus(err ? ("Error: " + (out || err.message)) : "Prediction updated.", err ? "#ff8080" : txtCol);
          });
        }
      );
      panel.appendChild(predChips.row);
      syncCustomPredRow();
      panel.appendChild(customPredRow);

      // Footer bar inside Advanced panel: status + Calibrate Hz (use Link's own Save & Restart below)
      var foot = document.createElement("div");
      foot.style.cssText =
        "display:flex;align-items:center;justify-content:space-between;gap:10px;" +
        "margin-top:14px;padding-top:12px;border-top:1px solid " + lineCol + ";";

      var calBtn = document.createElement("button");
      calBtn.type = "button";
      calBtn.textContent = "Calibrate Hz";
      calBtn.style.cssText =
        "height:30px;padding:0 16px;border-radius:" + btnRad + ";border:0;cursor:pointer;" +
        "background:" + btnBg + ";color:" + txtCol + ";font-family:" + fontFam + ";font-size:12.5px;font-weight:600;transition:background-color 150ms;";
      calBtn.addEventListener("click", function (ev) {
        ev.preventDefault();
        ev.stopPropagation();
        setStatus("Calibrating...", mutedCol);
        runUnlinkedCli(readConfig(), ["--pred-calibrate"], function (err, out) {
          setStatus(err ? (out || err.message) : (out || "Calibrated."), err ? "#ff8080" : txtCol);
        });
      });

      foot.appendChild(statusEl);
      if (isQ1) {
        var presetBtn = document.createElement("button");
        presetBtn.type = "button";
        presetBtn.textContent = "104 Hz Preset";
        presetBtn.style.cssText =
          "height:30px;padding:0 14px;border-radius:" + btnRad + ";border:0;cursor:pointer;" +
          "background:" + metaPrimary + ";color:#ffffff;font-family:" + fontFam + ";font-size:12.5px;font-weight:600;transition:background-color 150ms;";
        presetBtn.addEventListener("click", function (ev) {
          ev.preventDefault();
          ev.stopPropagation();
          curHevc = 0; curSlices = 5; curEnc = 2064; curBps = 120; curDbr = false;
          writeFamilyStreamKeys("quest1", { HEVC: 0, NumSlices: 5, EncodeWidth: 2064, BitrateMbps: 120, DBR: 0, DBRMax: 250 });
          if (typeof codecChips !== "undefined") { codecChips.refresh(); updateCodecHint(); }
          if (typeof sliceChips !== "undefined") { sliceChips.refresh(); updateSliceHint(); }
          encChips.refresh(); updateEncHint();
          bpsSlider.value = "120"; paintRangeTrack(bpsSlider); bpsChips.refresh(); updateBpsHint();
          if (typeof syncDbrToggle === "function") syncDbrToggle();
          window.__q3PendingEncodeRestart = true;
          enableNativeSaveButton();
          setStatus("104 Hz preset saved (2064 · 120 Mbps · H.264 5-slice). Click Ok.", txtCol);
        });
        foot.appendChild(presetBtn);
      }
      foot.appendChild(calBtn);
      panel.appendChild(foot);

      toggleBtn.addEventListener("click", function (ev) {
        ev.preventDefault();
        ev.stopPropagation();
        var open = panel.style.display !== "none";
        panel.style.display = open ? "none" : "block";
        toggleBtn.innerHTML = open ? ("Show" + chevronRightSvg) : ("Hide" + chevronDownSvg);
      });

      wrap.appendChild(panel);
      var anchor = (isQ3 && document.getElementById("q3-hz-warn")) || customBox;
      anchor.parentNode.insertBefore(wrap, anchor.nextSibling);
      logHook("injected " + fam + " Advanced submenu inside Meta Horizon Link Graphics Preferences");
    } catch (e) {
      logHook("injectQuest3WarningAndAdvanced error: " + (e && e.message ? e.message : e));
    }
  }

  try {
    var obs = new MutationObserver(function () {
      injectCustomHzWidget();
    });
    var attach = function () {
      if (document.body) {
        obs.observe(document.body, { childList: true, subtree: true });
        injectCustomHzWidget();
      } else {
        setTimeout(attach, 250);
      }
    };
    if (document.readyState === "loading") {
      document.addEventListener("DOMContentLoaded", attach);
    } else {
      attach();
    }
  } catch (e) {
    logHook("MutationObserver error: " + (e && e.message ? e.message : e));
  }
})();
"##;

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

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StreamOverrides {
    #[serde(rename = "BitrateMbps", skip_serializing_if = "Option::is_none")]
    pub bitrate_mbps: Option<u32>,
    #[serde(rename = "DBR", skip_serializing_if = "Option::is_none")]
    pub dbr: Option<u32>,
    #[serde(rename = "DBRMax", skip_serializing_if = "Option::is_none")]
    pub dbr_max: Option<u32>,
    #[serde(rename = "EncodeWidth", skip_serializing_if = "Option::is_none")]
    pub encode_width: Option<u32>,
    #[serde(rename = "AppWidth", skip_serializing_if = "Option::is_none")]
    pub app_width: Option<u32>,
    #[serde(rename = "HEVC", skip_serializing_if = "Option::is_none")]
    pub hevc: Option<u32>,
    #[serde(rename = "NumSlices", skip_serializing_if = "Option::is_none")]
    pub num_slices: Option<u32>,
}

impl StreamOverrides {
    pub fn is_empty(&self) -> bool {
        self.bitrate_mbps.is_none()
            && self.dbr.is_none()
            && self.dbr_max.is_none()
            && self.encode_width.is_none()
            && self.app_width.is_none()
            && self.hevc.is_none()
            && self.num_slices.is_none()
    }

    pub fn is_likely_quest3(&self) -> bool {
        self.num_slices == Some(5)
            || self.encode_width.is_some_and(|w| w >= 2784)
            || self.bitrate_mbps.is_some_and(|b| b >= 150)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiHookConfig {
    #[serde(rename = "extraRates")]
    pub extra_rates: Vec<u32>,
    #[serde(rename = "qproExtraRates", default)]
    pub qpro_extra_rates: Vec<u32>,
    #[serde(rename = "q3ExtraRates", default)]
    pub q3_extra_rates: Vec<u32>,
    #[serde(rename = "enabledHeadsets", default)]
    pub enabled_headsets: Vec<String>,
    #[serde(rename = "customHz", default)]
    pub custom_hz: Option<u32>,
    #[serde(rename = "activeHz")]
    pub active_hz: Option<u32>,
    #[serde(rename = "activeHzMap", default)]
    pub active_hz_map: BTreeMap<String, u32>,
    #[serde(rename = "streamMap", default)]
    pub stream_map: BTreeMap<String, StreamOverrides>,
    #[serde(rename = "activeStreamFamily", default)]
    pub active_stream_family: Option<String>,
    #[serde(rename = "headsetFamily", default)]
    pub headset_family: Option<String>,
    #[serde(rename = "adbPath", default)]
    pub adb_path: Option<String>,
    #[serde(rename = "uiMode", default)]
    pub ui_mode: Option<String>,
    #[serde(rename = "unlinkedExePath", default)]
    pub unlinked_exe_path: Option<String>,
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
        extra_rates: vec![72, 90, 104],
        qpro_extra_rates: vec![72, 90, 100, 110, 120, 144, 165, 180],
        q3_extra_rates: vec![144, 165, 200, 207, 240],
        enabled_headsets: Vec::new(),
        custom_hz: None,
        active_hz: None,
        active_hz_map: BTreeMap::new(),
        stream_map: BTreeMap::new(),
        active_stream_family: None,
        headset_family: None,
        adb_path: None,
        ui_mode: None,
        unlinked_exe_path: None,
        hook_exists: hook_js.is_file(),
        hook_path: hook_js.to_string_lossy().to_string(),
        config_path: cfg_path.to_string_lossy().to_string(),
    };
    let mut has_enabled_field = false;
    if let Ok(raw) = fs::read_to_string(&cfg_path) {
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            if let Some(arr) = val.get("extraRates").and_then(|v| v.as_array()) {
                cfg.extra_rates = arr
                    .iter()
                    .filter_map(|x| x.as_u64().map(|n| n as u32))
                    .collect();
            }
            if let Some(arr) = val.get("qproExtraRates").and_then(|v| v.as_array()) {
                cfg.qpro_extra_rates = arr
                    .iter()
                    .filter_map(|x| x.as_u64().map(|n| n as u32))
                    .collect();
            }
            if let Some(arr) = val.get("q3ExtraRates").and_then(|v| v.as_array()) {
                cfg.q3_extra_rates = arr
                    .iter()
                    .filter_map(|x| x.as_u64().map(|n| n as u32))
                    .collect();
            }
            if let Some(arr) = val.get("enabledHeadsets").and_then(|v| v.as_array()) {
                has_enabled_field = true;
                cfg.enabled_headsets = arr
                    .iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_ascii_lowercase()))
                    .collect();
                cfg.enabled_headsets.sort();
                cfg.enabled_headsets.dedup();
            }
            if let Some(map_obj) = val.get("activeHzMap").and_then(|v| v.as_object()) {
                for (k, v) in map_obj {
                    if let Some(hz) = v.as_u64() {
                        cfg.active_hz_map.insert(k.to_ascii_lowercase(), hz as u32);
                    }
                }
            }
            if let Some(smap_obj) = val.get("streamMap").and_then(|v| v.as_object()) {
                for (k, v) in smap_obj {
                    if let Ok(ov) = serde_json::from_value::<StreamOverrides>(v.clone()) {
                        if !ov.is_empty() {
                            cfg.stream_map.insert(k.to_ascii_lowercase(), ov);
                        }
                    }
                }
            }
            if !cfg.stream_map.contains_key("quest3") {
                if let Some(bak) = val.get("q3StreamBackup") {
                    if let Ok(ov) = serde_json::from_value::<StreamOverrides>(bak.clone()) {
                        if !ov.is_empty() {
                            cfg.stream_map.insert("quest3".to_string(), ov);
                        }
                    }
                }
            }
            cfg.active_stream_family = val
                .get("activeStreamFamily")
                .and_then(|v| v.as_str())
                .map(|s| s.to_ascii_lowercase());
            cfg.custom_hz = val.get("customHz").and_then(|v| v.as_u64()).map(|n| n as u32);
            cfg.active_hz = val.get("activeHz").and_then(|v| v.as_u64()).map(|n| n as u32);
            cfg.headset_family = val
                .get("headsetFamily")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            cfg.adb_path = val
                .get("adbPath")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            cfg.ui_mode = val
                .get("uiMode")
                .and_then(|v| v.as_str())
                .map(|s| s.to_ascii_lowercase());
            cfg.unlinked_exe_path = val
                .get("unlinkedExePath")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
        }
    }
    // Legacy migration: infer enabledHeadsets if config existed before v4.1.
    if !has_enabled_field && cfg.hook_exists {
        if let Some(ref fam) = cfg.headset_family {
            let f = fam.to_ascii_lowercase();
            if f == "quest1" || f == "questpro" || f == "quest3" {
                cfg.enabled_headsets = vec![f];
            }
        }
        if cfg.enabled_headsets.is_empty() {
            cfg.enabled_headsets = vec!["quest1".to_string(), "questpro".to_string(), "quest3".to_string()];
        }
    }
    cfg
}

pub fn save_ui_hook_config(cfg: &UiHookConfig) -> Result<(), String> {
    let (hook_js, cfg_path) = get_ui_hook_paths();
    let mut clean_q1: Vec<u32> = cfg
        .extra_rates
        .iter()
        .copied()
        .filter(|&r| (60..=104).contains(&r))
        .collect();
    clean_q1.sort_unstable();
    clean_q1.dedup();

    let mut clean_qpro: Vec<u32> = cfg
        .qpro_extra_rates
        .iter()
        .copied()
        .filter(|&r| (60..=180).contains(&r))
        .collect();
    clean_qpro.sort_unstable();
    clean_qpro.dedup();

    let mut clean_q3: Vec<u32> = cfg
        .q3_extra_rates
        .iter()
        .copied()
        .filter(|&r| (60..=240).contains(&r))
        .collect();
    if let Some(hz) = cfg.custom_hz {
        if (60..=240).contains(&hz) && !clean_q3.contains(&hz) {
            clean_q3.push(hz);
        }
    }
    clean_q3.sort_unstable();
    clean_q3.dedup();

    let mut enabled: Vec<String> = cfg
        .enabled_headsets
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| s == "quest1" || s == "questpro" || s == "quest3")
        .collect();
    enabled.sort();
    enabled.dedup();

    let exe_path = cfg
        .unlinked_exe_path
        .clone()
        .or_else(|| std::env::current_exe().ok().map(|p| p.to_string_lossy().to_string()));
    if let Some(parent) = cfg_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(&hook_js, HOOK_JS_SOURCE)
        .map_err(|e| format!("Failed to write {}: {e}", hook_js.display()))?;
    let json_val = serde_json::json!({
        "extraRates": clean_q1,
        "qproExtraRates": clean_qpro,
        "q3ExtraRates": clean_q3,
        "enabledHeadsets": enabled,
        "customHz": cfg.custom_hz,
        "activeHz": cfg.active_hz,
        "activeHzMap": cfg.active_hz_map,
        "streamMap": cfg.stream_map,
        "activeStreamFamily": cfg.active_stream_family,
        "headsetFamily": cfg.headset_family,
        "adbPath": cfg.adb_path,
        "uiMode": cfg.ui_mode,
        "unlinkedExePath": exe_path,
    });
    let serialized = serde_json::to_string_pretty(&json_val)
        .map_err(|e| format!("Failed to serialize UI hook config: {e}"))?;
    fs::write(&cfg_path, serialized)
        .map_err(|e| format!("Failed to write {}: {e}", cfg_path.display()))?;
    Ok(())
}

/// Saves the user's preferred control mode (`"meta"` = inside Meta Horizon Link, `"app"` = inside UnLinked)
/// and updates `unlinkedExePath`. Refreshes `meta_link_hz_hook.js` only if the hook is already installed.
pub fn save_ui_mode_preference(mode: &str) -> Result<(), String> {
    let (hook_js, cfg_path) = get_ui_hook_paths();
    let mut cfg = read_ui_hook_config();
    cfg.ui_mode = Some(mode.to_ascii_lowercase());
    if let Ok(exe) = std::env::current_exe() {
        cfg.unlinked_exe_path = Some(exe.to_string_lossy().to_string());
    }
    if let Some(parent) = cfg_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if hook_js.is_file() {
        save_ui_hook_config(&cfg)?;
    } else {
        let json_val = serde_json::json!({
            "extraRates": cfg.extra_rates,
            "qproExtraRates": cfg.qpro_extra_rates,
            "q3ExtraRates": cfg.q3_extra_rates,
            "enabledHeadsets": cfg.enabled_headsets,
            "customHz": cfg.custom_hz,
            "activeHz": cfg.active_hz,
            "activeHzMap": cfg.active_hz_map,
            "streamMap": cfg.stream_map,
            "activeStreamFamily": cfg.active_stream_family,
            "headsetFamily": cfg.headset_family,
            "adbPath": cfg.adb_path,
            "uiMode": cfg.ui_mode,
            "unlinkedExePath": cfg.unlinked_exe_path,
        });
        let serialized = serde_json::to_string_pretty(&json_val)
            .map_err(|e| format!("Failed to serialize UI hook config: {e}"))?;
        fs::write(&cfg_path, serialized)
            .map_err(|e| format!("Failed to write {}: {e}", cfg_path.display()))?;
    }
    Ok(())
}

/// Persists the resolved/downloaded `adb.exe` path into `meta_link_hz_config.json`.
/// Refreshes `meta_link_hz_hook.js` only if the hook is already installed.
pub fn save_adb_path_in_config(adb_path: &Path) -> Result<(), String> {
    let (hook_js, cfg_path) = get_ui_hook_paths();
    let mut cfg = read_ui_hook_config();
    cfg.adb_path = Some(adb_path.to_string_lossy().to_string());
    if let Some(parent) = cfg_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if hook_js.is_file() {
        save_ui_hook_config(&cfg)?;
    } else {
        let json_val = serde_json::json!({
            "extraRates": cfg.extra_rates,
            "qproExtraRates": cfg.qpro_extra_rates,
            "q3ExtraRates": cfg.q3_extra_rates,
            "enabledHeadsets": cfg.enabled_headsets,
            "customHz": cfg.custom_hz,
            "activeHz": cfg.active_hz,
            "activeHzMap": cfg.active_hz_map,
            "streamMap": cfg.stream_map,
            "activeStreamFamily": cfg.active_stream_family,
            "headsetFamily": cfg.headset_family,
            "adbPath": cfg.adb_path,
            "uiMode": cfg.ui_mode,
            "unlinkedExePath": cfg.unlinked_exe_path,
        });
        let serialized = serde_json::to_string_pretty(&json_val)
            .map_err(|e| format!("Failed to serialize UI hook config: {e}"))?;
        fs::write(&cfg_path, serialized)
            .map_err(|e| format!("Failed to write {}: {e}", cfg_path.display()))?;
    }
    Ok(())
}

/// Ensures `unlinkedExePath` in `meta_link_hz_config.json` points to the active executable
/// and refreshes `meta_link_hz_hook.js` if already installed so Meta Horizon Link gets the latest Advanced submenu.
pub fn sync_unlinked_exe_path_if_installed() {
    let (hook_js, _cfg_path) = get_ui_hook_paths();
    if !hook_js.is_file() {
        return;
    }
    let mut cfg = read_ui_hook_config();
    if let Ok(exe) = std::env::current_exe() {
        cfg.unlinked_exe_path = Some(exe.to_string_lossy().to_string());
    }
    let _ = save_ui_hook_config(&cfg);
}

pub fn clear_ui_hook_active_hz() -> Result<bool, String> {
    let (_hook_js, cfg_path) = get_ui_hook_paths();
    if !cfg_path.is_file() {
        return Ok(false);
    }
    let mut cfg = read_ui_hook_config();
    if cfg.active_hz.is_none() && cfg.active_hz_map.is_empty() {
        return Ok(false);
    }
    cfg.active_hz = None;
    cfg.active_hz_map.clear();
    save_ui_hook_config(&cfg)?;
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

    #[test]
    fn hook_js_supports_q3_presets_and_scaling() {
        assert!(HOOK_JS_SOURCE.contains("[144, 165, 200, 207, 240]"));
        assert!(HOOK_JS_SOURCE.contains("SCALING_THRESHOLD_HZ = 207"));
        assert!(HOOK_JS_SOURCE.contains("forceDisplayScaling"));
        assert!(HOOK_JS_SOURCE.contains("resolveAdbExe"));
        assert!(HOOK_JS_SOURCE.contains("\"platform-tools\", \"adb.exe\""));
        assert!(HOOK_JS_SOURCE.contains("pickQuestSerial"));
        assert!(HOOK_JS_SOURCE.contains("device:monterey"));
        assert!(HOOK_JS_SOURCE.contains("device:seacliff"));
        assert!(HOOK_JS_SOURCE.contains("device:eureka"));
        assert!(HOOK_JS_SOURCE.contains("q3-custom-hz-box"));
        assert!(HOOK_JS_SOURCE.contains("optCs.marginLeft"));
        assert!(HOOK_JS_SOURCE.contains("enabledHeadsets"));
        assert!(HOOK_JS_SOURCE.contains("classifyHeadset"));
        assert!(HOOK_JS_SOURCE.contains("activeHzMap"));
        assert!(HOOK_JS_SOURCE.contains("streamMap"));
        assert!(HOOK_JS_SOURCE.contains("activeStreamFamily"));
        assert!(HOOK_JS_SOURCE.contains("swapStreamProfileForFamily"));
        assert!(HOOK_JS_SOURCE.contains("detectModalFamily"));
        assert!(HOOK_JS_SOURCE.contains("writeFamilyStreamKeys"));
        assert!(HOOK_JS_SOURCE.contains("DEFAULT_Q1_STREAM"));
        assert!(HOOK_JS_SOURCE.contains("Video Codec"));
        assert!(HOOK_JS_SOURCE.contains("Encoding Slices"));
        assert!(HOOK_JS_SOURCE.contains("Dynamic Bitrate"));
        assert!(HOOK_JS_SOURCE.contains("Custom Hz"));
        assert!(HOOK_JS_SOURCE.contains("q3-hz-warn"));
        assert!(HOOK_JS_SOURCE.contains("q3-adv-box"));
        assert!(HOOK_JS_SOURCE.contains("q3-adv-panel"));
        assert!(HOOK_JS_SOURCE.contains("EncodeWidth"));
        assert!(HOOK_JS_SOURCE.contains("BitrateMbps"));
        assert!(HOOK_JS_SOURCE.contains("--set-asw"));
        assert!(HOOK_JS_SOURCE.contains("--pred-preset"));
        assert!(HOOK_JS_SOURCE.contains("--restart-link-service"));
        assert_eq!(
            HOOK_JS_SOURCE.matches('{').count(),
            HOOK_JS_SOURCE.matches('}').count()
        );
        assert_eq!(
            HOOK_JS_SOURCE.matches('(').count(),
            HOOK_JS_SOURCE.matches(')').count()
        );
        assert_eq!(
            HOOK_JS_SOURCE.matches('[').count(),
            HOOK_JS_SOURCE.matches(']').count()
        );
    }
}
