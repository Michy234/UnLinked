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
| Meta Quest 1 (`monterey`) | Root/Magisk + 90 Hz / 104 Hz retimed boot image | UnLinked checks the panel timing over ADB and warns you if stock 72 Hz boot is installed. You can get the 90/104 Hz patch on Discord in `#community-methods`: https://discord.gg/6JSH88u2Rd |
| Meta Quest Pro (`seacliff`) | Root/Magisk + [CreoleVR/quest-pro-display-overclock](https://github.com/CreoleVR/quest-pro-display-overclock) | Supports `qp_refresh120` (100/110/120 Hz) and `qp_refresh165` (100/110/120/144/165/180 Hz). UnLinked generates and installs the `qpro_link_oc` timing module automatically |

Quest 2, Quest 3, and Quest 3S are not supported because official Meta Horizon Link rejects custom timing tables on locked stock firmware.

## How it works

1. Run `UnLinked.exe` (ADB is optional). If you also connect your Quest 1 or Quest Pro over USB with USB Debugging enabled, UnLinked checks its boot/overclock state first (and redirects stock Quest 1 headsets to `#community-methods` on Discord: https://discord.gg/6JSH88u2Rd).
2. Click **Install Patch**. UnLinked patches `app.asar` (saving an automatic `app.asar.bak`), installs the local UI hook in `%LOCALAPPDATA%\Oculus`, restarts `OVRService`, and when a supported headset is connected over ADB it also installs the matching `xrs-hmdconfig.capnp.bin` Magisk timing module if needed and enables `debug.oculus.allRefreshRates`.
3. Reboot your headset if a timing module was just installed. From then on, switch refresh rates directly inside **Meta Horizon Link -> Devices -> Graphics Preferences** (UnLinked does not need to stay open).
4. Click **Uninstall Patch** anytime to clear registry overrides, remove the UI hook, restore `app.asar.bak`, restart `OVRService`, and remove the headset timing module if plugged in.

If Meta Horizon Link hangs or fails to open after a refresh rate change, click **Link won't launch? Repair** in the bottom-right corner (or run `--fix-launch`) to clear `HKCU\Software\Oculus\RemoteHeadset\RefreshRate`, close any hung client process, and restart `OVRService`.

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
