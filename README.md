<p align="center">
  <img src="assets/icon.png" width="140" alt="UnLinked icon">
</p>

<h1 align="center">UnLinked</h1>

UnLinked is a standalone Windows x64 tool (`UnLinked.exe`, zero external dependencies) for unlocking custom refresh rates on Meta Horizon Link for **Meta Quest 1**, **Meta Quest Pro**, and **Meta Quest 3**, with optional in-memory controller prediction (`LinkPred`) and Quest 3 stream tuning.

## Download

- Direct download: [UnLinked.exe (latest build)](https://github.com/Michy234/UnLinked/releases/latest/download/UnLinked.exe)
- Release page & SHA-256 checksum: [Latest Release](https://github.com/Michy234/UnLinked/releases/latest)

GitHub Actions automatically builds and tests `LinkPredHook.dll`, `ovr_timing_hook.dll`, and `UnLinked.exe` on every push to `main`.

---

## Screenshots

<table>
  <tr>
    <td align="center"><img src="docs/screenshots/headset-picker.png" width="380" alt="Headset Picker"><br><sub>Headset Picker</sub></td>
    <td align="center"><img src="docs/screenshots/quest3-minimal.png" width="240" alt="Quest 3 Minimal View"><br><sub>Quest 3 Minimal View</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="docs/screenshots/meta-link-advanced.png" width="380" alt="Meta Horizon Link Advanced Submenu"><br><sub>Inside Meta Horizon Link</sub></td>
    <td align="center"><img src="docs/screenshots/quest3-studio.png" width="380" alt="Quest 3 App UI"><br><sub>UnLinked App UI</sub></td>
  </tr>
</table>

---

## Supported Headsets

| Headset | Refresh Rates | Requirements |
| :--- | :--- | :--- |
| **Meta Quest 1** (`monterey`) | 72 / 90 / 104 Hz | Root/Magisk, 90/104 Hz retimed boot image + companion module ([Discord `#community-methods`](https://discord.gg/6JSH88u2Rd)), ADB over USB |
| **Meta Quest Pro** (`seacliff`) | 72 – 180 Hz | Root/Magisk, [CreoleVR/quest-pro-display-overclock](https://github.com/CreoleVR/quest-pro-display-overclock) (`qp_refresh120` / `qp_refresh165`), ADB over USB |
| **Meta Quest 3** (`eureka`) | 144 / 165 / 170 / 200 / 240 Hz + Custom | Admin rights for PC hook, ADB over USB (**no root / Magisk needed**) |

Quest 2 and Quest 3S are currently not supported.

---

## Recommended settings for Quest 3

| Hz | Resolution | Encode Width | Bitrate | Notes |
| :--- | :--- | :--- | :--- | :--- |
| **120 Hz** | `4128` – `4864` | `3664` – `4096` | `200 – 300 Mbps` | Sharpest image |
| **144 Hz** | `4128` (1.0x) | `3664` | `200 – 250 Mbps` | Crisp and smooth |
| **165 Hz** | `4128` (1.0x) | `3104` | `200 Mbps` | Best sweet spot |
| **170 Hz** | `3104` – `4128` | `3104` | `150 – 200 Mbps` | Upper limit before ghosting |
| **>170 Hz** | `3104` | `2784` – `3104` | `150 Mbps` | Experimental, may stutter/ghost |

Keep **ASW Off** and **H.264 (5 slices)** for best latency above 120 Hz.

---

## Quick Start

1. Download and run `UnLinked.exe` (no Python or extra DLLs needed).
2. Choose whether to control Quest 3 **Inside Meta Horizon Link** or **Inside UnLinked App**.
3. Pick your headset and click **Install Patch**.
4. On **Quest 3**, click **Enable High-Hz Mode**, pick your refresh rate (`144` or `165 Hz` recommended), and open **Advanced** for Encode Width, Bitrate, ASW, or Controller Prediction.
5. On **Quest 1 / Quest Pro**, install the headset timing module if prompted and pick your refresh rate in **Meta Horizon Link -> Devices -> Graphics Preferences**.

If Meta Horizon Link fails to launch or bootloops, click **Repair Link** or see **[TROUBLESHOOTING.md](TROUBLESHOOTING.md)**.

---

## CLI Usage

```bat
UnLinked.exe --gui                         :: Launch the native desktop window
UnLinked.exe --gui --ui-mode meta          :: Launch in Meta Horizon Link mode (meta | app | choose)
UnLinked.exe --gui --target quest3 --advanced :: Open Quest 3 Advanced submenu directly
UnLinked.exe --target quest3 --install     :: Install for quest1, questpro, or quest3
UnLinked.exe --inject                      :: Inject ovr_timing_hook.dll (auto-recovers zombie OVRServer)
UnLinked.exe --restart-link-service        :: Restart OVRService safely and keep High-Hz Mode active
UnLinked.exe --watch                       :: Elevated background watcher (OVRServer + LinkPred)
UnLinked.exe --stop-watch                  :: Stop the running background watcher
UnLinked.exe --set-hz 165                  :: Set RefreshRate (60-240) + sync Quest 3 ADB props
UnLinked.exe --reset-hz                    :: Clear RefreshRate override and reset scaling props
UnLinked.exe --set-render-res 4128         :: Set Quest 3 Rendering Resolution width (auto or 2048-5408)
UnLinked.exe --set-encode-width 3104       :: Set Quest 3 Encode Width (auto or 1600-4096) with 5-slice H.264
UnLinked.exe --set-bitrate 200             :: Set H.264 5-slice static bitrate (100-300 Mbps)
UnLinked.exe --set-asw off                 :: Toggle Async Spacewarp (on / off)
UnLinked.exe --pred-preset 90              :: Set controller prediction (off/native/default, 72, 90, 120, 144, custom)
UnLinked.exe --pred-offset 5.5             :: Set custom controller prediction offset in ms ([-25.0, 50.0])
UnLinked.exe --pred-calibrate              :: Save live OculusDash.exe lead time for the active Hz
UnLinked.exe --pred-status                 :: Show active prediction preset, offset, and live telemetry
UnLinked.exe --diagnose                    :: Analyze latest OVRService log for decoder/encoder bottlenecks
UnLinked.exe --fix-launch                  :: Recover Meta Horizon Link if it won't launch
UnLinked.exe --remove                      :: Uninstall patch and restore stock Link
UnLinked.exe --export-log                  :: Export a redacted support log
```

---

## Building from Source

Requires **Windows x64**, **Visual Studio 2022** (C++20 / CMake), and **Rust** (`x86_64-pc-windows-msvc`):

```powershell
# Optional explicit CMake + hook build (build.rs also builds both automatically if missing):
cmake -S linkpred -B linkpred/build -A x64
cmake --build linkpred/build --config Release
.\linkpred\build\Release\LinkPredTests.exe

cargo test --release --manifest-path hook/Cargo.toml
cargo build --release --manifest-path hook/Cargo.toml

cargo test --release
cargo build --release
```

The standalone executable is written to `target\release\UnLinked.exe`.

---

## Credits

Built with the Gemini (Gemini 4 Neon) AI model and supervised by Michy234, with bug fixes contributed in pull request #1 by `bobbyjhonnu-afk`, Quest Pro 100–180 Hz display overclock support built around [CreoleVR/quest-pro-display-overclock](https://github.com/CreoleVR/quest-pro-display-overclock), and MinHook (`v1.3.4`) by TsudaKageyu for safe x64 runtime detouring in `LinkPredHook.dll`.

## License

Licensed under the [GNU General Public License v3.0](LICENSE) (`GPL-3.0-only`). This license applies to the original UnLinked source code and does not grant rights to third-party or proprietary vendor files.

## Disclaimer

This software is provided as-is, without warranty of any kind. Running headset displays above stock refresh rates, injecting in-memory hooks, flashing custom boot images, modifying client bundles (`app.asar`), or changing ADB and system settings is done at your own risk. All responsibility for any hardware damage, instability, software issues, or data loss falls solely on the user.

---

*Note: The LinkPred controller prediction integration, Quest 3 V2 USB Link fixes, stream/decoder tuning controls, and dark Studio UI update were built with **Gemini 4 Neon** and **Gemini Helium**.*
