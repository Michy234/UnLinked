#!/usr/bin/env python3
"""Universal Meta Horizon Link Custom Refresh Rate Unlocker & Jitter Optimizer.

Supports Quest 1 (90/104 Hz), Quest 2 / Pro / 3S (120+ Hz), and Quest 3 (up to
208 Hz uncompressed / 240 Hz display-scaled via ADB), with:
  - Modern local Web Desktop UI (Microsoft Edge --app / browser / Tkinter fallback)
  - Full CLI + built-in XRStreaming telemetry jitter analyzer
  - Meta Horizon Client UI V2 patcher (injects custom Hz directly into the
    Graphics Preferences radio list and syncs selections to the registry)
"""

from __future__ import annotations

import argparse
import ctypes
import glob
import json
import os
import re
import secrets
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import webbrowser
from dataclasses import asdict, dataclass
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any
from urllib.parse import urlparse

if sys.platform == "win32":
    import winreg
else:
    winreg = None  # type: ignore


APP_TITLE = "UnLinked"
REMOTE_HEADSET_KEY = r"Software\Oculus\RemoteHeadset"
OCULUS_HKLM_KEY = r"Software\Oculus"
SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))

DEVICE_NAMES = {
    "monterey": "Meta Quest 1",
    "hollywood": "Meta Quest 2",
    "seacliff": "Meta Quest Pro",
    "eureka": "Meta Quest 3",
    "panther": "Meta Quest 3S",
}

DEVICE_DEFAULT_RATES = {
    "quest1": [90, 104],
    "quest2": [120],
    "quest3": [144, 208, 240],
}

# Exact-length replacements inside output/main.js.
# Each entry: (id, label, old_variants, new_bytes)
ASAR_JS_PATCHES: list[tuple[str, str, tuple[bytes, ...], bytes]] = [
    (
        "fps_push_hook",
        "Inject unlocked refresh rates + active Hz into FPS_SETTINGS",
        (
            b'{payloadType:"FPS_SETTINGS"},e=>{const t=[U({id:f.default.id},e)];(0,c.dispatch)(new D.RecordConstruct(f.default.getStoreKey(),t))}',
        ),
        b'{payloadType:"FPS_SETTINGS"},e=>{c.dispatch(new D.RecordConstruct(f.default.getStoreKey(),[U({id:f.default.id},top._h?_h(e):e)])) }',
    ),
    (
        "confirm_save_hook",
        "Sync UI refresh-rate selection to registry & ignore IPC error on custom Hz",
        (
            b'd=(0,p.logInfo)("Skyline",{selected_refresh_rate:i,selected_render_resolution:`${l[0]}x${l[1]}`,is_automatic_resolution:this._isAutomaticResolution(),type:"oculus_skyline_devices_set_advanced_gpp_settings"});try{a.length>2&&t!==i&&(this.setState({loading:!0}),await(0,m.default)("/hardware/set_fps_settings",{headsetId:e.id,fps:i}),s=!0)',
            b'd=(0,p.logInfo)("Skyline",{selected_refresh_rate:i,selected_render_resolution:`${l[0]}x${l[1]}`,is_automatic_resolution:this._isAutomaticResolution(),type:"oculus_skyline_devices_set_advanced_gpp_settings"});try{a.length>1&&t!==i&&(this.setState({loading:!0}),await(0,m.default)("/hardware/set_fps_settings",{headsetId:e.id,fps:i}),s=!0)',
        ),
        (
            b"d=0;"
            + b" " * 165
            + b'try{a.length>1&&t!==i&&(this.setState({loading:!0}),top._s&&await _s(i,e.id),await(0,m.default)("/hardware/set_fps_settings",{headsetId:e.id,fps:i}).catch(()=>{}),s=!0)'
        ),
    ),
    (
        "allow_non_usb3_rates",
        "Keep refresh-rate selector unlocked on any connection (USB/Air Link)",
        (b"P||1===e.length;",),
        b"P||e.length>0  ;",
    ),
    (
        "rec_fallback_toggle",
        "Fallback recommendations[72] on toggle automatic",
        (b"n?n[a.toString()]:t[0][0]",),
        b"n&&(n[a]||n[72])||t[0][0]",
    ),
    (
        "rec_fallback_getres",
        "Fallback recommendations[72] in _getResolution",
        (b"this._isAutomaticResolution()?t[n.toString()]:a",),
        b"this._isAutomaticResolution()?t[n]||t[72]:a    ",
    ),
    (
        "rec_fallback_mult",
        "Fallback recommendations[72] in _resolutionMultiplierLabel",
        (b"Number(n/e[t.toString()])",),
        b"Number(n/(e[t]||e[72]))  ",
    ),
    (
        "rec_fallback_render",
        "Fallback recommendations[72] in render()",
        (b"g=f?l[d.toString()]:u,v=this._getResolutionIndex(g),k=this._getResolutionIndex(l[d.toString()])",),
        b"g=f?l[d]||l[72]:u,v=this._getResolutionIndex(g),k=this._getResolutionIndex(l[d]||l[72])        ",
    ),
]

HTML_HOOK_SNIPPET = 'try{require(process.env.LOCALAPPDATA+"\\\\Oculus\\\\meta_link_hz_hook.js")}catch(e){}'

HTML_CSS_COMMENTS = [
    "/* Baseline styles. */",
    "/* @skyline-window-background */",
    "/* @skyline-window-highlight */",
    "/* `@polaris-white-alpha-60 */",
    "/* Remove underline from links (we apply this contextually). */",
    "/* Remove default focus styles (we have our own via Polaris). */",
    "/* Mount point for `ReactDOM.render()` */",
    "/* Window border */",
    "/* #m flashing9000 */",
]

OVERRIDE_REG_NAMES = [
    "RefreshRate",
    "BitrateMbps",
    "DBR",
    "DBRMax",
    "EncodeWidth",
    "HEVC",
    "NumSlices",
]


@dataclass
class Preset:
    key: str
    headset_family: str
    label: str
    description: str
    hz: int | None
    bitrate: int | None
    dbr: int | None
    dbr_max: int | None
    encode_width: int | None
    hevc: int | None
    num_slices: int | None
    asw_disabled: int | None
    adb_mode: str
    ui_rates: list[int]


PRESETS: dict[str, Preset] = {
    "q1-104-locked": Preset(
        key="q1-104-locked",
        headset_family="quest1",
        label="Quest 1 - 104 Hz low latency",
        description="104 Hz balanced for SD835 decoder headroom (110 Mbps AVC, 2352px, DBR off)",
        hz=104,
        bitrate=110,
        dbr=0,
        dbr_max=0,
        encode_width=2352,
        hevc=0,
        num_slices=5,
        asw_disabled=1,
        adb_mode="quest1",
        ui_rates=[90, 104],
    ),
    "q1-104-hq": Preset(
        key="q1-104-hq",
        headset_family="quest1",
        label="Quest 1 - 104 Hz high quality",
        description="104 Hz higher clarity (130 Mbps AVC, 2560px, DBR off)",
        hz=104,
        bitrate=130,
        dbr=0,
        dbr_max=0,
        encode_width=2560,
        hevc=0,
        num_slices=5,
        asw_disabled=1,
        adb_mode="quest1",
        ui_rates=[90, 104],
    ),
    "q1-90": Preset(
        key="q1-90",
        headset_family="quest1",
        label="Quest 1 - 90 Hz native width",
        description="90 Hz native encode width (150 Mbps AVC, 2880px, DBR off)",
        hz=90,
        bitrate=150,
        dbr=0,
        dbr_max=0,
        encode_width=2880,
        hevc=0,
        num_slices=5,
        asw_disabled=1,
        adb_mode="quest1",
        ui_rates=[90, 104],
    ),
    "q2-120": Preset(
        key="q2-120",
        headset_family="quest2",
        label="Quest 2 / Pro / 3S - 120 Hz low latency",
        description="120 Hz USB Link (300 Mbps AVC, 3664px, DBR off)",
        hz=120,
        bitrate=300,
        dbr=0,
        dbr_max=0,
        encode_width=3664,
        hevc=0,
        num_slices=5,
        asw_disabled=1,
        adb_mode="standard",
        ui_rates=[120],
    ),
    "q3-144": Preset(
        key="q3-144",
        headset_family="quest3",
        label="Quest 3 - 144 Hz uncompressed (ADB)",
        description="144 Hz full pixel pipeline (350 Mbps AVC, 3680px)",
        hz=144,
        bitrate=350,
        dbr=0,
        dbr_max=0,
        encode_width=3680,
        hevc=0,
        num_slices=5,
        asw_disabled=1,
        adb_mode="q3_uncompressed",
        ui_rates=[144, 208, 240],
    ),
    "q3-208": Preset(
        key="q3-208",
        headset_family="quest3",
        label="Quest 3 - 208 Hz uncompressed max (ADB)",
        description="Maximum uncompressed Quest 3 mode (250 Mbps AVC, 2880px)",
        hz=208,
        bitrate=250,
        dbr=0,
        dbr_max=0,
        encode_width=2880,
        hevc=0,
        num_slices=5,
        asw_disabled=1,
        adb_mode="q3_uncompressed",
        ui_rates=[144, 208, 240],
    ),
    "q3-240": Preset(
        key="q3-240",
        headset_family="quest3",
        label="Quest 3 - 240 Hz display-scaled (ADB)",
        description="240 Hz with forceDisplayScaling=1 (220 Mbps AVC, 2560px)",
        hz=240,
        bitrate=220,
        dbr=0,
        dbr_max=0,
        encode_width=2560,
        hevc=0,
        num_slices=5,
        asw_disabled=1,
        adb_mode="q3_scaled",
        ui_rates=[144, 208, 240],
    ),
    "stock": Preset(
        key="stock",
        headset_family="quest1",
        label="Stock - restore Meta Horizon Link defaults",
        description="Removes custom registry overrides and restores defaults",
        hz=None,
        bitrate=None,
        dbr=None,
        dbr_max=None,
        encode_width=None,
        hevc=None,
        num_slices=None,
        asw_disabled=0,
        adb_mode="standard",
        ui_rates=[],
    ),
}


def is_admin() -> bool:
    if sys.platform != "win32":
        return False
    try:
        return bool(ctypes.windll.shell32.IsUserAnAdmin())
    except Exception:
        return False


def as_int(value: Any, default: int | None = None) -> int | None:
    """Parse an int from form/JSON input. Never raises."""
    if value is None:
        return default
    if isinstance(value, bool):
        return int(value)
    if isinstance(value, (int, float)):
        return int(value)
    text = str(value).strip()
    if not text:
        return default
    try:
        return int(text)
    except ValueError:
        try:
            return int(float(text))
        except ValueError:
            return default


def get_oculus_local_dir() -> str:
    local_app = os.environ.get("LOCALAPPDATA") or os.path.join(os.path.expanduser("~"), "AppData", "Local")
    d = os.path.join(local_app, "Oculus")
    os.makedirs(d, exist_ok=True)
    return d


def get_ui_hook_paths() -> tuple[str, str]:
    d = get_oculus_local_dir()
    return os.path.join(d, "meta_link_hz_hook.js"), os.path.join(d, "meta_link_hz_config.json")


HOOK_JS_SOURCE = r'''// Meta Horizon Link Custom Refresh Rate UI Hook (managed by meta_link_hz_unlocker)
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
  var regKey = "HKCU\\Software\\Oculus\\RemoteHeadset";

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
    } catch (e) {}
  }

  function readRegHz(cfg) {
    try {
      var out = cp.execFileSync("reg.exe", ["query", regKey, "/v", "RefreshRate"], {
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
      if (typeof regHz === "number" && regHz >= 60 && regHz <= 240) {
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
            if (Number.isFinite(n) && n >= 60 && n <= 240) {
              seen[Math.round(n)] = true;
            }
          });
          payload.availableValues[hid] = Object.keys(seen)
            .map(Number)
            .sort(function (a, b) { return a - b; });
        });
      }

      if (typeof regHz === "number" && regHz >= 60 && regHz <= 240 && payload.settings && typeof payload.settings === "object") {
        Object.keys(payload.settings).forEach(function (hid) {
          payload.settings[hid] = regHz;
        });
      }
    } catch (e) {}
    return payload;
  };

  window._s = async function (fps, _headsetId) {
    try {
      var hz = Math.round(Number(fps));
      if (!Number.isFinite(hz) || hz < 60 || hz > 240) return;
      var cfg = readConfig();
      if (hz === 72) {
        try {
          cp.execFileSync("reg.exe", ["delete", regKey, "/v", "RefreshRate", "/f"], {
            windowsHide: true,
            timeout: 1500,
          });
        } catch (e) {}
        cfg.activeHz = null;
      } else {
        cp.execFileSync(
          "reg.exe",
          ["add", regKey, "/v", "RefreshRate", "/t", "REG_DWORD", "/d", String(hz), "/f"],
          { windowsHide: true, timeout: 1500 }
        );
        cfg.activeHz = hz;
        var arr = Array.isArray(cfg.extraRates) ? cfg.extraRates : [];
        if (arr.indexOf(hz) === -1) {
          arr.push(hz);
          cfg.extraRates = arr.sort(function (a, b) { return a - b; });
        }
      }
      writeConfig(cfg);
    } catch (e) {}
  };
})();
'''


def read_ui_hook_config() -> dict[str, Any]:
    hook_js, cfg_path = get_ui_hook_paths()
    cfg: dict[str, Any] = {"extraRates": [90, 104], "activeHz": None}
    if os.path.isfile(cfg_path):
        try:
            with open(cfg_path, "r", encoding="utf-8") as f:
                loaded = json.load(f)
            if isinstance(loaded, dict):
                cfg.update(loaded)
        except Exception:
            pass
    cfg["hook_exists"] = os.path.isfile(hook_js)
    cfg["hook_path"] = hook_js
    cfg["config_path"] = cfg_path
    return cfg


def write_ui_hook_files(extra_rates: list[int], active_hz: int | None) -> tuple[str, str]:
    hook_js, cfg_path = get_ui_hook_paths()
    clean_rates = sorted({int(r) for r in extra_rates if 60 <= int(r) <= 240})
    if active_hz is not None and 60 <= active_hz <= 240 and active_hz not in clean_rates:
        clean_rates.append(active_hz)
        clean_rates.sort()
    with open(hook_js, "w", encoding="utf-8", newline="\n") as f:
        f.write(HOOK_JS_SOURCE)
    with open(cfg_path, "w", encoding="utf-8", newline="\n") as f:
        json.dump({"extraRates": clean_rates, "activeHz": active_hz}, f, indent=2)
    return hook_js, cfg_path


def remove_ui_hook_files() -> list[str]:
    removed = []
    for p in get_ui_hook_paths():
        if os.path.isfile(p):
            try:
                os.remove(p)
                removed.append(p)
            except OSError:
                pass
    return removed


def find_oculus_base() -> str | None:
    env_base = os.environ.get("OculusBase")
    if env_base and os.path.isdir(env_base):
        return env_base.rstrip("\\/")
    if winreg is not None:
        for flag in (winreg.KEY_WOW64_32KEY, 0):
            try:
                with winreg.OpenKey(
                    winreg.HKEY_LOCAL_MACHINE,
                    r"SOFTWARE\Oculus VR, LLC\Oculus",
                    0,
                    winreg.KEY_READ | flag,
                ) as k:
                    val, _ = winreg.QueryValueEx(k, "Base")
                    if val and os.path.isdir(val):
                        return val.rstrip("\\/")
            except OSError:
                pass
    for cand in (r"F:\Meta Horizon", r"C:\Program Files\Oculus"):
        if os.path.isdir(cand):
            return cand
    return None


def find_app_asar(explicit: str | None = None) -> str:
    if explicit:
        return os.path.abspath(explicit)
    base = find_oculus_base()
    candidates = []
    if base:
        candidates.append(os.path.join(base, "Support", "oculus-client", "resources", "app.asar"))
    candidates.extend([
        r"F:\Meta Horizon\Support\oculus-client\resources\app.asar",
        r"C:\Program Files\Oculus\Support\oculus-client\resources\app.asar",
    ])
    for c in candidates:
        if os.path.isfile(c):
            return c
    return candidates[0]


def locate_asar_file(asar_path: str, rel_parts: list[str]) -> tuple[int, int]:
    with open(asar_path, "rb") as f:
        hdr = f.read(16)
        _, _, _, json_size = struct.unpack("<IIII", hdr)
        meta = json.loads(f.read(json_size).decode("utf-8"))
    base = 16 + ((json_size + 3) & ~3)
    node = meta
    for part in rel_parts:
        node = node["files"][part]
    return base + int(node["offset"]), int(node["size"])


def _edit_outside_code(html: str, edit: Any) -> str:
    """Run edit() on the HTML outside <script> and <style> blocks."""
    parts = re.split(r"(<script\b.*?</script>|<style\b.*?</style>)", html, flags=re.S | re.I)
    for i in range(0, len(parts), 2):
        parts[i] = edit(parts[i])
    return "".join(parts)


def free_html_room(text: str, need: int) -> tuple[str, int]:
    """Remove harmless bytes outside code so the hook fits without growing the file."""
    freed = 0
    for comment in HTML_CSS_COMMENTS:
        count = text.count(comment)
        if count:
            freed += count * len(comment)
            text = text.replace(comment, "")
    if freed >= need:
        return text, freed

    def drop_comments(chunk: str) -> str:
        nonlocal freed
        def repl(match: re.Match[str]) -> str:
            nonlocal freed
            freed += len(match.group(0))
            return ""
        return re.sub(r"<!--(?:(?!-->).)*-->", repl, chunk, flags=re.S)

    text = _edit_outside_code(text, drop_comments)
    if freed >= need:
        return text, freed

    def squeeze_ws(chunk: str) -> str:
        nonlocal freed
        def repl(match: re.Match[str]) -> str:
            nonlocal freed
            freed += len(match.group(0)) - 1
            return " "
        return re.sub(r"\s{2,}", repl, chunk)

    text = _edit_outside_code(text, squeeze_ws)
    return text, freed


def build_patched_main_html(raw_html: bytes) -> tuple[str, bytes | None, str]:
    """Return (status: 'PATCHED'|'UNPATCHED'|'MISMATCH', new_bytes_or_None, detail)."""
    if HTML_HOOK_SNIPPET.encode("utf-8") in raw_html:
        return "PATCHED", None, "main.html hook script present"
    text = raw_html.decode("utf-8", errors="replace")
    target = "performance.mark('mark_html_loaded');"
    if target not in text:
        return "MISMATCH", None, "mark_html_loaded anchor missing in main.html"

    insertion = HTML_HOOK_SNIPPET + "\n      "
    need = len(insertion.encode("utf-8"))
    trimmed, freed = free_html_room(text, need)
    if freed < need:
        return (
            "MISMATCH",
            None,
            f"main.html has only {freed} of {need} spare bytes (client build differs)",
        )

    patched_text = trimmed.replace(target, insertion + target, 1)
    encoded = patched_text.encode("utf-8")
    diff = len(raw_html) - len(encoded)
    if diff < 0:
        return "MISMATCH", None, f"main.html overflow by {-diff} bytes"
    anchor_end = b"</html>"
    idx = encoded.rfind(anchor_end)
    if idx < 0:
        encoded = encoded + (b" " * diff)
    else:
        encoded = encoded[:idx] + (b" " * diff) + encoded[idx:]
    if len(encoded) != len(raw_html):
        return "MISMATCH", None, "main.html byte length mismatch after pad"
    return "UNPATCHED", encoded, "main.html ready for V2 hook injection"


def inspect_asar_patches(asar_path: str) -> dict[str, Any]:
    if not os.path.isfile(asar_path):
        return {"exists": False, "path": asar_path, "error": "app.asar not found"}
    try:
        html_off, html_sz = locate_asar_file(asar_path, ["output", "main.html"])
        js_off, js_sz = locate_asar_file(asar_path, ["output", "main.js"])
        with open(asar_path, "rb") as f:
            f.seek(html_off)
            raw_html = f.read(html_sz)
            f.seek(js_off)
            raw_js = f.read(js_sz)
    except Exception as exc:
        return {"exists": True, "path": asar_path, "error": str(exc)}

    details: list[tuple[str, str]] = []
    js_edits: list[tuple[str, int, int, bytes]] = []
    patched = 0
    pending = 0
    unknown = 0

    html_state, new_html, html_msg = build_patched_main_html(raw_html)
    details.append((html_state, html_msg))
    if html_state == "PATCHED":
        patched += 1
    elif html_state == "UNPATCHED":
        pending += 1
    else:
        unknown += 1

    for pid, label, old_variants, new_bytes in ASAR_JS_PATCHES:
        c_new = raw_js.count(new_bytes)
        if c_new == 1:
            patched += 1
            details.append(("PATCHED", f"{pid}: {label}"))
            continue
        matched_old = None
        for old_b in old_variants:
            if len(old_b) != len(new_bytes):
                unknown += 1
                details.append(("MISMATCH", f"{pid}: internal length mismatch {len(old_b)} vs {len(new_bytes)}"))
                matched_old = False
                break
            if raw_js.count(old_b) == 1:
                matched_old = old_b
                break
        if matched_old is False:
            continue
        if matched_old is not None:
            pending += 1
            js_edits.append((pid, raw_js.index(matched_old), len(matched_old), new_bytes))
            details.append(("UNPATCHED", f"{pid}: {label}"))
        else:
            unknown += 1
            details.append(("MISMATCH", f"{pid}: pattern missing (new={c_new})"))

    total = 1 + len(ASAR_JS_PATCHES)
    if unknown > 0:
        version = "mismatch"
    elif patched == total:
        version = "v2"
    elif patched >= 4 and pending > 0:
        version = "v1-upgrade-available"
    else:
        version = "stock"

    return {
        "exists": True,
        "path": asar_path,
        "backup_exists": os.path.isfile(asar_path + ".bak"),
        "version": version,
        "patched": patched,
        "pending": pending,
        "unknown": unknown,
        "total": total,
        "details": details,
        "_html_edit": (html_off, new_html) if new_html is not None else None,
        "_js_off": js_off,
        "_js_sz": js_sz,
        "_js_edits": js_edits,
    }


def check_asar_status(asar_path: str) -> dict[str, Any]:
    res = inspect_asar_patches(asar_path)
    return {k: v for k, v in res.items() if not k.startswith("_")}


def apply_asar_patch(asar_path: str) -> tuple[bool, str]:
    info = inspect_asar_patches(asar_path)
    if not info.get("exists"):
        return False, f"app.asar not found: {asar_path}"
    if info.get("error"):
        return False, f"Could not read app.asar: {info['error']}"
    if info.get("unknown", 0) > 0:
        bad = [d[1] for d in info["details"] if d[0] == "MISMATCH"]
        return False, "Pattern mismatch in app.asar: " + "; ".join(bad)
    if info.get("pending", 0) == 0:
        return True, f"Meta Horizon UI is already up to date (V2 {info['patched']}/{info['total']})."

    bak_path = asar_path + ".bak"
    if not os.path.isfile(bak_path):
        shutil.copy2(asar_path, bak_path)

    with open(asar_path, "r+b") as f:
        html_edit = info.get("_html_edit")
        if html_edit is not None:
            html_off, new_html = html_edit
            f.seek(html_off)
            f.write(new_html)
        js_edits = info.get("_js_edits") or []
        if js_edits:
            js_off = info["_js_off"]
            js_sz = info["_js_sz"]
            f.seek(js_off)
            js_buf = bytearray(f.read(js_sz))
            for _, rel_idx, length, new_bytes in js_edits:
                js_buf[rel_idx : rel_idx + length] = new_bytes
            f.seek(js_off)
            f.write(js_buf)

    applied_count = (1 if info.get("_html_edit") else 0) + len(info.get("_js_edits") or [])
    return True, f"Applied {applied_count} V2 patches to the Meta Horizon UI ({asar_path})."


def revert_asar_patch(asar_path: str) -> tuple[bool, str]:
    bak_path = asar_path + ".bak"
    if not os.path.isfile(bak_path):
        return False, f"Backup not found: {bak_path}"
    shutil.copy2(bak_path, asar_path)
    return True, f"Restored {asar_path} from {bak_path}."


def read_hkcu_remote_headset() -> dict[str, int | None]:
    result: dict[str, int | None] = {name: None for name in OVERRIDE_REG_NAMES}
    if winreg is None:
        return result
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, REMOTE_HEADSET_KEY, 0, winreg.KEY_READ) as k:
            for name in OVERRIDE_REG_NAMES:
                try:
                    val, _ = winreg.QueryValueEx(k, name)
                    result[name] = int(val)
                except (FileNotFoundError, ValueError, TypeError):
                    result[name] = None
    except OSError:
        pass
    return result


def write_hkcu_remote_headset(values: dict[str, int | None]) -> None:
    if winreg is None:
        raise RuntimeError("Windows registry is not available.")
    with winreg.CreateKey(winreg.HKEY_CURRENT_USER, REMOTE_HEADSET_KEY) as k:
        for name, val in values.items():
            if val is None:
                try:
                    winreg.DeleteValue(k, name)
                except FileNotFoundError:
                    pass
            else:
                winreg.SetValueEx(k, name, 0, winreg.REG_DWORD, int(val))


def read_asw_disabled() -> int | None:
    if winreg is None:
        return None
    for flag in (winreg.KEY_WOW64_64KEY, 0):
        try:
            with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, OCULUS_HKLM_KEY, 0, winreg.KEY_READ | flag) as k:
                val, _ = winreg.QueryValueEx(k, "AswDisabled")
                return int(val)
        except OSError:
            pass
    return None


def write_asw_disabled(disabled: int) -> None:
    if winreg is None:
        raise RuntimeError("Windows registry is not available.")
    with winreg.CreateKeyEx(
        winreg.HKEY_LOCAL_MACHINE,
        OCULUS_HKLM_KEY,
        0,
        winreg.KEY_SET_VALUE | winreg.KEY_WOW64_64KEY,
    ) as k:
        winreg.SetValueEx(k, "AswDisabled", 0, winreg.REG_DWORD, int(disabled))


def get_service_status(service_name: str = "OVRService") -> str:
    try:
        cp = subprocess.run(["sc.exe", "query", service_name], capture_output=True, text=True, timeout=10)
        out = cp.stdout + cp.stderr
        m = re.search(r"(?:STATE|STATO)\s*:\s*\d+\s+(\w+)", out, re.I)
        if not m:
            m = re.search(r":\s*\d+\s+(RUNNING|STOPPED|PAUSED|START_PENDING|STOP_PENDING)\b", out)
        return m.group(1).upper() if m else "UNKNOWN"
    except Exception as exc:
        return f"ERROR ({exc})"


def restart_ovr_service() -> tuple[bool, str]:
    cmd = ["powershell", "-NoProfile", "-Command", "Restart-Service OVRService -Force -ErrorAction Stop"]
    cp = subprocess.run(cmd, capture_output=True, text=True, timeout=45)
    if cp.returncode == 0:
        return True, "OVRService restarted."
    return False, (cp.stderr or cp.stdout or f"Restart-Service failed (exit {cp.returncode})").strip()


def run_elevated_ops(ops: dict[str, Any]) -> tuple[bool, str]:
    if is_admin():
        msgs = []
        asar_action = ops.get("asar_action")
        asar_path = ops.get("asar_path")
        if asar_action == "patch" and asar_path:
            ok, msg = apply_asar_patch(asar_path)
            msgs.append(msg)
            if not ok:
                return False, "\n".join(msgs)
        elif asar_action == "revert" and asar_path:
            ok, msg = revert_asar_patch(asar_path)
            msgs.append(msg)
            if not ok:
                return False, "\n".join(msgs)
        if ops.get("asw_disabled") is not None:
            write_asw_disabled(int(ops["asw_disabled"]))
            msgs.append(f"HKLM\\Software\\Oculus\\AswDisabled = {int(ops['asw_disabled'])}")
        if ops.get("restart_service"):
            ok, msg = restart_ovr_service()
            msgs.append(msg)
            if not ok:
                return False, "\n".join(msgs)
        return True, "\n".join(msgs) if msgs else "No elevated operation was needed."

    with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False, encoding="utf-8") as tf:
        json.dump(ops, tf)
        cfg_path = tf.name
    out_path = cfg_path + ".result.txt"
    script_path = os.path.abspath(__file__)
    py_exe = sys.executable
    params = subprocess.list2cmdline([script_path, "--elevated-ops", cfg_path, "--elevated-out", out_path])

    rc = ctypes.windll.shell32.ShellExecuteW(None, "runas", py_exe, params, os.path.dirname(script_path), 0)
    if rc <= 32:
        try:
            os.remove(cfg_path)
        except OSError:
            pass
        return False, f"Elevation cancelled or not supported (rc={rc})."

    deadline = time.time() + 45.0
    while time.time() < deadline:
        if os.path.isfile(out_path):
            time.sleep(0.2)
            break
        time.sleep(0.25)

    try:
        os.remove(cfg_path)
    except OSError:
        pass

    if not os.path.isfile(out_path):
        return False, "The admin helper did not answer within 45 seconds."

    try:
        with open(out_path, "r", encoding="utf-8", errors="replace") as f:
            res = json.load(f)
    finally:
        try:
            os.remove(out_path)
        except OSError:
            pass
    return bool(res.get("ok")), str(res.get("message", ""))


def find_adb(explicit: str | None = None) -> str | None:
    if explicit and os.path.isfile(explicit):
        return explicit
    which_adb = shutil.which("adb")
    if which_adb:
        return which_adb
    candidates = [
        r"D:\Programmi\Touch Portal\plugins\adb\platform-tools\adb.exe",
        os.path.join(os.environ.get("LOCALAPPDATA", ""), "Android", "Sdk", "platform-tools", "adb.exe"),
        os.path.join(os.environ.get("USERPROFILE", ""), "platform-tools", "adb.exe"),
        r"C:\platform-tools\adb.exe",
    ]
    for c in candidates:
        if c and os.path.isfile(c):
            return c
    return None


def _run_adb(adb_path: str, args: list[str], serial: str | None = None, timeout: int = 12) -> tuple[int, str]:
    cmd = [adb_path]
    if serial:
        cmd.extend(["-s", serial])
    cmd.extend(args)
    kw: dict[str, Any] = {"capture_output": True, "text": True, "timeout": timeout}
    if sys.platform == "win32":
        kw["creationflags"] = getattr(subprocess, "CREATE_NO_WINDOW", 0)
    cp = subprocess.run(cmd, **kw)
    out = (cp.stdout or "") + (("\n" + cp.stderr) if cp.stderr else "")
    return cp.returncode, out.strip()


def detect_adb_headset(adb_path: str | None = None) -> dict[str, Any]:
    adb = find_adb(adb_path)
    if not adb:
        return {"adb_found": False, "connected": False, "error": "adb.exe not found"}

    rc, out = _run_adb(adb, ["devices", "-l"])
    if rc != 0:
        return {"adb_found": True, "adb_path": adb, "connected": False, "error": out}

    devices = []
    for line in out.splitlines()[1:]:
        line = line.strip()
        if not line:
            continue
        parts = line.split()
        if len(parts) >= 2 and parts[1] == "device":
            devices.append(parts[0])
        elif len(parts) >= 2 and parts[1] == "unauthorized":
            return {
                "adb_found": True,
                "adb_path": adb,
                "connected": False,
                "serial": parts[0],
                "error": "Device not authorized: accept the USB debugging prompt in the headset.",
            }

    if not devices:
        return {"adb_found": True, "adb_path": adb, "connected": False, "error": "No ADB headset connected."}

    serial = devices[0]
    shell_cmd = (
        "echo DEV=$(getprop ro.product.device); "
        "echo MODEL=$(getprop ro.product.model); "
        "echo RATE=$(getprop debug.oculus.refreshRate); "
        "echo SCALING=$(getprop debug.oculus.forceDisplayScaling); "
        "echo ALLRATES=$(getprop debug.oculus.allRefreshRates); "
        "echo SFRATE=$(getprop debug.sf.refresh_rate)"
    )
    rc, props_out = _run_adb(adb, ["shell", shell_cmd], serial=serial)
    props: dict[str, str] = {}
    for line in props_out.splitlines():
        if "=" in line:
            k, v = line.split("=", 1)
            props[k.strip()] = v.strip()

    dev_code = props.get("DEV", "").lower()
    if dev_code == "monterey":
        family = "quest1"
    elif dev_code == "eureka":
        family = "quest3"
    else:
        family = "quest2"

    return {
        "adb_found": True,
        "adb_path": adb,
        "connected": True,
        "serial": serial,
        "device_code": dev_code,
        "headset_family": family,
        "device_name": DEVICE_NAMES.get(dev_code, props.get("MODEL", dev_code or "Quest")),
        "refresh_rate": props.get("RATE", ""),
        "force_display_scaling": props.get("SCALING", ""),
        "all_refresh_rates": props.get("ALLRATES", ""),
        "sf_refresh_rate": props.get("SFRATE", ""),
    }


def apply_adb_refresh_rate(hz: int, adb_path: str | None = None, display_scaling: str = "auto") -> tuple[bool, str]:
    info = detect_adb_headset(adb_path)
    if not info.get("connected"):
        return False, f"ADB skipped: {info.get('error', 'no headset connected')}"

    adb = info["adb_path"]
    serial = info["serial"]
    dev_code = info.get("device_code", "")

    if dev_code == "monterey":
        cmds = [
            "setprop debug.oculus.allRefreshRates 1",
            f"setprop debug.oculus.refreshRate {hz}",
            f"setprop debug.sf.refresh_rate {hz}",
            f"settings put system peak_refresh_rate {hz}",
            f"settings put system min_refresh_rate {hz}",
            f"settings put global peak_refresh_rate {hz}",
            f"settings put global min_refresh_rate {hz}",
        ]
        mode_desc = f"Quest 1 props + system/global -> {hz} Hz"
    elif dev_code == "eureka":
        if display_scaling == "on":
            scale_val = 1
        elif display_scaling == "off":
            scale_val = 0
        else:
            scale_val = 1 if hz > 208 else 0
        cmds = [
            f"setprop debug.oculus.forceDisplayScaling {scale_val}",
            f"setprop debug.oculus.refreshRate {hz}",
            f"settings put system peak_refresh_rate {hz}",
            f"settings put system min_refresh_rate {hz}",
        ]
        mode_label = "display-scaled" if scale_val else "uncompressed"
        mode_desc = f"Quest 3 {mode_label} (forceDisplayScaling={scale_val}) -> {hz} Hz"
    else:
        cmds = [
            f"setprop debug.oculus.refreshRate {hz}",
            f"settings put system peak_refresh_rate {hz}",
            f"settings put system min_refresh_rate {hz}",
        ]
        if display_scaling in ("on", "off"):
            scale_val = 1 if display_scaling == "on" else 0
            cmds.insert(0, f"setprop debug.oculus.forceDisplayScaling {scale_val}")
        mode_desc = f"{info.get('device_name')} -> {hz} Hz"

    rc, out = _run_adb(adb, ["shell", "; ".join(cmds)], serial=serial, timeout=15)
    if rc != 0:
        return False, f"ADB failed on {serial}: {out}"
    return True, f"ADB applicato su {info.get('device_name')} [{serial}]: {mode_desc}"


def push_q1_module_adb(adb_path: str | None = None) -> tuple[bool, str]:
    zip_path = os.path.join(SCRIPT_DIR, "quest1_module", "q1_link_104hz.zip")
    if not os.path.isfile(zip_path):
        return False, f"Module not found: {zip_path}"
    info = detect_adb_headset(adb_path)
    if not info.get("connected"):
        return False, info.get("error", "No headset connected over ADB.")
    dest = "/sdcard/Download/q1_link_104hz.zip"
    rc, out = _run_adb(info["adb_path"], ["push", zip_path, dest], serial=info["serial"], timeout=25)
    if rc != 0:
        return False, f"ADB push failed: {out}"
    return True, f"Module copied to {dest} on {info['device_name']} [{info['serial']}]. Install it from Magisk."


def _parse_kv_fields(line: str) -> dict[str, str]:
    idx = line.find("fields={")
    if idx < 0:
        return {}
    body = line[idx + 8 :].rstrip().rstrip("}")
    out: dict[str, str] = {}
    for part in body.split(", "):
        if "=" in part:
            k, v = part.split("=", 1)
            out[k.strip()] = v.strip()
    return out


def _read_log_text(path: str) -> str | None:
    try:
        with open(path, "r", encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return None


def diagnose_latest_log() -> dict[str, Any]:
    log_dir = get_oculus_local_dir()
    found = glob.glob(os.path.join(log_dir, "Service_*.txt"))

    def _mtime(path: str) -> float:
        try:
            return os.path.getmtime(path)
        except OSError:
            return 0.0

    candidates = sorted(found, key=_mtime, reverse=True)
    if not candidates:
        return {"found": False, "error": f"No Service_*.txt log found in {log_dir}"}

    # Prefer the newest log that contains streaming stats, else the newest readable log.
    target_log: str | None = None
    lines: list[str] = []
    for cand in candidates[:4]:
        text = _read_log_text(cand)
        if text is None:
            continue
        if "oculus_pc_xrs_stats_event" in text and "num_completed_frames" in text:
            target_log, lines = cand, text.splitlines()
            break
    if target_log is None:
        for cand in candidates:
            text = _read_log_text(cand)
            if text is not None:
                target_log, lines = cand, text.splitlines()
                break
    if target_log is None:
        return {
            "found": False,
            "error": f"No log in {log_dir} could be read (locked or no permission).",
        }

    sessions = []
    stats_rows = []
    encoder_backup_drops = 0

    for line in lines:
        if "Starting streaming session using" in line:
            sessions.append(line.strip())
        elif "dropped due to encoder backup" in line and "oculus_application_framework_error" not in line:
            encoder_backup_drops += 1
        elif "event=oculus_pc_xrs_stats_event" in line:
            kv = _parse_kv_fields(line)
            if "num_completed_frames" in kv:
                stats_rows.append(kv)

    findings: list[str] = []
    parsed_windows: list[dict[str, Any]] = []
    for row in stats_rows:
        fps = int(float(row.get("fps", "0") or 0))
        budget_ms = (1000.0 / fps) if fps > 0 else 0.0
        enc_p50 = float(row.get("encode_duration_seconds_p50", "0")) * 1000.0
        enc_p95 = float(row.get("encode_duration_seconds_p95", "0")) * 1000.0
        tx_p50 = float(row.get("transmission_duration_seconds_p50", "0")) * 1000.0
        tx_p95 = float(row.get("transmission_duration_seconds_p95", "0")) * 1000.0
        dec_p50 = float(row.get("decode_duration_seconds_p50", "0")) * 1000.0
        dec_p75 = float(row.get("decode_duration_seconds_p75", "0")) * 1000.0
        dec_p95 = float(row.get("decode_duration_seconds_p95", "0")) * 1000.0
        bitrate_p50 = float(row.get("dynamic_bitrate_mbps_p50", "0"))
        bitrate_max = int(float(row.get("encode-bitrate-mbps-max", "0") or 0))
        glitches_hb = int(float(row.get("num_glitches_with_high_bitrate", "0") or 0))
        enc_backups = int(float(row.get("encoder_backups", "0") or 0))
        lost_frames = int(float(row.get("lost_pc_presented_frames", "0") or 0))
        completed_frames = int(float(row.get("num_completed_frames", "0") or 0))
        w = row.get("encode_width", "?")
        h = row.get("encode_height", "?")
        codec = row.get("codec", "?")

        parsed_windows.append({
            "hmd": row.get("connected_hmd_type", "?"),
            "fps": fps,
            "budget_ms": round(budget_ms, 2),
            "codec": codec,
            "encode_res": f"{w}x{h}",
            "bitrate_mbps_p50": round(bitrate_p50, 1),
            "bitrate_mbps_max": bitrate_max,
            "encode_p50_ms": round(enc_p50, 2),
            "encode_p95_ms": round(enc_p95, 2),
            "transfer_p50_ms": round(tx_p50, 2),
            "transfer_p95_ms": round(tx_p95, 2),
            "decode_p50_ms": round(dec_p50, 2),
            "decode_p75_ms": round(dec_p75, 2),
            "decode_p95_ms": round(dec_p95, 2),
            "glitches_high_bitrate": glitches_hb,
            "encoder_backups": enc_backups,
            "lost_pc_presented_frames": lost_frames,
            "num_completed_frames": completed_frames,
        })

    if parsed_windows:
        last = parsed_windows[-1]
        budget = last["budget_ms"]
        if budget > 0:
            if last["decode_p75_ms"] > budget or last["decode_p95_ms"] > budget:
                findings.append(
                    f"DECODER BOTTLENECK: headset decode ({last['decode_p75_ms']:.2f} ms p75 / "
                    f"{last['decode_p95_ms']:.2f} ms p95) exceeds {last['fps']} Hz budget ({budget:.2f} ms). "
                    "Lower BitrateMbps or EncodeWidth."
                )
            if last["encode_p95_ms"] > budget:
                findings.append(
                    f"ENCODER BOTTLENECK: NVENC p95={last['encode_p95_ms']:.2f} ms exceeds frame budget "
                    f"({budget:.2f} ms). Lower EncodeWidth."
                )
            if last["glitches_high_bitrate"] > 35:
                findings.append(
                    f"HIGH-BITRATE GLITCHES: {last['glitches_high_bitrate']} events/min at "
                    f"{last['bitrate_mbps_p50']:.0f} Mbps."
                )
        if not findings:
            findings.append(
                f"OK: decode p95 ({last['decode_p95_ms']:.2f} ms) and encode p95 ({last['encode_p95_ms']:.2f} ms) "
                f"are within the {budget:.2f} ms frame budget."
            )
    else:
        findings.append("No completed 60s XRStreaming telemetry window found in the latest log.")

    return {
        "found": True,
        "log_path": target_log,
        "sessions": sessions,
        "encoder_backup_drops": encoder_backup_drops,
        "windows": parsed_windows,
        "findings": findings,
    }


def format_diagnose_report(diag: dict[str, Any]) -> str:
    if not diag.get("found"):
        return diag.get("error", "No log found.")
    lines = [
        f"Log: {diag['log_path']}",
        f"Total 'encoder backup' drops in the log: {diag['encoder_backup_drops']}",
    ]
    if diag["sessions"]:
        lines.append("Last session: " + diag["sessions"][-1][-110:])
    for i, w in enumerate(diag["windows"][-3:], 1):
        lines.append(
            f"[Window #{i}] {w['hmd']} | {w['fps']} Hz (budget {w['budget_ms']:.2f}ms) | "
            f"{w['codec']} {w['encode_res']} @ {w['bitrate_mbps_p50']:.0f} Mbps (max {w['bitrate_mbps_max']})"
        )
        lines.append(
            f"   Encode p50/p95: {w['encode_p50_ms']:.2f}/{w['encode_p95_ms']:.2f}ms | "
            f"Transfer p50/p95: {w['transfer_p50_ms']:.2f}/{w['transfer_p95_ms']:.2f}ms | "
            f"Decode p50/p75/p95: {w['decode_p50_ms']:.2f}/{w['decode_p75_ms']:.2f}/{w['decode_p95_ms']:.2f}ms"
        )
        lines.append(
            f"   Glitches(high_bitrate)={w['glitches_high_bitrate']}, "
            f"encoder_backups={w['encoder_backups']}, lost_pc_frames={w['lost_pc_presented_frames']}"
        )
    lines.append("Verdict:")
    for f_msg in diag["findings"]:
        lines.append(f"  * {f_msg}")
    return "\n".join(lines)


def get_full_status(asar_path: str, adb_path: str | None = None) -> dict[str, Any]:
    return {
        "registry": read_hkcu_remote_headset(),
        "asw_disabled": read_asw_disabled(),
        "ovr_service": get_service_status(),
        "asar": check_asar_status(asar_path),
        "ui_hook": read_ui_hook_config(),
        "adb": detect_adb_headset(adb_path),
        "presets": {k: asdict(v) for k, v in PRESETS.items()},
    }


def format_status_report(asar_path: str, adb_path: str | None = None) -> str:
    st = get_full_status(asar_path, adb_path)
    reg = st["registry"]
    asar = st["asar"]
    hook = st["ui_hook"]
    adb_info = st["adb"]

    lines = [
        "=== PC Registry (HKCU\\Software\\Oculus\\RemoteHeadset) ===",
        "  " + ", ".join(f"{k}={reg[k]}" for k in OVERRIDE_REG_NAMES),
        f"  HKLM\\Software\\Oculus\\AswDisabled = {st['asw_disabled']}",
        f"  OVRService State = {st['ovr_service']}",
        "",
        "=== Meta Horizon Client UI (app.asar + Hook) ===",
        f"  Path: {asar.get('path')}",
    ]
    if asar.get("error"):
        lines.append(f"  Error: {asar['error']}")
    else:
        lines.append(
            f"  Patch version: {asar['version']} ({asar['patched']}/{asar['total']} ok, "
            f"{asar['pending']} pending, {asar['unknown']} unknown) | Backup: {asar['backup_exists']}"
        )
    lines.append(
        f"  UI hook ({'present' if hook['hook_exists'] else 'missing'}): extraRates={hook.get('extraRates')}, activeHz={hook.get('activeHz')}"
    )
    lines.append("")
    lines.append("=== Connected headset (ADB) ===")
    if adb_info.get("connected"):
        lines.append(f"  {adb_info['device_name']} ({adb_info['device_code']}, serial {adb_info['serial']})")
        lines.append(
            f"  debug.oculus.refreshRate={adb_info['refresh_rate'] or '(unset)'}, "
            f"forceDisplayScaling={adb_info['force_display_scaling'] or '(unset)'}, "
            f"debug.sf.refresh_rate={adb_info['sf_refresh_rate'] or '(unset)'}"
        )
    else:
        lines.append(f"  {adb_info.get('error', 'Not connected')}")
    return "\n".join(lines)


def _infer_ui_rates(hz: int | None, family: str | None, explicit_rates: list[int] | None) -> list[int]:
    if explicit_rates:
        rates = [r for r in explicit_rates if 60 <= r <= 240]
    elif family and family in DEVICE_DEFAULT_RATES:
        rates = list(DEVICE_DEFAULT_RATES[family])
    elif hz is not None and hz > 125:
        rates = list(DEVICE_DEFAULT_RATES["quest3"])
    elif hz in (90, 102, 104):
        rates = list(DEVICE_DEFAULT_RATES["quest1"])
    else:
        rates = [hz] if hz and hz >= 72 else []
    if hz is not None and 60 <= hz <= 240 and hz not in rates:
        rates.append(hz)
    return sorted(set(rates))


def apply_configuration(
    *,
    hz: int | None,
    bitrate: int | None,
    dbr: int | None,
    dbr_max: int | None,
    encode_width: int | None,
    hevc: int | None,
    num_slices: int | None,
    asw_disabled: int | None,
    patch_ui: bool,
    revert_ui: bool,
    apply_adb: bool,
    display_scaling: str,
    restart_service: bool,
    asar_path: str,
    adb_path: str | None,
    ui_rates: list[int] | None = None,
    headset_family: str | None = None,
    reset_mode: bool = False,
) -> tuple[bool, list[str]]:
    logs: list[str] = []

    if encode_width is not None and encode_width > 0 and encode_width % 16 != 0:
        encode_width = (encode_width // 16) * 16
        logs.append(f"EncodeWidth rounded down to a multiple of 16: {encode_width} px.")

    if hz is not None and not (60 <= hz <= 240):
        return False, [f"Invalid refresh rate: {hz} Hz (supported range: 60..240 Hz)."]

    prev_registry = read_hkcu_remote_headset()
    prev_hook = read_ui_hook_config()

    reg_payload = {
        "RefreshRate": hz,
        "BitrateMbps": bitrate,
        "DBR": dbr,
        "DBRMax": dbr_max,
        "EncodeWidth": encode_width,
        "HEVC": hevc,
        "NumSlices": num_slices,
    }
    write_hkcu_remote_headset(reg_payload)
    if reset_mode:
        logs.append("Removed all custom overrides from HKCU\\Software\\Oculus\\RemoteHeadset.")
    else:
        logs.append(
            "PC registry updated: "
            + ", ".join(f"{k}={v}" for k, v in reg_payload.items() if v is not None)
        )

    if reset_mode:
        if revert_ui:
            removed = remove_ui_hook_files()
            if removed:
                logs.append("Removed the UI hook files in %LOCALAPPDATA%\\Oculus.")
        else:
            write_ui_hook_files(prev_hook.get("extraRates") or [], None)
    else:
        resolved_rates = _infer_ui_rates(hz, headset_family, ui_rates)
        write_ui_hook_files(resolved_rates, hz)
        logs.append(f"Meta Horizon UI list updated: {resolved_rates} Hz (active: {hz} Hz).")

    elev_ops: dict[str, Any] = {}
    if revert_ui:
        asar_info = check_asar_status(asar_path)
        if asar_info.get("backup_exists") and asar_info.get("patched", 0) > 0:
            elev_ops["asar_action"] = "revert"
            elev_ops["asar_path"] = asar_path
        elif not asar_info.get("backup_exists"):
            logs.append("UI restore skipped: app.asar.bak backup not found.")
        else:
            logs.append("Meta Horizon UI is already at the original state.")
    elif patch_ui:
        asar_info = check_asar_status(asar_path)
        if asar_info.get("unknown", 0) > 0:
            logs.append(f"UI patch warning: {asar_info.get('error') or 'pattern mismatch in app.asar'}")
        elif asar_info.get("pending", 0) > 0:
            elev_ops["asar_action"] = "patch"
            elev_ops["asar_path"] = asar_path
        else:
            logs.append(f"Meta Horizon UI is already patched (V2 {asar_info['patched']}/{asar_info['total']}).")

    if asw_disabled is not None:
        current_asw = read_asw_disabled()
        if current_asw != int(asw_disabled):
            elev_ops["asw_disabled"] = int(asw_disabled)

    if restart_service:
        elev_ops["restart_service"] = True

    if elev_ops:
        ok_elev, msg_elev = run_elevated_ops(elev_ops)
        if msg_elev:
            logs.extend(msg_elev.splitlines())
        if not ok_elev:
            rolled_back = True
            try:
                write_hkcu_remote_headset(prev_registry)
                if prev_hook.get("hook_exists"):
                    write_ui_hook_files(prev_hook.get("extraRates") or [], prev_hook.get("activeHz"))
                else:
                    remove_ui_hook_files()
            except Exception as exc:
                rolled_back = False
                logs.append(f"Rollback failed: {exc}")
            if rolled_back:
                logs.append("Rolled back the registry and the UI hook because the elevated step did not finish.")
            return False, logs

    if apply_adb:
        if hz is None:
            logs.append("ADB skipped: no refresh rate was selected.")
        else:
            ok_adb, msg_adb = apply_adb_refresh_rate(hz, adb_path=adb_path, display_scaling=display_scaling)
            logs.append(msg_adb)
            if not ok_adb:
                return False, logs

    return True, logs


# ---------------------------------------------------------------------------
# Web Desktop App Backend (Microsoft Edge --app / Chrome --app / Browser)
# ---------------------------------------------------------------------------

def _find_app_browser() -> tuple[str, str] | None:
    edge_paths = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ]
    for p in edge_paths:
        if os.path.isfile(p):
            return ("edge", p)
    chrome_paths = [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ]
    for p in chrome_paths:
        if os.path.isfile(p):
            return ("chrome", p)
    return None


def make_web_handler(state: dict[str, Any]):
    class ApiHandler(BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: Any) -> None:
            return

        def _send_json(self, code: int, payload: Any) -> None:
            body = json.dumps(payload).encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(body)

        def _read_json(self) -> dict[str, Any]:
            length = int(self.headers.get("Content-Length", "0") or 0)
            if length <= 0:
                return {}
            raw = self.rfile.read(length)
            return json.loads(raw.decode("utf-8"))

        def do_GET(self) -> None:
            path = urlparse(self.path).path
            if path in ("/", "/index.html", "/ui.html"):
                ui_file = os.path.join(SCRIPT_DIR, "ui.html")
                if not os.path.isfile(ui_file):
                    self.send_error(404, "ui.html not found")
                    return
                with open(ui_file, "rb") as f:
                    data = f.read()
                data = data.replace(b"__API_TOKEN__", str(state.get("token") or "").encode("utf-8"))
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(data)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(data)
                return
            if path == "/icon.png":
                icon_file = os.path.join(SCRIPT_DIR, "assets", "icon.png")
                if not os.path.isfile(icon_file):
                    self.send_error(404)
                    return
                with open(icon_file, "rb") as f:
                    data = f.read()
                self.send_response(200)
                self.send_header("Content-Type", "image/png")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
                return
            if path == "/favicon.ico":
                ico_file = os.path.join(SCRIPT_DIR, "assets", "icon.ico")
                if not os.path.isfile(ico_file):
                    self.send_error(404)
                    return
                with open(ico_file, "rb") as f:
                    data = f.read()
                self.send_response(200)
                self.send_header("Content-Type", "image/x-icon")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
                return
            if path in ("/api/status", "/api/diagnose"):
                if not self._authorized():
                    return
                state["last_ping"] = time.monotonic()
                state["connected_once"] = True
                try:
                    if path == "/api/status":
                        payload = get_full_status(state["asar_path"], state["adb_path"])
                    else:
                        payload = diagnose_latest_log()
                except Exception as exc:
                    self._send_json(500, {"ok": False, "error": str(exc)})
                    return
                self._send_json(200, payload)
                return
            self.send_error(404)

        def _authorized(self) -> bool:
            token = str(state.get("token") or "")
            if not token:
                return True
            origin = self.headers.get("Origin")
            expected = f"http://127.0.0.1:{self.server.server_address[1]}"
            if origin and origin != expected:
                self._send_json(403, {"ok": False, "logs": ["Cross-origin request refused."]})
                return False
            if self.headers.get("X-Api-Token", "") != token:
                self._send_json(403, {"ok": False, "logs": ["Missing or invalid API token."]})
                return False
            return True

        def do_POST(self) -> None:
            path = urlparse(self.path).path
            if path == "/api/shutdown":
                self._send_json(200, {"ok": True})
                state["shutdown_event"].set()
                return
            if not self._authorized():
                return
            try:
                self._handle_post(path)
            except Exception as exc:
                self._send_json(500, {"ok": False, "logs": [f"Server error: {exc}"]})

        def _handle_post(self, path: str) -> None:
            asar_path = state["asar_path"]
            adb_path = state["adb_path"]

            if path == "/api/heartbeat":
                state["last_ping"] = time.monotonic()
                state["connected_once"] = True
                self._send_json(200, {"ok": True})
                return

            if path == "/api/apply":
                data = self._read_json()
                hz = as_int(data.get("hz"))
                if hz is None or not (60 <= hz <= 240):
                    self._send_json(400, {
                        "ok": False,
                        "logs": ["Refresh rate must be a number from 60 to 240 Hz."],
                        "status": get_full_status(asar_path, adb_path),
                    })
                    return
                bitrate = as_int(data.get("bitrate"))
                width = as_int(data.get("encode_width"))
                hevc = as_int(data.get("hevc"), 0) or 0
                slices = as_int(data.get("num_slices"), 5) or 5
                asw_disabled = 1 if data.get("asw_disabled", True) else 0
                raw_rates = data.get("ui_rates")
                ui_rates = None
                if isinstance(raw_rates, list):
                    ui_rates = [r for r in (as_int(x) for x in raw_rates) if r is not None]
                ok, logs = apply_configuration(
                    hz=hz,
                    bitrate=bitrate,
                    dbr=0,
                    dbr_max=0,
                    encode_width=width,
                    hevc=hevc,
                    num_slices=slices,
                    asw_disabled=asw_disabled,
                    patch_ui=bool(data.get("patch_ui", True)),
                    revert_ui=False,
                    apply_adb=bool(data.get("apply_adb", True)),
                    display_scaling=str(data.get("display_scaling", "auto")),
                    restart_service=bool(data.get("restart_service", True)),
                    asar_path=asar_path,
                    adb_path=adb_path,
                    ui_rates=ui_rates,
                    headset_family=data.get("headset_family"),
                    reset_mode=False,
                )
                self._send_json(200, {"ok": ok, "logs": logs, "status": get_full_status(asar_path, adb_path)})
                return

            if path == "/api/reset":
                data = self._read_json()
                ok, logs = apply_configuration(
                    hz=None,
                    bitrate=None,
                    dbr=None,
                    dbr_max=None,
                    encode_width=None,
                    hevc=None,
                    num_slices=None,
                    asw_disabled=0,
                    patch_ui=False,
                    revert_ui=bool(data.get("revert_ui", True)),
                    apply_adb=False,
                    display_scaling="auto",
                    restart_service=bool(data.get("restart_service", True)),
                    asar_path=asar_path,
                    adb_path=adb_path,
                    reset_mode=True,
                )
                self._send_json(200, {"ok": ok, "logs": logs, "status": get_full_status(asar_path, adb_path)})
                return

            if path == "/api/patch-ui":
                data = self._read_json()
                raw_rates = data.get("ui_rates")
                if not isinstance(raw_rates, list):
                    raw_rates = [90, 104]
                extra_rates = [r for r in (as_int(x) for x in raw_rates) if r is not None]
                reg = read_hkcu_remote_headset()
                write_ui_hook_files(extra_rates, reg.get("RefreshRate"))
                ok, msg = run_elevated_ops({"asar_action": "patch", "asar_path": asar_path})
                self._send_json(200, {"ok": ok, "logs": msg.splitlines(), "status": get_full_status(asar_path, adb_path)})
                return

            if path == "/api/revert-ui":
                ok, msg = run_elevated_ops({"asar_action": "revert", "asar_path": asar_path})
                if ok:
                    remove_ui_hook_files()
                self._send_json(200, {"ok": ok, "logs": msg.splitlines(), "status": get_full_status(asar_path, adb_path)})
                return

            if path == "/api/push-q1-module":
                ok, msg = push_q1_module_adb(adb_path)
                self._send_json(200, {"ok": ok, "logs": [msg]})
                return

            if path == "/api/open-q1-folder":
                q1_dir = os.path.join(SCRIPT_DIR, "quest1_module")
                if sys.platform == "win32" and os.path.isdir(q1_dir):
                    subprocess.Popen(["explorer.exe", q1_dir])
                    self._send_json(200, {"ok": True, "logs": [f"Opened folder {q1_dir}"]})
                else:
                    self._send_json(200, {"ok": False, "logs": [f"Folder not found: {q1_dir}"]})
                return

            self.send_error(404)

    return ApiHandler


def start_web_server(asar_path: str, adb_path: str | None) -> tuple[ThreadingHTTPServer, int, dict[str, Any]]:
    state: dict[str, Any] = {
        "asar_path": asar_path,
        "adb_path": adb_path,
        "shutdown_event": threading.Event(),
        "last_ping": time.monotonic(),
        "connected_once": False,
        "token": secrets.token_urlsafe(24),
    }
    server = ThreadingHTTPServer(("127.0.0.1", 0), make_web_handler(state))
    port = server.server_address[1]
    t = threading.Thread(target=server.serve_forever, daemon=True)
    t.start()
    return server, port, state


def launch_web_gui(asar_path: str, adb_path: str | None) -> int:
    ui_file = os.path.join(SCRIPT_DIR, "ui.html")
    if not os.path.isfile(ui_file):
        return launch_tk_gui(asar_path, adb_path)

    server, port, state = start_web_server(asar_path, adb_path)
    url = f"http://127.0.0.1:{port}/"
    browser = _find_app_browser()
    profile_dir = tempfile.mkdtemp(prefix="mlhz_ui_")
    proc = None
    started = time.monotonic()

    try:
        if browser is not None:
            _, exe = browser
            proc = subprocess.Popen([
                exe,
                f"--app={url}",
                f"--user-data-dir={profile_dir}",
                "--window-size=1020,760",
                "--no-first-run",
                "--no-default-browser-check",
            ])
        else:
            webbrowser.open(url)

        while not state["shutdown_event"].is_set():
            if proc is not None and proc.poll() is not None:
                # Edge/Chrome app exited; wait briefly in case an existing instance took over
                if not state["connected_once"]:
                    time.sleep(0.5)
                    if not state["connected_once"]:
                        break
                elif time.monotonic() - state["last_ping"] > 4.0:
                    break
            if not state["connected_once"] and time.monotonic() - started > 60.0:
                # The browser never opened the page; do not hang forever.
                break
            if state["connected_once"] and (time.monotonic() - state["last_ping"] > 10.0):
                break
            state["shutdown_event"].wait(0.4)
    except KeyboardInterrupt:
        pass
    finally:
        server.shutdown()
        server.server_close()
        shutil.rmtree(profile_dir, ignore_errors=True)
    return 0


# ---------------------------------------------------------------------------
# Legacy Tkinter Fallback GUI (--tk-gui)
# ---------------------------------------------------------------------------

class UnlockerTkGUI:
    def __init__(self, root: Any, default_asar: str, default_adb: str | None) -> None:
        import tkinter as tk
        from tkinter import messagebox, scrolledtext, ttk

        self.tk = tk
        self.messagebox = messagebox
        self.root = root
        self.asar_path = default_asar
        self.adb_path = default_adb

        root.title(APP_TITLE)
        root.geometry("820x720")
        root.minsize(760, 660)
        root.configure(bg="#11151c")

        style = ttk.Style()
        try:
            style.theme_use("clam")
        except Exception:
            pass
        style.configure(".", background="#11151c", foreground="#e6edf3", fieldbackground="#1c2330")
        style.configure("TFrame", background="#11151c")
        style.configure("Card.TFrame", background="#18202c")
        style.configure("TLabel", background="#11151c", foreground="#e6edf3", font=("Segoe UI", 10))
        style.configure("Card.TLabel", background="#18202c", foreground="#e6edf3", font=("Segoe UI", 10))
        style.configure("Header.TLabel", background="#11151c", foreground="#ffffff", font=("Segoe UI Semibold", 14))
        style.configure("TCheckbutton", background="#18202c", foreground="#e6edf3")
        style.configure("TButton", background="#233044", foreground="#ffffff", padding=(10, 6))
        style.configure("Accent.TButton", background="#1f6feb", foreground="#ffffff", padding=(12, 7))

        main = ttk.Frame(root, padding=14)
        main.pack(fill="both", expand=True)
        ttk.Label(main, text=APP_TITLE, style="Header.TLabel").pack(anchor="w")

        top_card = ttk.Frame(main, style="Card.TFrame", padding=12)
        top_card.pack(fill="x", pady=(8, 10))
        row0 = ttk.Frame(top_card, style="Card.TFrame")
        row0.pack(fill="x")
        ttk.Label(row0, text="Preset:", style="Card.TLabel", width=12).pack(side="left")
        self.label_to_key = {p.label: p.key for p in PRESETS.values()}
        self.var_preset = tk.StringVar(value=PRESETS["q1-104-locked"].label)
        cb = ttk.Combobox(row0, textvariable=self.var_preset, values=list(self.label_to_key.keys()), state="readonly")
        cb.pack(side="left", fill="x", expand=True, padx=(0, 8))
        cb.bind("<<ComboboxSelected>>", self._on_preset_selected)

        hz_card = ttk.Frame(main, style="Card.TFrame", padding=12)
        hz_card.pack(fill="x", pady=(0, 10))
        self.var_hz = tk.IntVar(value=104)
        self.var_bitrate = tk.StringVar(value="110")
        self.var_width = tk.StringVar(value="2352")
        self.var_codec = tk.StringVar(value="AVC (H.264)")
        self.var_slices = tk.StringVar(value="5")
        self.var_scaling = tk.StringVar(value="auto")
        self.var_disable_asw = tk.BooleanVar(value=True)
        self.var_patch_ui = tk.BooleanVar(value=True)
        self.var_apply_adb = tk.BooleanVar(value=True)
        self.var_restart_svc = tk.BooleanVar(value=True)

        ttk.Label(hz_card, text="Refresh Rate (Hz):", style="Card.TLabel").pack(side="left")
        ttk.Spinbox(hz_card, from_=60, to=240, textvariable=self.var_hz, width=8).pack(side="left", padx=8)
        ttk.Label(hz_card, text="Bitrate:", style="Card.TLabel").pack(side="left")
        ttk.Entry(hz_card, textvariable=self.var_bitrate, width=7).pack(side="left", padx=6)
        ttk.Label(hz_card, text="Width:", style="Card.TLabel").pack(side="left")
        ttk.Entry(hz_card, textvariable=self.var_width, width=7).pack(side="left", padx=6)

        btn_row = ttk.Frame(main)
        btn_row.pack(fill="x", pady=(0, 10))
        ttk.Button(btn_row, text="Apply & Restart", style="Accent.TButton", command=self._apply_ui).pack(side="left", padx=(0, 8))
        ttk.Button(btn_row, text="Status", command=self._status_ui).pack(side="left", padx=(0, 8))
        ttk.Button(btn_row, text="Diagnose", command=self._diagnose_ui).pack(side="left", padx=(0, 8))

        self.console = scrolledtext.ScrolledText(main, height=18, bg="#0b0f14", fg="#c9d1d9", font=("Consolas", 9))
        self.console.pack(fill="both", expand=True)

    def _on_preset_selected(self, _e: Any = None) -> None:
        p = PRESETS[self.label_to_key[self.var_preset.get()]]
        if p.hz is not None:
            self.var_hz.set(p.hz)
        if p.bitrate is not None:
            self.var_bitrate.set(str(p.bitrate))
        if p.encode_width is not None:
            self.var_width.set(str(p.encode_width))

    def _status_ui(self) -> None:
        self.console.delete("1.0", "end")
        self.console.insert("end", format_status_report(self.asar_path, self.adb_path))

    def _diagnose_ui(self) -> None:
        self.console.delete("1.0", "end")
        self.console.insert("end", format_diagnose_report(diagnose_latest_log()))

    def _apply_ui(self) -> None:
        try:
            hz = int(self.var_hz.get())
        except Exception:
            hz = None
        bitrate = as_int(self.var_bitrate.get())
        width = as_int(self.var_width.get(), 0)
        if hz is None or not (60 <= hz <= 240) or bitrate is None or width is None:
            self.messagebox.showerror(APP_TITLE, "Refresh rate (60-240), bitrate and width must be numbers.")
            return
        ok, msgs = apply_configuration(
            hz=hz,
            bitrate=bitrate,
            dbr=0,
            dbr_max=0,
            encode_width=width,
            hevc=0,
            num_slices=5,
            asw_disabled=1 if self.var_disable_asw.get() else 0,
            patch_ui=self.var_patch_ui.get(),
            revert_ui=False,
            apply_adb=self.var_apply_adb.get(),
            display_scaling=self.var_scaling.get(),
            restart_service=self.var_restart_svc.get(),
            asar_path=self.asar_path,
            adb_path=self.adb_path,
        )
        self.console.delete("1.0", "end")
        self.console.insert("end", "\n".join(msgs))
        if ok:
            self.messagebox.showinfo(APP_TITLE, "Configuration applied.")


def launch_tk_gui(asar_path: str, adb_path: str | None) -> int:
    import tkinter as tk

    root = tk.Tk()
    UnlockerTkGUI(root, asar_path, adb_path)
    root.mainloop()
    return 0


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        description="UnLinked - Universal Meta Horizon Link refresh rate unlocker and telemetry tool."
    )
    p.add_argument("--gui", action="store_true", help="Launch desktop web GUI (default when no flags given)")
    p.add_argument("--tk-gui", action="store_true", help="Launch fallback Tkinter GUI")
    p.add_argument("--status", action="store_true", help="Show registry, app.asar V2, OVRService, and ADB status")
    p.add_argument("--diagnose", action="store_true", help="Analyze latest Oculus Service log telemetry")
    p.add_argument("--list-presets", action="store_true", help="List available headset presets")
    p.add_argument("--preset", choices=list(PRESETS.keys()), help="Apply a predefined headset profile")
    p.add_argument("--hz", type=int, help="Target refresh rate (60..240 Hz)")
    p.add_argument("--bitrate", type=int, help="Fixed bitrate in Mbps")
    p.add_argument("--dbr", type=int, help="Dynamic Bitrate (0 or 1)")
    p.add_argument("--dbr-max", type=int, help="Dynamic Bitrate max Mbps (0 = disabled)")
    p.add_argument("--encode-width", type=int, help="EncodeWidth in pixels (multiple of 16; 0 = auto)")
    p.add_argument("--codec", choices=["avc", "hevc"], help="Video encoder codec")
    p.add_argument("--slices", type=int, choices=[1, 2, 3, 4, 5], help="Encoder slice count (1..5)")
    p.add_argument("--ui-rates", help="Comma-separated refresh rates to expose in Meta Horizon UI (e.g. 90,104)")
    asw_grp = p.add_mutually_exclusive_group()
    asw_grp.add_argument("--disable-asw", action="store_true", help="Set HKLM AswDisabled=1")
    asw_grp.add_argument("--enable-asw", action="store_true", help="Set HKLM AswDisabled=0")
    p.add_argument("--display-scaling", choices=["auto", "on", "off"], default="auto", help="Quest 3 ADB display scaling")
    p.add_argument("--apply-adb", action="store_true", help="Apply refresh rate to connected headset via ADB")
    p.add_argument("--patch-ui", action="store_true", help="Apply V2 patch to app.asar and write UI hook")
    p.add_argument("--no-patch-ui", action="store_true", help="Skip patching app.asar (update registry/hook only)")
    p.add_argument("--revert-ui", action="store_true", help="Restore app.asar.bak and remove UI hook")
    p.add_argument("--check-ui", action="store_true", help="Check app.asar V2 patch status")
    p.add_argument("--reset", action="store_true", help="Remove custom RemoteHeadset registry overrides")
    p.add_argument("--no-restart", action="store_true", help="Skip restarting OVRService")
    p.add_argument("--asar", help="Explicit path to app.asar")
    p.add_argument("--adb", help="Explicit path to adb.exe")
    p.add_argument("--elevated-ops", help=argparse.SUPPRESS)
    p.add_argument("--elevated-out", help=argparse.SUPPRESS)
    return p


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)

    if args.elevated_ops:
        with open(args.elevated_ops, "r", encoding="utf-8") as f:
            ops = json.load(f)
        ok, msg = run_elevated_ops(ops)
        if args.elevated_out:
            with open(args.elevated_out, "w", encoding="utf-8") as f:
                json.dump({"ok": ok, "message": msg}, f)
        else:
            print(msg)
        return 0 if ok else 1

    asar_path = find_app_asar(args.asar)

    if args.list_presets:
        for k, pr in PRESETS.items():
            print(f"{k:15s} | {pr.label} | {pr.description}")
        return 0

    if args.tk_gui:
        return launch_tk_gui(asar_path, args.adb)

    no_action_flags = not any([
        args.status,
        args.diagnose,
        args.preset,
        args.hz is not None,
        args.bitrate is not None,
        args.dbr is not None,
        args.dbr_max is not None,
        args.encode_width is not None,
        args.codec is not None,
        args.slices is not None,
        args.ui_rates,
        args.display_scaling != "auto",
        args.disable_asw,
        args.enable_asw,
        args.apply_adb,
        args.patch_ui,
        args.revert_ui,
        args.check_ui,
        args.reset,
    ])
    if args.gui or no_action_flags:
        if not args.gui and (args.no_patch_ui or args.no_restart):
            print("Nothing to apply: --no-patch-ui and --no-restart only modify another action.")
            print("Add --hz, --preset, --dbr or another setting, or run without flags to open the GUI.")
            return 2
        return launch_web_gui(asar_path, args.adb)

    if args.status:
        print(format_status_report(asar_path, args.adb))
        return 0

    if args.check_ui:
        info = check_asar_status(asar_path)
        print(json.dumps(info, indent=2))
        return 0 if info.get("exists") and info.get("unknown", 0) == 0 else 1

    if args.diagnose:
        print(format_diagnose_report(diagnose_latest_log()))
        return 0

    if args.reset:
        ok, msgs = apply_configuration(
            hz=None,
            bitrate=None,
            dbr=None,
            dbr_max=None,
            encode_width=None,
            hevc=None,
            num_slices=None,
            asw_disabled=1 if args.disable_asw else 0,
            patch_ui=False,
            revert_ui=args.revert_ui,
            apply_adb=False,
            display_scaling=args.display_scaling,
            restart_service=not args.no_restart,
            asar_path=asar_path,
            adb_path=args.adb,
            reset_mode=True,
        )
        for m in msgs:
            print(m)
        return 0 if ok else 1

    pr = PRESETS[args.preset] if args.preset else None
    current = read_hkcu_remote_headset()

    hz = args.hz if args.hz is not None else (pr.hz if pr else current["RefreshRate"])
    bitrate = args.bitrate if args.bitrate is not None else (pr.bitrate if pr else current["BitrateMbps"])
    dbr = args.dbr if args.dbr is not None else (pr.dbr if pr else current["DBR"])
    dbr_max = args.dbr_max if args.dbr_max is not None else (pr.dbr_max if pr else current["DBRMax"])
    encode_width = (
        args.encode_width if args.encode_width is not None else (pr.encode_width if pr else current["EncodeWidth"])
    )
    hevc = (1 if args.codec == "hevc" else 0) if args.codec else (pr.hevc if pr else current["HEVC"])
    num_slices = args.slices if args.slices is not None else (pr.num_slices if pr else current["NumSlices"])
    asw_disabled = 1 if args.disable_asw else (0 if args.enable_asw else (pr.asw_disabled if pr else None))

    disp_scaling = args.display_scaling
    if disp_scaling == "auto" and pr is not None:
        if pr.adb_mode == "q3_scaled":
            disp_scaling = "on"
        elif pr.adb_mode == "q3_uncompressed":
            disp_scaling = "off"

    ui_rates = None
    if args.ui_rates:
        ui_rates = [int(x.strip()) for x in args.ui_rates.split(",") if x.strip()]
    elif pr is not None and pr.ui_rates:
        ui_rates = list(pr.ui_rates)

    should_patch_ui = False if args.no_patch_ui else (args.patch_ui or bool(pr and pr.hz is not None))

    ok, msgs = apply_configuration(
        hz=hz,
        bitrate=bitrate,
        dbr=dbr,
        dbr_max=dbr_max,
        encode_width=encode_width,
        hevc=hevc,
        num_slices=num_slices,
        asw_disabled=asw_disabled,
        patch_ui=should_patch_ui,
        revert_ui=args.revert_ui,
        apply_adb=args.apply_adb,
        display_scaling=disp_scaling,
        restart_service=not args.no_restart,
        asar_path=asar_path,
        adb_path=args.adb,
        ui_rates=ui_rates,
        headset_family=pr.headset_family if pr else None,
        reset_mode=False,
    )
    for m in msgs:
        print(m)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
