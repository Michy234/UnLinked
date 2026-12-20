<p align="center">
  <img src="assets/icon.png" width="160" alt="UnLinked icon">
</p>

<h1 align="center">UnLinked</h1>

UnLinked is a one-click Windows patcher for Meta Horizon Link on Meta Quest 1 (`monterey`) and Meta Quest Pro (`seacliff`). Click **Install Patch** once, then pick your refresh rate directly inside Meta Horizon Link under Devices -> Graphics Preferences. When installed, the same button switches to **Uninstall Patch** to restore everything back to stock.

## Download

- Direct download: [UnLinked.exe (latest build)](https://github.com/Michy234/UnLinked/releases/latest/download/UnLinked.exe)
- Release page and SHA-256 checksum: [Latest Release](https://github.com/Michy234/UnLinked/releases/latest)

GitHub Actions automatically tests and rebuilds the standalone `UnLinked.exe` on every push to `main`.

## Supported headsets

| Headset | Requirements | Notes |
| :--- | :--- | :--- |
| Meta Quest 1 (`monterey`) | Root/Magisk + 90 Hz / 104 Hz retimed boot image + companion module (`vd90hz` or `q1_104hz`) | Both the retimed boot image and its companion Magisk module (which patches `libxrspdhelper.so`, composer HAL, and `VrDriver`) are required. UnLinked caps the selector to 72/90 Hz when `max_fps=90` and 72/90/104 Hz above that, and adds the `q1_link_104hz` timing module. Get the 90/104 Hz patches on Discord in `#community-methods`: https://discord.gg/6JSH88u2Rd |
| Meta Quest Pro (`seacliff`) | Root/Magisk + [CreoleVR/quest-pro-display-overclock](https://github.com/CreoleVR/quest-pro-display-overclock) | Supports `qp_refresh120` (100/110/120 Hz) and `qp_refresh165` (100/110/120/144/165/180 Hz). UnLinked generates and installs the `qpro_link_oc` timing module automatically |

Quest 2, Quest 3, and Quest 3S are not supported because official Meta Horizon Link rejects custom timing tables on locked stock firmware.

## How it works

1. Run `UnLinked.exe` (ADB is optional). If you also connect your Quest 1 or Quest Pro over USB with USB Debugging enabled, UnLinked checks its boot/overclock state first (and redirects stock Quest 1 headsets to `#community-methods` on Discord: https://discord.gg/6JSH88u2Rd).
2. Click **Install Patch**. UnLinked patches `app.asar` (saving an automatic `app.asar.bak`), installs the local UI hook in `%LOCALAPPDATA%\Oculus`, restarts `OVRService`, and when a supported headset is connected over ADB it also installs the matching `xrs-hmdconfig.capnp.bin` Magisk timing module if needed and enables `debug.oculus.allRefreshRates`.
3. When a Magisk timing module is installed or removed over ADB, UnLinked automatically reboots the headset at the end so the updated timings activate immediately. Wait for the headset to finish booting, then switch refresh rates directly inside **Meta Horizon Link -> Devices -> Graphics Preferences** (UnLinked does not need to stay open).
4. Click **Uninstall Patch** anytime to clear registry overrides, remove the UI hook, restore `app.asar.bak`, restart `OVRService`, and remove the headset timing module if plugged in.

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
7. **Unsupported headset plugged in with custom Hz active.** Connecting a Quest 2, Quest 3, or Quest 3S while `RefreshRate` is set to a custom value crashes `OVRServer` (`-6100 No timing info`). Run **Link won't launch? Repair** before using an unsupported headset.
8. **Share a support log if the issue persists.** Open **Diagnostics & Log** -> click **Save Support Log** (or run `UnLinked.exe --export-log`) to save a redacted report, then share it on Discord in `#community-methods`: https://discord.gg/6JSH88u2Rd.

## CLI usage

```bat
:: Install patch (ADB is optional; checks headset and installs timing module if connected)
UnLinked.exe --install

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

- `UnLinked.exe` - prebuilt standalone Windows executable with native `egui` desktop UI
- `Cargo.toml`, `build.rs`, `src/` - Rust source code (patcher, Win32 API helpers, ADB checks, Cap'n Proto timing patcher, and native UI)
- `assets/icon.png` / `assets/icon.ico` - UnLinked application icons
- `quest1_module/` - Quest 1 `q1_link_104hz.zip` Magisk timing module and `xrs-hmdconfig.capnp.bin.orig` reference

## Credits

Built with the Gemini (Gemini 4 Neon) AI model and supervised by Michy234, with bug fixes contributed in pull request #1 by `bobbyjhonnu-afk`, and Quest Pro 100-180 Hz display overclock support built around [CreoleVR/quest-pro-display-overclock](https://github.com/CreoleVR/quest-pro-display-overclock).

## Disclaimer

This software is provided as-is, without warranty of any kind. Running headset displays above stock refresh rates, flashing custom boot images, modifying client bundles (`app.asar`), or changing ADB and system settings is done at your own risk. All responsibility for any hardware damage, instability, software issues, or data loss falls solely on the user.
