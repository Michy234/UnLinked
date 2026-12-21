<p align="center">
  <img src="assets/icon.png" width="160" alt="UnLinked icon">
</p>

<h1 align="center">UnLinked</h1>

UnLinked is a standalone Windows x64 tool (`UnLinked.exe`, zero external runtime dependencies) for unlocking custom refresh rates on Meta Horizon Link for **Meta Quest 1**, **Meta Quest Pro**, and **Meta Quest 3**, along with live in-memory **Controller Pose Prediction (`LinkPred`)**, **Quest 3 Link Stream & Decoder Tuning**, and a dark matte Studio UI.

## Download

- Direct download: [UnLinked.exe (latest build)](https://github.com/Michy234/UnLinked/releases/latest/download/UnLinked.exe)
- Release page & SHA-256 checksum: [Latest Release](https://github.com/Michy234/UnLinked/releases/latest)

GitHub Actions automatically builds and tests `LinkPredHook.dll` (C++20 / MinHook), `ovr_timing_hook.dll` (Rust), and the single standalone `UnLinked.exe` on every push to `main` and publishes versioned releases on `v*` tags.

---

## UI Screenshots

### First-Launch Control Mode Choice
<p align="center">
  <img src="docs/screenshots/mode-choice.png" width="760" alt="UnLinked First-Launch Control Mode Choice">
</p>

### Inside Meta Horizon Link — Quest 3 `Graphics Preferences` & Collapsible `Advanced` Submenu *(Recommended)*
<p align="center">
  <img src="docs/screenshots/meta-link-collapsed.png" width="460" alt="Quest 3 Graphics Preferences with Collapsed Advanced Row Inside Meta Horizon Link">
</p>
<p align="center">
  <img src="docs/screenshots/meta-link-advanced.png" width="760" alt="Quest 3 Expanded Advanced Submenu Inside Meta Horizon Link">
</p>

### Quest 3 Minimal View (When Controlling Inside Meta Horizon Link)
<p align="center">
  <img src="docs/screenshots/quest3-minimal.png" width="500" alt="UnLinked Quest 3 Minimal View for Meta Horizon Link Mode">
</p>

### Headset Picker (Dark Matte Studio + Headset Cutouts)
<p align="center">
  <img src="docs/screenshots/headset-picker.png" width="800" alt="UnLinked Headset Picker UI">
</p>

### Quest 3 Clean Main View (UnLinked App UI Mode)
<p align="center">
  <img src="docs/screenshots/quest3-studio.png" width="860" alt="UnLinked Quest 3 Clean Main View">
</p>

### Quest 3 Dedicated `Advanced` Submenu (UnLinked App UI Mode)
<p align="center">
  <img src="docs/screenshots/quest3-advanced.png" width="760" alt="UnLinked Quest 3 Advanced Submenu">
</p>

### Quest 3 `>165 Hz` Hardware Decoder Stuttering & Ghosting Warning
<p align="center">
  <img src="docs/screenshots/quest3-high-hz-warning.png" width="860" alt="UnLinked Quest 3 >165 Hz Warning Banner">
</p>

---

## Supported Headsets

| Headset | Refresh Rates | Requirements |
| :--- | :--- | :--- |
| **Meta Quest 1** (`monterey`) | 72 / 90 / 104 Hz | Root/Magisk, 90/104 Hz retimed boot image + companion module ([Discord `#community-methods`](https://discord.gg/6JSH88u2Rd)), ADB over USB |
| **Meta Quest Pro** (`seacliff`) | 72 – 180 Hz | Root/Magisk, [CreoleVR/quest-pro-display-overclock](https://github.com/CreoleVR/quest-pro-display-overclock) (`qp_refresh120` / `qp_refresh165`), ADB over USB |
| **Meta Quest 3** (`eureka`) | 144 / 165 / 170 / 200 / 240 Hz + Custom | Admin rights for PC hook, ADB over USB (**no root / Magisk needed**) |

Quest 2 and Quest 3S are currently not supported.

---

## Features & Additions (In Depth)

### 1. Independent Controller Pose Prediction (`LinkPred`)

Higher display refresh rates shorten Link's built-in controller motion prediction window, changing how far ahead controller poses are predicted (for example, switching between `72 Hz`, `90 Hz`, `120 Hz`, and `165 Hz` shifts controller lead timing).

**UnLinked** embeds a custom C++20 / MinHook in-memory DLL (`LinkPredHook.dll`, full source included under [`linkpred/`](linkpred/)) that decouples **controller** prediction from **display** refresh rate — just like native SteamVR headsets and ALVR — without modifying any Meta DLLs on disk or touching head tracking / display cadence:

- **Presets & Controls:**
  - `native/default` (pass-through — untouched Meta Link prediction)
  - `72 Hz`, `90 Hz`, `120 Hz`, `144 Hz` (automatically computes the delta relative to your active Link refresh rate, using measured Quest 3 timing — e.g., `+5.37 ms` for `90 Hz` feel on `120 Hz`)
  - `Custom` manual offset (`-25.0 ms` to `+50.0 ms`)
  - Optional `Fine-tune` slider layered on top (noted in-app as generally not necessary)
  - 1-click **`Calibrate <Hz>`** button that reads live `ovr_GetPredictedDisplayTime - ovr_GetTimeInSeconds` telemetry from `OculusDash.exe` and saves your exact per-Hz baseline.
- **Updates Live (~0.5 s) With Zero Restart:**
  - Syncs settings over named shared memory (`Global\LinkPredSharedState`) into `std::atomic` fields inside `LinkPredHook.dll` — zero file I/O, zero heap allocations, and zero heavy locks on tracking hot paths.
  - Hooks attach in pass-through mode on launch even when set to `native/default`, so switching presets mid-session takes effect immediately without restarting VR.
- **Dual-Layer LibOVR + OpenXR In-Memory Hooking (Exact ABI Safety):**
  - **LibOVR (`OculusDash.exe`, native Oculus titles, SteamVR's `vrserver.exe`):**
    - `ovr_GetTrackingState`: guarded two-call split (`absTime` for native `HeadPose` / latency markers, `absTime + offset_sec` for `HandPoses[0..1]` and `HandStatusFlags[0..1]` only; passes `absTime <= 0.0` untouched). Uses exact Oculus PC SDK 1.x struct layouts verified by compile-time `static_assert` size & offset checks (`sizeof(ovrTrackingState) == 312`).
    - `ovr_GetDevicePoses`: shifts only `ovrTrackedDevice_LTouch` / `ovrTrackedDevice_RTouch` slots.
    - `ovr_GetPredictedDisplayTime`: read-only telemetry sampler (never modifies display timing or frame pacing).
  - **OpenXR (modern OpenXR titles running on Meta's OpenXR runtime):**
    - Hooks `xrNegotiateLoaderRuntimeInterface` and `xrGetInstanceProcAddr` to intercept `xrCreateActionSpace`, `xrDestroySpace`, `xrLocateSpace`, and `xrLocateSpaces`.
    - Tracks controller `XrSpace` handles and shifts `XrTime` by `offset_ns` **only** for action spaces while setting a `thread_local` guard so downstream internal LibOVR calls never double-apply the offset.
    - Leaves `xrLocateViews`, `VIEW`/`LOCAL`/`STAGE` spaces, `xrWaitFrame`, and `xrEndFrame` completely untouched.
    - Automatically detects runtime DLL unload/reload and re-installs detours cleanly.

---

### 2. Quest 3 Resolution, Encode Width & Forced 5-Slice H.264 Stream Controls

Pushing `144–170 Hz` over Quest Link puts heavy pressure on Quest 3's **Snapdragon XR2 Gen 2** hardware video decoder (`6.06 ms`/frame at `165 Hz`, `5.00 ms`/frame at `200 Hz`). UnLinked brings the essential Oculus Debug Tool & Link graphics controls directly into the Quest 3 Studio view with recommendations tailored to Quest 3's decoder chip:

- **Rendering Resolution (`HKCU\Software\Oculus\RemoteHeadset\AppWidth`):**
  - Presets: **`Auto`**, **`Scaled 3104`** (`3104x1664`), **`Native 4128`** (`4128x2208`, `1.0x` physical Quest 3 panel), **`High 4864`**, and **`Max 5408`**, plus a `2784–5408 px` slider (step `32`) showing combined `WxH` and multiplier relative to Quest 3's physical `4128x2208` panel.
  - Includes live PC GPU vs. Quest 3 decoder guidance (`Native 4128` renders natively on your PC GPU while decoder load is controlled separately by `Encode Width`).
- **Encode Width (`HKCU\Software\Oculus\RemoteHeadset\EncodeWidth`):**
  - Presets: **`Auto`**, **`2784`**, **`3104`**, **`3664`**, **`4096`**.
  - Live per-preset recommendations grounded in real Quest 3 XR2 Gen 2 decode measurements:
    - **`3104`** *(recommended for `165–170 Hz`)*: ~43% fewer encoded pixels than `4096`, keeping Quest 3 decode safely under `6.06 ms` with near-zero backups.
    - **`3664`** *(sweet spot for `144–165 Hz`)*: sharp stream (~`5.4 ms` Quest 3 decode at `200 Mbps`).
    - **`Auto` / `4096`** *(flagged with caution)*: Meta's `Auto` frequently chooses `4096x2240`, pushing Quest 3 decode to `~6.2 ms+` p50 and exceeding the `165 Hz` budget.
- **Forced H.264 + 5-Slice Encoding (`HEVC = 0`, `NumSlices = 5`, `DBR = 0`):**
  - Locks Quest 3 to **H.264** (HEVC/AV1 cannot reliably decode ultra-high VR frame rates) and **5 horizontal slices** (`NumSlices = 5`), overriding single-slice ODT tweaks and Meta's `120fps` slice heuristic.
  - Overlapping NVENC encode, USB transfer, and Quest 3 QCOM decode across 5 parallel slices dramatically lowers pipeline delay above `120 Hz` (in live Quest 3 testing at `165 Hz`, `pcrender_to_gpu_begin` dropped from `11.31 ms` to `7.79 ms` and late-arrival reprojections dropped from `1,149/min` to `9/min`).
- **Quest 3 Decoder-Aware Bitrate Presets (`150 / 200 / 250 / 300 Mbps`) & Slider (`100–300 Mbps`):**
  - Capped at **`300 Mbps`** (400–500 Mbps overwhelms Quest 3's mobile decoder above `120 Hz`, pushing decode p95 over `6.45 ms` and causing thousands of encoder backups/min and heavy ghosting).
  - Every preset (**Low 150**, **Balanced 200**, **Sharp 250**, **Max 300**) explains both recommended PC GPU class and Quest 3 XR2 Gen 2 decoder impact.
- **Async Spacewarp (ASW) Toggle:**
  - Defaults to **Off** (`HKLM\...\AswDisabled` + live `OculusDebugToolCLI.exe` sync) to avoid artificial filler frames and visual warping during fast motion.
- **Safe 1-Click `Restart Link Service`:**
  - `RemoteHeadset.dll` only re-reads `AppWidth`, `EncodeWidth`, and `NumSlices` during `ScalabilityManager::initialize()` (normal Link reconnects reuse the cached manager).
  - Clicking **`Restart Link to Apply *`** temporarily clears `RefreshRate > 120`, restarts `OVRService`, re-injects `ovr_timing_hook.dll`, and restores your refresh rate cleanly without triggering `-6100 No timing info`.

---

### 3. In-App Refresh Rate Controls & `>165 Hz` Stuttering/Ghosting Warnings

- **Direct Refresh Rate Selector (`72 / 90 / 120 / 144 / 165 / 170 / 200 / 240` + Custom `60–240 Hz`):**
  - Placed at the top of the Quest 3 Studio layout; rates above `120 Hz` remain grayed out with an amber prompt until **High-Hz Mode** is enabled.
- **Quest 3 Decoder Ceiling (`~165–170 Hz`) Guardrails:**
  - Live testing on Quest 3 showed `~165 Hz` is the smooth sweet spot and `~170 Hz` is the practical ceiling before ghosting appears.
  - Hovering or selecting any preset **`>165 Hz`** tints the selection amber and shows an explicit warning callout explaining **why** stuttering and double-image ghosting occur (Quest 3's XR2 Gen 2 decoder missing its `<6 ms` per-frame budget, causing encoder backups and repeated TimeWarp frames even at locked PC FPS), along with a 1-click **`Switch to 165 Hz`** button.

---

### 4. Dual Control Modes & Uncluttered Dark Matte UI

On first launch, UnLinked lets you pick how you want to manage **Meta Quest 3** (and lets you switch modes anytime from the top bar):

- **Inside Meta Horizon Link *(Recommended)*:**
  - Keeps `UnLinked.exe` ultra-minimal (just **Install/Uninstall Patch**, **High-Hz Mode**, and USB status — matching the original simplicity of Quest 1 & Quest Pro).
  - Injects a clean, collapsible Quest 3 **`Advanced`** submenu and **`>165 Hz` decoder warning** directly inside **Meta Horizon Link -> Devices -> Meta Quest 3 -> Graphics Preferences** via `meta_link_hz_hook.js`, letting you tune **Encode Width**, **H.264 5-Slice Bitrate (100–300 Mbps)**, **ASW**, **Controller Prediction**, and **Restart Link Service** without leaving Link.
- **Inside UnLinked App:**
  - Clean `860x520` Quest 3 main view containing only setup controls, **Headset Refresh Rate**, and a compact **`Advanced >`** launcher.
  - Dedicated `760x860` **`Advanced`** submenu for **Rendering Resolution**, **Encode Width**, **Forced H.264 5-Slice Bitrate (100–300 Mbps)**, **Async Spacewarp (ASW)**, **Restart Link Service**, and **Controller Prediction** (`native/default`, presets, fine-tune, live client status, and 1-click calibration).
- **3-Column Headset Picker** with transparent cutout renders for **Meta Quest 1**, **Meta Quest Pro**, and **Meta Quest 3**, live USB detection, and `INSTALLED` indicators.
- **Pinned Toast Notification Bar:** Status confirmations and errors stay pinned right above the bottom footer so failures are never hidden off-screen.
- **Meta Quest 1 & Quest Pro Preserved:** Both Quest 1 and Quest Pro stay identical to the original UnLinked experience — no Quest 3 panels or `Advanced` submenu in either UnLinked or Meta Horizon Link.

---

## Bugs Fixed

### 1. Quest 3 USB Link (`V2` / `RemoteHeadset.dll`) Failed to Connect Above `120 Hz` (`ERROR_INVALID_REFRESH_RATE`)
- **Cause:** `ovr_timing_hook.dll` previously only spoofed `InviteOk.refreshRate` in the `V3` (`RemoteHeadsetDisco.dll`) transport. Wired USB Link uses the **`V2` (`RemoteHeadset.dll`)** pipeline, sending raw `>120 Hz` rates over the wire that `com.oculus.xrstreamingclient` on Quest 3 rejected (returning the headset to standalone Home).
- **Fix ([`hook/src/scanner.rs`](hook/src/scanner.rs), [`hook/src/lib.rs`](hook/src/lib.rs)):** Added `find_v2_configure_invite_ok_refresh_write` + an x64 `global_asm!` wire-spoof stub (`v2_invite_ok_hz_stub` / `v2_spoof_invite_hz`) spoofing wire `InviteOk.refreshRate` to `120 Hz` while keeping PC timing at the requested `>120 Hz` rate, plus `V2` `sessionDidStart` Hz assert NOP patching and `V2` `ScalabilityManager::updateStreamingTimings` (`vtable[3]`) interception so `VsyncToFirstScanline` scales proportionally.

### 2. `OVRServer_x64.exe` Crash When Returning to Native `120 Hz` (`Capnp[0]` Downgrade Bug)
- **Cause:** `handle_find_timing` could overwrite a valid native `120 Hz` CapnProto timing entry down to `72 Hz`, tripping the `sessionDidStart` refresh-rate assertion and crashing `OVRServer_x64.exe`.
- **Fix ([`hook/src/lib.rs`](hook/src/lib.rs)):** Added a downgrade guard (`requested_hz < found_hz && requested_hz != synth_hz`) alongside the `V2` assertion patch.

### 3. Quest 3 Stuck at `>120 Hz` After Switching Back to `<=120 Hz`
- **Cause:** `build_adb_sync_shell_cmd` returned `SKIP:eureka:120` for rates `<=120 Hz`, leaving `debug.oculus.refreshRate` stuck at the previous overclock on the headset.
- **Fix ([`hook/src/lib.rs`](hook/src/lib.rs)):** Actively resets `debug.oculus.forceDisplayScaling 0` and `debug.oculus.refreshRate <hz>` on Quest 3 whenever switching back to `<=120 Hz`.

### 4. "Enable High-Hz Mode" Silently Failing (1-Thread Zombie `OVRServer_x64.exe`)
- **Cause:** Restarting `OVRService` while `RefreshRate > 120` was set without the hook loaded caused `OVRServer_x64.exe` to abort with `-6100 No timing info` and remain as a 1-thread zombie process; meanwhile, the error toast rendered below the scroll fold.
- **Fix ([`src/hook.rs`](src/hook.rs), [`src/gui.rs`](src/gui.rs)):** `inject_into_ovr_server()` now detects missing/zombie (`threads < 5`) `OVRServer_x64.exe` processes, temporarily clears `RefreshRate > 120`, safely restarts `OVRService` (with hidden `taskkill.exe /F /IM OVRServer_x64.exe` fallback), re-injects `ovr_timing_hook.dll`, and restores `RefreshRate`; pinned the toast bar above the bottom footer.

### 5. Severe `165 Hz` Stuttering & `>165 Hz` Ghosting (`NumSlices = 1` + Unapplied Registry Widths)
- **Cause:** Single-slice encoding (`NumSlices = 1`) serialized encode + USB + Quest decode (`12.37 ms` p50), hitting the `12.12 ms` 2-frame vsync cliff at `165 Hz` (`1,149` late reprojections/min) and exceeding the `5.00 ms` budget at `200 Hz` (`3,800–4,228` encoder backups/min). Additionally, reconnecting Link without restarting `OVRService` skipped `ScalabilityManager::initialize()`, leaving `AppWidth` / `EncodeWidth` changes unapplied.
- **Fix ([`src/ops.rs`](src/ops.rs), [`src/hook.rs`](src/hook.rs), [`src/gui.rs`](src/gui.rs)):** Forced `NumSlices = 5` (`H.264 | 5 SLICES`), capped bitrate at `300 Mbps`, and added safe 1-click **Restart Link Service**.

### 6. Controller Prediction IPC Silent Failure (`PermissiveSecurity` UB) & Late OpenXR Attach
- **Cause:** Returning `SECURITY_ATTRIBUTES` by value pointing to a moved stack-local `SECURITY_DESCRIPTOR` caused `CreateFileMappingW`/`CreateEventW` to fail (`err=2`), and early-returning when `preset == Off` prevented capturing `xrCreateActionSpace` handles before toggling mid-session.
- **Fix ([`src/pred.rs`](src/pred.rs)):** Replaced with stack-scoped `with_permissive_security(...)` (unit-tested) and attached in pass-through mode from launch.

### 7. OpenXR Runtime Reload Re-Hooking & Missing UI Arrow Glyphs
- **Cause:** Some OpenXR VR apps unload/reload or re-negotiate Meta's OpenXR runtime during startup, dropping initial detours; certain Unicode arrow glyphs rendered as tofu boxes in egui's default font.
- **Fix ([`linkpred/hook/xr_hooks.cpp`](linkpred/hook/xr_hooks.cpp), [`src/gui.rs`](src/gui.rs)):** Added jump-stub resolution and reload re-hooking recovery; replaced missing arrow glyphs with clean ASCII labels.

---

## Recommended Quest 3 Settings (XR2 Gen 2 Decoder-Safe)

| Target Hz | Frame Budget | Rendering Resolution (`AppWidth`) | Encode Width (`EncodeWidth`) | Bitrate (H.264, 5 Slices) | ASW | Notes |
| :--- | :---: | :--- | :--- | :--- | :---: | :--- |
| **120 Hz** | `8.33 ms` | `Native 4128` – `High 4864` | `3664` – `4096` | `200 – 300 Mbps` | Off | Maximum sharpness with ample decoder margin |
| **144 Hz** | `6.94 ms` | `Native 4128` (`1.0x`) | `3664` | `200 – 250 Mbps` | Off | Crisp and smooth on Quest 3's XR2 Gen 2 chip |
| **165 Hz** *(Sweet Spot)* | `6.06 ms` | `Native 4128` (`1.0x`) | **`3104`** (or `3664` @ `200 Mbps`) | **`200 Mbps`** (up to `250 Mbps` @ `3104`) | Off | Best balance of smoothness, clarity, and low latency |
| **170 Hz** *(Max Ceiling)* | `5.88 ms` | `Scaled 3104` – `Native 4128` | **`3104`** (or `2784`) | **`150 – 200 Mbps`** | Off | Practical ceiling before Quest 3 decoder ghosting begins |
| **>170 Hz** *(Experimental)* | `<5.88 ms` | `Scaled 3104` | `2784` – `3104` | `150 Mbps` | Off | Stuttering/ghosting likely; switching back to `165 Hz` is recommended |

---

## Quick Start

1. Download and run `UnLinked.exe` (no Python, no extra DLLs needed).
2. On first launch, choose whether to control Quest 3 **Inside Meta Horizon Link** *(Recommended — minimal UnLinked window + built-in Link `Advanced` submenu)* or **Inside UnLinked App** *(clean main window + `Advanced >` submenu)*. You can switch anytime from the top bar.
3. Choose your headset and click **Install Patch**.
4. On **Quest 3**, click **Enable High-Hz Mode** (and optionally **Keep Active**), pick your refresh rate (recommended: `144` or `165 Hz`), and open **`Advanced`** (either inside **Meta Horizon Link -> Devices -> Meta Quest 3 -> Graphics Preferences** or via **`Advanced >`** in UnLinked) to tune Encode Width, Bitrate, ASW, or Controller Prediction. Click **Restart Link to Apply \*** once when changing resolution or encode width.
5. On **Quest 1 / Quest Pro**, install the headset timing module if prompted and select your refresh rate inside **Meta Horizon Link -> Devices -> Graphics Preferences**.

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
