<p align="center">
  <img src="assets/icon.png" width="160" alt="UnLinked icon">
</p>

<h1 align="center">UnLinked</h1>

UnLinked is a lightweight Windows utility for Meta Horizon Link across Quest 1, Quest 2, Quest Pro, Quest 3, and Quest 3S. It unlocks custom refresh rates where supported by the headset's timing table, patches the Meta Horizon Client UI so custom rates appear in Graphics Preferences, pushes headset ADB refresh settings (including Quest 3 extended rates up to 207 Hz native / 240 Hz display-scaled), and analyzes OVRService logs for encoder/decoder latency bottlenecks.

## Supported headsets

| Headset | Meta Horizon Link limit | ADB display ceiling | Notes |
| :--- | :--- | :--- | :--- |
| Meta Quest 1 (`monterey`, rooted) | Up to 104 Hz (with included Magisk module) | 104 Hz | Includes `quest1_module/q1_link_104hz.zip` (`xrs-hmdconfig.capnp.bin`) and low-jitter encoder/bitrate profiles for the SD835 decoder |
| Meta Quest 2 / Pro / 3S (stock) | 120 Hz | 120 Hz | Direct bitrate, encode width, ASW tuning, and Horizon Client UI support |
| Meta Quest 3 (`eureka`, stock) | 120 Hz | 207 Hz (4128x2208 native), 240 Hz (3104x1664 display-scaled) | Stock Quest 3 firmware rejects >120 Hz on official Meta Horizon Link (`xrs-hmdconfig.capnp.bin` is read-only), so UnLinked pushes 144/207/240 Hz via ADB for standalone apps / ALVR while capping PC Link at 120 Hz to prevent OVRServer crashes |

## What it does

- Writes `HKCU\Software\Oculus\RemoteHeadset\RefreshRate` along with fixed bitrate (`BitrateMbps`), `DBR`, `EncodeWidth`, `HEVC`, `NumSlices`, and `AswDisabled`.
- Patches `output/main.html` and `output/main.js` inside `app.asar` (making an automatic `app.asar.bak` backup) and loads `%LOCALAPPDATA%\Oculus\meta_link_hz_hook.js` so unlocked refresh rates appear in Meta Horizon Client's Graphics Preferences and save back to the registry.
- Pushes per-headset refresh properties over ADB (`debug.oculus.refreshRate`, `debug.oculus.forceDisplayScaling`, `debug.oculus.allRefreshRates`, and system refresh rate settings).
- Parses `%LOCALAPPDATA%\Oculus\Service_*.txt` logs to detect `No timing info` startup aborts (`-6100`) and check NVENC encode, USB transfer, and headset hardware decode latency against the target frame budget.

No third-party Python packages are required. The desktop UI runs through a local HTTP server opened in Microsoft Edge app mode (with Chrome, default browser, and `--tk-gui` fallbacks).

## Quick start

### Desktop UI

Double-click `launch_gui.bat` or run:

```bat
python meta_link_hz_unlocker.py --gui
```

### CLI examples

```bat
:: Inspect registry overrides, app.asar patch state, OVRService, and ADB device
python meta_link_hz_unlocker.py --status

:: Analyze OVRService logs for bottlenecks or timing aborts
python meta_link_hz_unlocker.py --diagnose

:: List built-in presets
python meta_link_hz_unlocker.py --list-presets

:: Quest 1 (rooted with 90/104 Hz kernel + q1_link_104hz module)
python meta_link_hz_unlocker.py --preset q1-104-locked --apply-adb

:: Stock Quest 3 (keeps Link safe at 120 Hz; pushes 207 Hz native or 240 Hz scaled via ADB)
python meta_link_hz_unlocker.py --preset q3-120 --apply-adb
python meta_link_hz_unlocker.py --preset q3-207 --apply-adb
python meta_link_hz_unlocker.py --preset q3-240 --apply-adb

:: ADB-only headset rate boost without touching PC Link settings
python meta_link_hz_unlocker.py --hz 207 --adb-only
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
