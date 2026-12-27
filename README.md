<p align="center">
  <img src="assets/icon.png" width="132" alt="UnLinked icon">
</p>

<h1 align="center">UnLinked</h1>

<p align="center">
  Unlock custom refresh rates, in-Link tuning, and optional controller prediction (<code>LinkPred</code>) on Meta Horizon Link for Quest 1, Quest Pro, and Quest 3.
</p>

<p align="center">
  <a href="https://github.com/Michy234/UnLinked/releases/latest/download/UnLinked.exe"><strong>Download UnLinked.exe</strong></a> ·
  <a href="https://github.com/Michy234/UnLinked/releases/latest">Latest Release</a> ·
  <a href="TROUBLESHOOTING.md">Troubleshooting</a> ·
  <a href="https://ko-fi.com/michy234"><img src="https://img.shields.io/badge/Support%20on-Ko--fi-FF5E5B?style=for-the-badge&amp;logo=ko-fi&amp;logoColor=white" height="22" align="absmiddle" alt="Support on Ko-fi"></a>
</p>

---

## Screenshots

<table>
  <tr>
    <td align="center"><img src="docs/screenshots/home.png" width="440" alt="Home"><br><sub>Home</sub></td>
    <td align="center"><img src="docs/screenshots/quest3-ready.png" width="440" alt="Quest 3 Setup & Watcher"><br><sub>Quest 3 Setup &amp; Watcher</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="docs/screenshots/meta-link-advanced.png" width="440" alt="Inside Meta Horizon Link"><br><sub>Inside Meta Horizon Link</sub></td>
    <td align="center"><img src="docs/screenshots/in-app-controls.png" width="440" alt="Optional In-App Controls"><br><sub>Optional In-App Controls</sub></td>
  </tr>
</table>

---

## Supported Headsets

| Headset | Refresh Rates | What you need |
| :--- | :--- | :--- |
| **Meta Quest 1** (`monterey`) | 72 / 90 / 104 Hz | Root (Magisk), matching 90 Hz or 104 Hz boot image ([Discord `#community-methods`](https://discord.gg/6JSH88u2Rd)), USB |
| **Meta Quest Pro** (`seacliff`) | 72 – 180 Hz | Root (Magisk), [CreoleVR display overclock](https://github.com/CreoleVR/quest-pro-display-overclock) (`qp_refresh120` / `qp_refresh165`), USB |
| **Meta Quest 3** (`eureka`) | 144 / 165 / 200 / 207 / 240 Hz + Custom | Admin rights for the PC hook, USB (**no root needed**) |

Quest 2 and Quest 3S aren't supported. If you don't have `adb.exe` installed, UnLinked downloads Google's official `platform-tools` automatically into `%LOCALAPPDATA%\Oculus\platform-tools\`.

---

## Quick Start

1. Download and run `UnLinked.exe`.
2. Pick your headset.
3. Click **Install Patch**.
   - **Quest 3:** click **Enable High-Hz Mode**, then choose your refresh rate inside **Meta Horizon Link → Devices → Graphics Preferences**.
   - **Quest 1:** pick whether you want **90 Hz** or **104 Hz**. UnLinked checks your flashed boot image first and points you to `#community-methods` on Discord if it's stock or doesn't match.
   - **Quest Pro:** install the headset timing module when prompted, reboot the headset, and choose your rate in Horizon Link.
4. Prefer changing settings inside the UnLinked window instead of Horizon Link? Open **Options → UnLinked App UI (In-App)** from the top bar.

Running into a crash or bootloop? Check **[TROUBLESHOOTING.md](TROUBLESHOOTING.md)** or click **Repair Link** at the bottom of the app.

---

## Recommended Quest 3 Settings

| Hz | Resolution | Encode Width | Bitrate | Notes |
| :--- | :--- | :--- | :--- | :--- |
| **120 Hz** | `4128` – `4864` | `3664` – `4096` | `200 – 300 Mbps` | Sharpest image |
| **144 Hz** | `4128` (1.0x) | `3664` | `200 – 250 Mbps` | Smooth and crisp |
| **165 Hz** | `4128` (1.0x) | `3104` | `200 Mbps` | Best balance |
| **170 Hz** | `3104` – `4128` | `3104` | `150 – 200 Mbps` | Safe limit before ghosting |
| **>170 Hz** | `3104` | `2784` – `3104` | `150 Mbps` | Experimental, may ghost or stutter |

Keep **ASW Off** and **H.264 (5 slices)** for the lowest latency above 120 Hz.

> [!WARNING]
> **Beat Saber / ScoreSaber heads-up:** Custom **Controller Prediction (`LinkPred`)** presets/offsets modify controller pose prediction timing and are **probably not allowed under ScoreSaber rules**. Leave Controller Prediction on **Default** if you play ranked Beat Saber.

---

<details>
<summary><strong>CLI Reference</strong></summary>

```bat
UnLinked.exe --gui                            :: Open the desktop window
UnLinked.exe --gui --ui-mode meta             :: Start in Meta Horizon Link mode (default)
UnLinked.exe --gui --ui-mode app              :: Start with in-app controls
UnLinked.exe --gui --target quest3 --advanced :: Open Quest 3 Advanced settings directly
UnLinked.exe --target quest3 --install        :: Install patch (quest1, questpro, or quest3)
UnLinked.exe --inject                         :: Inject ovr_timing_hook.dll (Quest 3 >120 Hz)
UnLinked.exe --restart-link-service           :: Restart OVRService cleanly
UnLinked.exe --watch                          :: Background watcher (OVRServer + LinkPred)
UnLinked.exe --stop-watch                     :: Stop the background watcher
UnLinked.exe --set-hz 165                     :: Set RefreshRate (60-240) and sync ADB props
UnLinked.exe --reset-hz                       :: Clear RefreshRate override and scaling props
UnLinked.exe --set-render-res 4128            :: Set render width (auto or 2048-5408)
UnLinked.exe --set-encode-width 3104          :: Set encode width (auto or 1600-4096)
UnLinked.exe --set-bitrate 200                :: Set H.264 5-slice bitrate (100-300 Mbps)
UnLinked.exe --set-asw off                    :: Toggle Async Spacewarp (on / off)
UnLinked.exe --pred-preset 90                 :: Controller prediction (off, 72, 90, 120, 144, custom)
UnLinked.exe --pred-offset 5.5                :: Custom prediction offset in ms (-25.0 to 50.0)
UnLinked.exe --pred-calibrate                 :: Save live OculusDash.exe lead time
UnLinked.exe --pred-status                    :: Show active prediction preset and telemetry
UnLinked.exe --diagnose                       :: Check latest OVRService log for bottlenecks
UnLinked.exe --fix-launch                     :: Recover Meta Horizon Link if it won't launch
UnLinked.exe --remove                         :: Uninstall patch and restore stock Link
UnLinked.exe --export-log                     :: Export a redacted support log
```

</details>

<details>
<summary><strong>Building from Source</strong></summary>

Requires Windows x64, Visual Studio 2022 (C++20 / CMake), and Rust (`x86_64-pc-windows-msvc`):

```powershell
cmake -S linkpred -B linkpred/build -A x64
cmake --build linkpred/build --config Release
.\linkpred\build\Release\LinkPredTests.exe

cargo test --release --manifest-path hook/Cargo.toml
cargo build --release --manifest-path hook/Cargo.toml

cargo test --release
cargo build --release
```

Output: `target\release\UnLinked.exe`.

</details>

---

## Credits

- **Michy234** — creator and maintainer
- **[Monterey Club](https://discord.gg/6JSH88u2Rd)** (`#community-methods`) — Quest 1 90/104 Hz boot images and community research
- **[CreoleVR/quest-pro-display-overclock](https://github.com/CreoleVR/quest-pro-display-overclock)** — Quest Pro 100–180 Hz display overclock
- **[starseed12345/QuestStack](https://github.com/starseed12345/QuestStack)** — Quest 1 rooting tool (GPL-3.0)
- **[mrrrrrrrrp](https://github.com/mrrrrrrrrp)** — contributor (PR #2: Quest 3 in-Link Advanced submenu, LinkPred controller prediction, and V2 USB fixes)
- **`bobbyjhonnu-afk`** — bug fixes (PR #1)
- **MinHook (`v1.3.4`)** by TsudaKageyu — runtime hooking for `LinkPredHook.dll`

## Support

UnLinked is free and open source. If it helped you out and you want to support development:

<a href="https://ko-fi.com/michy234"><img src="https://img.shields.io/badge/Support%20on-Ko--fi-FF5E5B?style=for-the-badge&amp;logo=ko-fi&amp;logoColor=white" height="32" alt="Support on Ko-fi"></a>

## License

Licensed under [GPL-3.0](LICENSE). This covers UnLinked's source code only and doesn't grant rights to proprietary Meta or third-party binaries.

## Disclaimer

This tool is provided as-is with no warranty. Overclocking headset panels, injecting runtime hooks, flashing custom boot images, and patching `app.asar` are done at your own risk.

> [!NOTE]
> ### **Vibe-coded with Gemini Helium**
> This project was vibe-coded with **Gemini Helium** and directed, tested, and maintained by **Michy234**.
