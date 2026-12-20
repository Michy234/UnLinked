<p align="center">
  <img src="assets/icon.png" width="160" alt="UnLinked icon">
</p>

<h1 align="center">UnLinked</h1>

UnLinked is a standalone Windows tool for unlocking custom refresh rates on Meta Horizon Link for **Meta Quest 1**, **Meta Quest Pro**, and **Meta Quest 3**.

## Download

- Direct download: [UnLinked.exe (latest build)](https://github.com/Michy234/UnLinked/releases/latest/download/UnLinked.exe)
- Release page & SHA-256 checksum: [Latest Release](https://github.com/Michy234/UnLinked/releases/latest)

GitHub Actions automatically builds and tests the single standalone `UnLinked.exe` on every push to `main` and publishes versioned releases on `v*` tags.

## Main Features

- **In-app refresh-rate selector** inside Meta Horizon Link (`Devices -> Graphics Preferences`), including a `Custom Hz` option (60–240 Hz) on Quest 3.
- **Quest 3 `>120 Hz` PC hook** (`ovr_timing_hook.dll` embedded directly inside `UnLinked.exe`) with optional background auto-inject watcher across `OVRService` restarts.
- **Automatic resolution scaling on Quest 3** (`<=207 Hz` native `4128x2208`, `>207 Hz` scaled `3104x1664`).
- **Automatic ADB refresh-rate sync** across Quest 1, Quest Pro, and Quest 3 both when changing refresh rates and when starting a VR session at a non-standard refresh rate.
- **Automatic headset timing modules** (`q1_link_104hz` / `qpro_link_oc`) and safety checks for Quest 1 and Quest Pro over ADB.
- **One-click uninstall & Link repair** to restore stock Meta Horizon Link or recover from launch/bootloop issues.
- **Built-in diagnostics & redacted support log export** (`--diagnose` / `--export-log`).

## Supported Headsets

| Headset | Refresh Rates | Requirements |
| :--- | :--- | :--- |
| **Meta Quest 1** (`monterey`) | 72 / 90 / 104 Hz | Root/Magisk, 90/104 Hz retimed boot image + companion module ([Discord `#community-methods`](https://discord.gg/6JSH88u2Rd)), ADB over USB |
| **Meta Quest Pro** (`seacliff`) | 72 – 180 Hz | Root/Magisk, [CreoleVR/quest-pro-display-overclock](https://github.com/CreoleVR/quest-pro-display-overclock) (`qp_refresh120` / `qp_refresh165`), ADB over USB |
| **Meta Quest 3** (`eureka`) | 144 / 165 / 200 / 207 / 240 Hz + Custom | Admin rights for PC hook, ADB over USB (**no root / Magisk needed**) |

Quest 2 and Quest 3S are currently not supported.

## Quick Start

1. Download and run `UnLinked.exe` (no Python, no extra DLLs needed).
2. Choose your headset and click **Install Patch**.
3. Open **Meta Horizon Link -> Devices -> Graphics Preferences** and select your refresh rate.

On Quest 3, keep the auto-inject watcher running (or click **Inject Hook** after an `OVRService` restart) when using `>120 Hz`.

If Meta Horizon Link fails to launch or bootloops, see **[TROUBLESHOOTING.md](TROUBLESHOOTING.md)**.

## CLI Usage

```bat
UnLinked.exe --target quest3 --install   :: Install for quest1, questpro, or quest3
UnLinked.exe --inject                    :: Inject ovr_timing_hook.dll into OVRServer_x64.exe
UnLinked.exe --watch                     :: Auto-inject hook whenever OVRServer restarts
UnLinked.exe --set-hz 207                :: Set refresh rate and sync ADB props
UnLinked.exe --reset-hz                  :: Clear refresh-rate override and scaling props
UnLinked.exe --remove                    :: Uninstall patch and restore stock Link
UnLinked.exe --fix-launch                :: Recover Meta Horizon Link if it won't launch
UnLinked.exe --status                    :: Show patch, hook, service, and ADB status
UnLinked.exe --diagnose                  :: Analyze latest OVRService log
UnLinked.exe --export-log                :: Export a redacted support log
```

## Building from Source

Requires Rust (`x86_64-pc-windows-msvc` or `x86_64-pc-windows-gnullvm`):

```bat
cargo build --release --manifest-path hook/Cargo.toml
cargo build --release
```

The standalone executable is written to `target\release\UnLinked.exe`.

## Credits

Built with the Gemini (Gemini 4 Neon) AI model and supervised by Michy234, with bug fixes contributed in pull request #1 by `bobbyjhonnu-afk`, and Quest Pro 100-180 Hz display overclock support built around [CreoleVR/quest-pro-display-overclock](https://github.com/CreoleVR/quest-pro-display-overclock).

## License

Licensed under the [GNU General Public License v3.0](LICENSE) (`GPL-3.0-only`). This license applies to the original UnLinked source code and does not grant rights to third-party or proprietary vendor files.

## Disclaimer

This software is provided as-is, without warranty of any kind. Running headset displays above stock refresh rates, flashing custom boot images, modifying client bundles (`app.asar`), or changing ADB and system settings is done at your own risk. All responsibility for any hardware damage, instability, software issues, or data loss falls solely on the user.
