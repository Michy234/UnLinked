<p align="center">
  <img src="assets/icon.png" width="160" alt="UnLinked icon">
</p>

<h1 align="center">UnLinked</h1>

UnLinked is a standalone Windows utility for Meta Horizon Link targeting Meta Quest 1 (`monterey`) and Meta Quest Pro (`seacliff`). It manages `HKCU\Software\Oculus\RemoteHeadset` overrides, patches the Meta Horizon Client UI so unlocked refresh rates appear in Graphics Preferences, checks headset configuration over ADB, includes a one-click startup crash fix for Meta Horizon Link, and analyzes OVRService logs for encoder/decoder latency bottlenecks.

## Supported headsets

| Headset | Requirements | What UnLinked configures |
| :--- | :--- | :--- |
| Meta Quest 1 (`monterey`) | 90 Hz / 104 Hz retimed boot image + root/Magisk | Verifies the retimed boot image via ADB, installs the bundled `quest1_module/q1_link_104hz.zip` (`xrs-hmdconfig.capnp.bin`) timing module, pushes Quest 1 refresh properties, and applies low-latency link settings up to 104 Hz |
| Meta Quest Pro (`seacliff`) | USB debugging (ADB); root + [CreoleVR/quest-pro-display-overclock](https://github.com/CreoleVR/quest-pro-display-overclock) for 100 to 180 Hz | Applies PC Link bitrate, encode width, codec, ASW, and ADB refresh rate settings (72 / 90 Hz stock), detects `qp_refresh120` (100/110/120 Hz) and `qp_refresh165` (100 to 180 Hz), and generates the `qpro_link_oc` (`xrs-hmdconfig.capnp.bin`) Magisk timing module so Horizon Link accepts 100 to 180 Hz |

Stock Quest 1 boot images cannot drive the display past 72 Hz, so UnLinked checks the connected Quest 1 panel timing over ADB and warns you if a retimed 90/104 Hz boot image is not installed yet.

Quest 2, Quest 3, and Quest 3S are not supported because official Meta Horizon Link rejects custom timing tables on locked stock firmware.

## What it does

- Compiled native `UnLinked.exe` binary with zero runtime dependencies (written in Rust using an embedded native desktop GUI and embedded Quest 1 timing module).
- Requires an active ADB connection to your Quest 1 or Quest Pro before applying settings so the headset model, boot timing state, and ADB properties stay synchronized with PC Link.
- Writes `HKCU\Software\Oculus\RemoteHeadset` (`RefreshRate`, `BitrateMbps`, `DBR`, `EncodeWidth`, `HEVC`, `NumSlices`) and `HKLM\Software\Oculus\AswDisabled`.
- Patches `output/main.html` and `output/main.js` inside `app.asar` (creating an automatic `app.asar.bak` backup) and installs `%LOCALAPPDATA%\Oculus\meta_link_hz_hook.js` so unlocked refresh rates appear in Meta Horizon Client Graphics Preferences.
- Includes a one-click "Fix: Meta Horizon Link won't launch" recovery action (`--fix-launch`) that deletes `RefreshRate` from the registry, clears the hook active rate, terminates any hung client process, and restarts `OVRService`.
- Reads `%LOCALAPPDATA%\Oculus\Service_*.txt` logs to detect `No timing info` (`-6100`) startup aborts and inspect NVENC encode, transfer, and headset hardware decode latency against the frame budget.

## Quick start

### Desktop UI

Download or build `UnLinked.exe` and double-click it to open the native desktop window.

### CLI examples

```bat
:: Inspect registry overrides, app.asar patch state, OVRService, and ADB device
UnLinked.exe --status

:: Analyze OVRService logs for bottlenecks or timing aborts
UnLinked.exe --diagnose

:: Fix Meta Horizon Link failing to launch after a refresh rate change
UnLinked.exe --fix-launch

:: Install the bundled Quest 1 90/104 Hz timing module over ADB
UnLinked.exe --install-q1-module

:: Generate and install the Quest Pro 100-180 Hz Link timing module over ADB (rooted)
UnLinked.exe --install-qpro-module

:: List built-in presets
UnLinked.exe --list-presets

:: Quest 1 (requires retimed boot image + q1_link_104hz module installed and rebooted)
UnLinked.exe --preset q1-104-locked

:: Quest Pro 90 Hz stock USB Link, or 120 / 180 Hz with CreoleVR overclock + qpro_link_oc
UnLinked.exe --preset qpro-90-locked
UnLinked.exe --preset qpro-120-locked
UnLinked.exe --preset qpro-180-locked

:: Restore stock registry settings, clean up the hook, and restore app.asar.bak
UnLinked.exe --reset --revert-ui
```

## Building from source

Install Rust (`x86_64-pc-windows-gnu` or `x86_64-pc-windows-msvc`) and run:

```bat
cargo build --release
```

The standalone executable is written to `target\release\UnLinked.exe`.

## Included files

- `UnLinked.exe` - prebuilt standalone Windows executable
- `Cargo.toml`, `build.rs`, `src/` - Rust source code, native `egui` desktop UI (`src/gui.rs`), Win32 API bindings, ASAR V2 patcher, and ADB checks
- `assets/icon.png` / `assets/icon.ico` - UnLinked application icons
- `quest1_module/` - Quest 1 `q1_link_104hz.zip` Magisk timing module and original `xrs-hmdconfig.capnp.bin.orig` reference

## Credits

Built with the Gemini (Gemini 4 Neon) AI model and supervised by Michy234, with bug fixes contributed in pull request #1 by `bobbyjhonnu-afk`, and Quest Pro 100-180 Hz display overclock support built around [CreoleVR/quest-pro-display-overclock](https://github.com/CreoleVR/quest-pro-display-overclock).

## Disclaimer

This software is provided as-is, without warranty of any kind. Running headset displays above stock refresh rates, flashing custom boot images, modifying client bundles (`app.asar`), or changing ADB and system settings is done at your own risk. All responsibility for any hardware damage, instability, software issues, or data loss falls solely on the user.
