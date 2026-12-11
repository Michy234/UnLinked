<p align="center">
  <img src="assets/icon.png" width="160" alt="UnLinked icon">
</p>

<h1 align="center">UnLinked</h1>

UnLinked is a lightweight Windows utility to unlock custom refresh rates (60 to 240 Hz) on Meta Horizon Link across Quest 1, Quest 2, Quest Pro, Quest 3, and Quest 3S. It also patches the Meta Horizon Client UI so unlocked refresh rates appear in Graphics Preferences, and includes a log analyzer to check XRStreaming encode, USB transfer, and headset decode latency.

## Supported headsets

| Headset | Stock Link rates | Unlocked range | Notes |
| :--- | :--- | :--- | :--- |
| Meta Quest 1 (`monterey`) | 72 Hz | 72 to 104 Hz | Includes the Magisk XRS config module (`quest1_module/q1_link_104hz.zip`) and tuned encoder/bitrate presets for SD835 decode headroom |
| Meta Quest 2 / Pro / 3S | 72 to 120 Hz | 60 to 120+ Hz | Registry override, Horizon Client UI unlock, and ADB sync |
| Meta Quest 3 (`eureka`) | 72 to 120 Hz | 60 to 208 Hz (native), 209 to 240 Hz (display-scaled) | Sets `debug.oculus.forceDisplayScaling=0` up to 208 Hz uncompressed and `1` above 208 Hz over ADB |

## What it does

- Writes `HKCU\Software\Oculus\RemoteHeadset\RefreshRate` along with optional fixed bitrate (`BitrateMbps`), `DBR`, `EncodeWidth`, `HEVC`, `NumSlices`, and `AswDisabled`, bypassing the 72/90/120 Hz limits in `RemoteHeadset*.dll`.
- Patches `output/main.html` and `output/main.js` inside `app.asar` (making an automatic `app.asar.bak` backup) and loads `%LOCALAPPDATA%\Oculus\meta_link_hz_hook.js` so unlocked refresh rates show up in Meta Horizon Client's Graphics Preferences and save back to the registry.
- Pushes per-headset refresh properties over ADB (`debug.oculus.refreshRate`, `debug.oculus.forceDisplayScaling`, `debug.oculus.allRefreshRates`, and system/global refresh rate settings).
- Parses the latest `%LOCALAPPDATA%\Oculus\Service_*.txt` telemetry events to show whether PC encode or headset decode is exceeding the frame budget at high refresh rates.

No third-party Python packages are required. The desktop UI runs through a local HTTP server opened in Microsoft Edge app mode (with Chrome, default browser, and `--tk-gui` fallbacks).

## Quick start

### Desktop UI

Double-click `launch_gui.bat` or run:

```bat
python meta_link_hz_unlocker.py --gui
```

### CLI examples

```bat
:: Inspect current registry overrides, app.asar patch state, OVRService, and ADB device
python meta_link_hz_unlocker.py --status

:: Analyze the latest OVRService session log
python meta_link_hz_unlocker.py --diagnose

:: List built-in presets
python meta_link_hz_unlocker.py --list-presets

:: Apply a preset with UI patching and ADB sync
python meta_link_hz_unlocker.py --preset q1-104-locked --apply-adb
python meta_link_hz_unlocker.py --preset q3-208 --apply-adb
python meta_link_hz_unlocker.py --preset q3-240 --apply-adb

:: Custom refresh rate, bitrate, and encode width
python meta_link_hz_unlocker.py --hz 180 --bitrate 280 --encode-width 3200 --ui-rates 144,180,208 --patch-ui --apply-adb
```

## Included files

- `meta_link_hz_unlocker.py` - main CLI, registry/ADB/ASAR V2 patcher, telemetry parser, and local UI server
- `ui.html` - local desktop web interface
- `launch_gui.bat` - windowless launcher (`pythonw`)
- `meta_link_cli.bat` - CLI helper wrapper
- `assets/icon.png` / `assets/icon.ico` - UnLinked application icons
- `quest1_module/` - Quest 1 `xrs-hmdconfig.capnp.bin` Magisk module (`q1_link_104hz.zip`) and builder script

## Restoring stock settings

To remove all custom registry overrides, clean up the local hook, and restore `app.asar` from `app.asar.bak`:

```bat
python meta_link_hz_unlocker.py --reset --revert-ui
```

You can also click Reset to Stock in the desktop UI.

## Credits

Built with the Gemini (Gemini 4 Neon) AI model and supervised by Michy234.

## Disclaimer

This software is provided as-is, without warranty of any kind. Running headset displays above stock refresh rates, modifying client bundles (`app.asar`), or changing ADB and system settings is done at your own risk. All responsibility for any hardware damage, instability, software issues, or data loss falls solely on the user.
