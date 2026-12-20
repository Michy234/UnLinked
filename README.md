<p align="center">
  <img src="assets/icon.png" width="160" alt="UnLinked icon">
</p>

<h1 align="center">UnLinked</h1>

UnLinked v4.0 is a universal one-click Windows refresh-rate unlocker for Meta Horizon Link on **Meta Quest 1** (`monterey`), **Meta Quest Pro** (`seacliff`), and **Meta Quest 3** (`eureka`). At startup, choose which headset you want to unlock—each card clearly lists what is **required** vs **optional**—then click **Install Patch** once and pick your refresh rate directly inside Meta Horizon Link under Devices -> Graphics Preferences. When installed, the same button switches to **Uninstall Patch** to restore everything back to stock.

## Download

- Direct download: [UnLinked.exe (latest build)](https://github.com/Michy234/UnLinked/releases/latest/download/UnLinked.exe)
- Release page and SHA-256 checksum: [Latest Release](https://github.com/Michy234/UnLinked/releases/latest)

GitHub Actions automatically tests and rebuilds the standalone `UnLinked.exe` on every push to `main`.

## Supported headsets (Required vs Optional)

| Headset | Required | Optional |
| :--- | :--- | :--- |
| **Meta Quest 1** (`monterey`, 90 / 104 Hz) | Root/Magisk + 90/104 Hz retimed boot image & companion module (`vd90hz` / `q1_104hz`); USB Debugging (ADB) to verify boot image, install `q1_link_104hz`, and reboot. Get the 90/104 Hz patches on Discord in `#community-methods`: https://discord.gg/6JSH88u2Rd | Meta Horizon Link UI patch (`app.asar`) to pick 72/90/104 Hz inside Link. |
| **Meta Quest Pro** (`seacliff`, 100 – 180 Hz) | Root/Magisk + [CreoleVR/quest-pro-display-overclock](https://github.com/CreoleVR/quest-pro-display-overclock) (`qp_refresh120` or `qp_refresh165`); USB Debugging (ADB) to generate & install `qpro_link_oc` and reboot. | Meta Horizon Link UI patch (`app.asar`) to pick 72–180 Hz inside Link. |
| **Meta Quest 3** (`eureka`, 144 – 240 Hz + Custom) | PC memory hook (`ovr_timing_hook.dll`, embedded inside `UnLinked.exe`, injected with Admin UAC) for `>120 Hz`; USB Debugging (ADB) to push `debug.oculus.allRefreshRates=1`, `debug.oculus.refreshRate`, and `debug.oculus.forceDisplayScaling` (`0` for `<=207 Hz` native `4128x2208`, `1` for `>207 Hz` scaled `3104x1664`). **No root, no Magisk, no custom boot image needed.** | Meta Horizon Link UI patch (`144 / 165 / 200 / 207 / 240 Hz` + flat native-styled inline `Custom Hz` row); auto-inject watcher (`--watch`) to re-inject `ovr_timing_hook.dll` whenever `OVRServer_x64.exe` restarts. |

Quest 2 (`hollywood`) and Quest 3S (`panther`) are currently unsupported.

## How it works

1. Run `UnLinked.exe` (single standalone binary with `ovr_timing_hook.dll` embedded inside — no extra DLLs required).
2. On startup, pick **Meta Quest 1**, **Meta Quest Pro**, or **Meta Quest 3** (if your headset is plugged in over USB/ADB, its card is highlighted as **Detected**).
3. Click **Install Patch**.
   - **Quest 1 / Quest Pro:** patches `app.asar` (saving `app.asar.bak`), writes the UI hook in `%LOCALAPPDATA%\Oculus`, restarts `OVRService`, installs the matching `xrs-hmdconfig.capnp.bin` Magisk timing module when connected over ADB, enables `debug.oculus.allRefreshRates=1`, and automatically reboots the headset.
   - **Quest 3:** patches `app.asar` (saving `app.asar.bak`), writes the universal UI hook with `144/165/200/207/240 Hz` presets plus the inline `Custom Hz` row, extracts and injects `ovr_timing_hook.dll` into `OVRServer_x64.exe` (via UAC), and syncs `debug.oculus.*` props (including automatic `forceDisplayScaling=1` above `207 Hz`) when connected over ADB.
4. Use **Inject Hook** or **Start Watcher** on the Quest 3 panel if `OVRService` restarts later.
5. Click **Uninstall Patch** anytime to clear registry overrides, remove the UI hook and `ovr_timing_hook.dll`, restore `app.asar.bak`, restart `OVRService`, and clean up headset props/modules if plugged in.

If Meta Horizon Link hangs or fails to open after a refresh rate change, click **Link won't launch? Repair** in the bottom-right corner (or run `--fix-launch`) to clear `HKCU\Software\Oculus\RemoteHeadset\RefreshRate`, close any hung client process, and restart `OVRService`.

## Troubleshooting

If Meta Horizon Link bootloops, restarts every few seconds, or fails to launch after changing the refresh rate:

1. **Reset the active refresh rate first.** Click **Link won't launch? Repair** in the bottom-right corner of UnLinked (or run `UnLinked.exe --fix-launch`). Reinstalling Meta Horizon Link does not clear `HKCU\Software\Oculus\RemoteHeadset\RefreshRate`, which is why the bootloop persists until Repair clears it.
2. **Automatic Rendering Resolution (`0`) crash.** Meta's `RemoteHeadset_v55.dll` (Quest 1) and `RemoteHeadset.dll` (Quest Pro) crash `OVRServer` with an out-of-bounds read when Rendering Resolution is left on Automatic (`0`) alongside a custom refresh rate (`>72 Hz`). Make sure you are on the latest UnLinked patch (it automatically converts Automatic resolution to the recommended fixed width when saving a custom refresh rate) or turn Automatic resolution off inside Meta Horizon Link -> Devices -> Graphics Preferences.
3. **Headset timing module missing or inactive (most common cause).** Even with a 90/104 Hz retimed boot image or Quest Pro overclock, the headset's stock `xrs-hmdconfig.capnp.bin` only advertises stock refresh rates. Selecting anything higher causes `OVRServer` to crash (`-6100 No timing info`).
   - Connect your headset over USB with USB Debugging enabled, click **Refresh**, and click **Install Timing Module**.
   - If automatic installation fails (for example, `adb root` and `su` are both unavailable), open Magisk on the headset -> **Modules** -> **Install from storage**, select `/sdcard/Download/q1_link_104hz.zip` (Quest 1) or `/sdcard/Download/qpro_link_oc.zip` (Quest Pro), and reboot the headset.
4. **Module pending reboot or disabled in Magisk.** Magisk modules only activate after a full headset reboot. Also check that `q1_link_104hz` or `qpro_link_oc` is enabled (not disabled) in Magisk, then reconnect USB and confirm UnLinked reports **Timing module active** before selecting a higher refresh rate.
5. **ADB disconnected or root unavailable.** UnLinked can patch the PC client without ADB, but it cannot verify the headset boot image or install the Magisk module unless the headset is connected and authorized over USB with `adb root` or Magisk shell `su` access. Always verify the headset status after connecting USB.
6. **Stock boot image or missing display overclock.** Quest 1 requires a 90/104 Hz retimed boot image (available on Discord in `#community-methods`: https://discord.gg/6JSH88u2Rd). Quest Pro requires `qp_refresh120` or `qp_refresh165` from [CreoleVR/quest-pro-display-overclock](https://github.com/CreoleVR/quest-pro-display-overclock).
7. **Quest 3 >120 Hz hang or unsupported headset plugged in with custom Hz active.** On Quest 3, `ovr_timing_hook.dll` must be loaded inside `OVRServer_x64.exe` (and `debug.oculus.forceDisplayScaling=1` is required above `207 Hz`). Connecting a Quest 2 or Quest 3S (or Quest 3 without the PC hook loaded) while `RefreshRate` is set above `120 Hz` crashes `OVRServer` (`-6100 No timing info`). Run **Link won't launch? Repair** before using stock rates or an unsupported headset.
8. **Share a support log if the issue persists.** Open **Diagnostics & Log** -> click **Save Support Log** (or run `UnLinked.exe --export-log`) to save a redacted report, then share it on Discord in `#community-methods`: https://discord.gg/6JSH88u2Rd.

## CLI usage

```bat
:: Install patch for a specific headset mode (quest1, questpro, or quest3)
UnLinked.exe --target quest3 --install

:: Inject ovr_timing_hook.dll into OVRServer_x64.exe (Quest 3 >120 Hz)
UnLinked.exe --inject

:: Keep auto-injecting ovr_timing_hook.dll across OVRServer restarts
UnLinked.exe --watch

:: Set RefreshRate and sync Quest 3 ADB props (auto forceDisplayScaling=1 above 207 Hz)
UnLinked.exe --set-hz 207

:: Clear RefreshRate override and reset Quest 3 scaling props
UnLinked.exe --reset-hz

:: Remove patch and restore stock Meta Horizon Link (works offline)
UnLinked.exe --remove

:: Fix Meta Horizon Link failing to launch
UnLinked.exe --fix-launch

:: Inspect patch, OVRService, app.asar, and headset status
UnLinked.exe --status

:: Analyze the latest OVRService log
UnLinked.exe --diagnose

:: Export a redacted support log for troubleshooting
UnLinked.exe --export-log
```

## Building from source

Install Rust (`x86_64-pc-windows-gnullvm` with `llvm-mingw`, or `x86_64-pc-windows-msvc`) and run:

```bat
cargo build --release
```

The standalone native executable is written to `target\release\UnLinked.exe`.

## Included files

- `UnLinked.exe` - prebuilt standalone Windows executable with native `egui` desktop UI and embedded `ovr_timing_hook.dll`
- `Cargo.toml`, `build.rs`, `src/` - Rust source code (patcher, Win32 API helpers, ADB checks, Cap'n Proto timing patcher, hook injector, and native UI)
- `hook/` - `ovr_timing_hook.dll` crate (in-memory `OVRServer_x64.exe` timing & wire-handshake hook for Quest 3 144–240 Hz)
- `assets/icon.png` / `assets/icon.ico` - UnLinked application icons
- `quest1_module/` - Quest 1 `q1_link_104hz.zip` Magisk timing module and `xrs-hmdconfig.capnp.bin.orig` reference

## Credits

Built with the Gemini (Gemini 4 Neon) AI model and supervised by Michy234, with bug fixes contributed in pull request #1 by `bobbyjhonnu-afk`, and Quest Pro 100-180 Hz display overclock support built around [CreoleVR/quest-pro-display-overclock](https://github.com/CreoleVR/quest-pro-display-overclock).

## Disclaimer

This software is provided as-is, without warranty of any kind. Running headset displays above stock refresh rates, flashing custom boot images, modifying client bundles (`app.asar`), or changing ADB and system settings is done at your own risk. All responsibility for any hardware damage, instability, software issues, or data loss falls solely on the user.
