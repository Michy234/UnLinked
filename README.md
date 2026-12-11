# UnLinked — Universal Meta Horizon Link Refresh Rate Unlocker

A lightweight Windows utility (Desktop UI + CLI) to unlock custom refresh rates (**60–240 Hz**) on **Meta Horizon Link** across **Meta Quest 1, Quest 2, Quest Pro, Quest 3, and Quest 3S**, expose unlocked refresh rates directly inside the **Meta Horizon Client** settings menu, and analyze XRStreaming pipeline telemetry.

---

## Supported Headsets & Capabilities

| Headset | Stock Link Rates | Unlocked Range | Notes |
| :--- | :--- | :--- | :--- |
| **Meta Quest 1** (`monterey`) | 72 Hz | **72 – 104 Hz** | Includes Magisk XRS module (`quest1_module/q1_link_104hz.zip`) and tuned encoder/bitrate profiles for SD835 hardware decoder headroom |
| **Meta Quest 2 / Pro / 3S** | 72 – 120 Hz | **60 – 120+ Hz** | Direct registry override + Horizon Client UI exposure + ADB refresh rate sync |
| **Meta Quest 3** (`eureka`) | 72 – 120 Hz | **60 – 208 Hz** (Native)<br>**209 – 240 Hz** (Display-Scaled) | Automatically sets `debug.oculus.forceDisplayScaling=0` up to 208 Hz uncompressed and `1` above 208 Hz via ADB |

---

## Features

- **No Upper Refresh Cap in Runtime Override:** Configures `HKCU\Software\Oculus\RemoteHeadset\RefreshRate` and encoder parameters (`BitrateMbps`, `DBR`, `DBRMax`, `EncodeWidth`, `HEVC`, `NumSlices`, `AswDisabled`) directly read by `RemoteHeadset*.dll`.
- **Meta Horizon Client UI Unlock (`app.asar` V2 + Local Hook):**
  - Patches `output/main.html` and `output/main.js` inside `app.asar` with exact-length byte replacements (automatic `app.asar.bak` backup preserved).
  - Injects `%LOCALAPPDATA%\Oculus\meta_link_hz_hook.js` so unlocked refresh rates appear as selectable radio options inside *Graphics Preferences* and sync back to the registry when saved.
- **Universal ADB Controller:** Auto-detects the connected Quest model over ADB and applies headset-specific properties (`debug.oculus.refreshRate`, `debug.oculus.forceDisplayScaling`, `debug.oculus.allRefreshRates`, `settings put system/global peak/min_refresh_rate`).
- **XRStreaming Telemetry Analyzer:** Parses the latest `%LOCALAPPDATA%\Oculus\Service_*.txt` session log to measure PC NVENC encode time, USB/network transfer time, and headset decode latency (`p50`/`p75`/`p95`) against the target frame budget.
- **Zero External Dependencies:** Pure Python 3 standard library + lightweight local HTTP UI served in Microsoft Edge `--app` mode (with Chromium/browser and Tkinter `--tk-gui` fallbacks).

---

## Quick Start

### Desktop UI
Double-click **`launch_gui.bat`** (or run `python meta_link_hz_unlocker.py --gui`).

### CLI
```bat
:: Show PC registry, app.asar V2 status, OVRService state, and connected ADB headset
python meta_link_hz_unlocker.py --status

:: Analyze the latest OVRService session log for encoder/decoder/USB bottlenecks
python meta_link_hz_unlocker.py --diagnose

:: List all built-in headset presets
python meta_link_hz_unlocker.py --list-presets

:: Apply a preset (also patches app.asar UI and applies ADB props)
python meta_link_hz_unlocker.py --preset q1-104-locked --apply-adb
python meta_link_hz_unlocker.py --preset q3-208 --apply-adb
python meta_link_hz_unlocker.py --preset q3-240 --apply-adb

:: Apply a custom refresh rate and bitrate
python meta_link_hz_unlocker.py --hz 180 --bitrate 280 --encode-width 3200 --ui-rates 144,180,208 --patch-ui --apply-adb
```

---

## Files

| File | Description |
| :--- | :--- |
| `meta_link_hz_unlocker.py` | Core CLI, registry/ADB/ASAR V2 engine, telemetry analyzer, and local UI backend |
| `ui.html` | Desktop web UI served locally without external network dependencies |
| `launch_gui.bat` | Windowless launcher (`pythonw`) for the desktop UI |
| `meta_link_cli.bat` | CLI wrapper |
| `quest1_module/` | Quest 1 `xrs-hmdconfig.capnp.bin` Magisk module (`q1_link_104hz.zip`) and builder script |

---

## Restore / Uninstall

To remove all custom registry overrides, clean up the UI hook, and restore the original `app.asar` from `.bak`:
```bat
python meta_link_hz_unlocker.py --reset --revert-ui
```
*(Or click **Reset to Stock** in the desktop UI.)*

---

## Credits

Developed with the **Gemini (Gemini 4 Neon)** AI model under the supervision of **Michy234**.

## Disclaimer

This software is provided **"AS IS"**, without warranty of any kind, express or implied. Operating VR displays above manufacturer stock refresh rates, modifying client bundles (`app.asar`), or altering system/ADB properties is done strictly at your own risk. **All responsibility for any hardware damage, instability, account/software issues, or data loss rests solely with the end user.**
