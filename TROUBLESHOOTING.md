# UnLinked Troubleshooting

If Meta Horizon Link bootloops, restarts every few seconds, hangs on launch, or fails to open after changing the refresh rate, work through the checks below.

1. **Reset the active refresh rate first.**
   Click **Link won't launch? Repair** in the bottom-right corner of UnLinked (or run `UnLinked.exe --fix-launch`). Reinstalling Meta Horizon Link does not clear `HKCU\Software\Oculus\RemoteHeadset\RefreshRate`, which is why the bootloop persists until Repair clears it.

2. **Automatic Rendering Resolution (`0`) crash (Quest 1 / Quest Pro).**
   Meta's `RemoteHeadset_v55.dll` (Quest 1) and `RemoteHeadset.dll` (Quest Pro) crash `OVRServer` when Rendering Resolution is left on Automatic (`0`) alongside a custom refresh rate (`>72 Hz`). Make sure you are on the latest UnLinked patch (which converts Automatic resolution to a fixed width when saving a custom refresh rate), or turn Automatic resolution off in **Meta Horizon Link -> Devices -> Graphics Preferences**.

3. **Headset timing module missing or inactive (Quest 1 / Quest Pro).**
   Even with a 90/104 Hz retimed boot image or Quest Pro display overclock, the headset's stock `xrs-hmdconfig.capnp.bin` only advertises stock refresh rates. Selecting anything higher causes `OVRServer` to crash (`-6100 No timing info`).
   - Connect your headset over USB with USB Debugging enabled, click **Refresh**, and click **Install Timing Module**.
   - If automatic installation fails (for example, `adb root` and `su` are both unavailable), open Magisk on the headset -> **Modules** -> **Install from storage**, select `/sdcard/Download/q1_link_104hz.zip` (Quest 1) or `/sdcard/Download/qpro_link_oc.zip` (Quest Pro), and reboot the headset.

4. **Module pending reboot or disabled in Magisk (Quest 1 / Quest Pro).**
   Magisk modules only activate after a full headset reboot. Confirm that `q1_link_104hz` or `qpro_link_oc` is enabled in Magisk, reconnect USB, and verify UnLinked reports **Timing module active** before selecting a higher refresh rate.

5. **ADB disconnected or root unavailable.**
   UnLinked can patch the PC client without ADB, but it cannot push refresh-rate properties (`debug.oculus.refreshRate`, `forceDisplayScaling`), verify a Quest 1/Pro boot image, or install a Magisk module unless the headset is connected and authorized over USB with USB Debugging enabled (`adb root` or Magisk shell `su` for Quest 1/Pro).

6. **Stock boot image or missing display overclock (Quest 1 / Quest Pro).**
   - **Quest 1:** requires a 90/104 Hz retimed boot image and companion module (available on Discord in `#community-methods`: https://discord.gg/6JSH88u2Rd).
   - **Quest Pro:** requires `qp_refresh120` or `qp_refresh165` from [CreoleVR/quest-pro-display-overclock](https://github.com/CreoleVR/quest-pro-display-overclock).

7. **Quest 3 `>120 Hz` hang or unsupported headset plugged in.**
   - On **Quest 3**, `ovr_timing_hook.dll` must be loaded inside `OVRServer_x64.exe` (use **Inject Hook** or **Start Watcher** / `--watch`), and `debug.oculus.forceDisplayScaling=1` is required above `207 Hz` (synced automatically via ADB).
   - Connecting a **Quest 2** or **Quest 3S** (or a Quest 3 without the hook loaded) while `RefreshRate` is set above `120 Hz` crashes `OVRServer` (`-6100 No timing info`). Run **Link won't launch? Repair** before using stock rates or an unsupported headset.

8. **Share a support log if the issue persists.**
   Open **Diagnostics & Log** -> **Save Support Log** (or run `UnLinked.exe --export-log`) to generate a redacted report, then share it on Discord in `#community-methods`: https://discord.gg/6JSH88u2Rd.
