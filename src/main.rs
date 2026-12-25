#![cfg_attr(not(test), windows_subsystem = "windows")]

mod adb;
mod asar;
mod capnp;
mod config;
mod diagnostics;
mod gui;
mod hook;
mod logger;
mod ops;
mod pred;
mod updater;
mod win32;

use std::env;
use std::fs;
use std::process;

use asar::{check_asar_status, find_app_asar};
use config::{
    TargetMode, APP_TITLE, APP_VERSION, Q1_DISCORD_CHANNEL, Q1_DISCORD_URL, Q3_MAX_HZ, Q3_MIN_HZ,
    QPRO_OC_URL,
};
use diagnostics::{diagnose_latest_log, format_diagnose_report};
use gui::launch_native_gui;
use ops::{
    fix_link_wont_launch, format_status_report, inject_hook_action, install_patch_for_target,
    remove_patch_for_target, reset_hz_action, set_hz_action, stop_watcher_action,
};
use win32::{
    attach_parent_console_if_cli, disable_std_handle_inheritance, execute_elevated_ops_direct,
    ElevatedOps,
};

struct CliArgs {
    gui: bool,
    advanced: bool,
    ui_mode: Option<String>,
    help: bool,
    version: bool,
    install: bool,
    remove: bool,
    fix_launch: bool,
    status: bool,
    diagnose: bool,
    check_ui: bool,
    export_log: bool,
    export_log_path: Option<String>,
    inject: bool,
    restart_link_service: bool,
    watch: bool,
    stop_watch: bool,
    pred_watch: bool,
    pred_status: bool,
    pred_preset: Option<pred::PredPreset>,
    pred_offset: Option<f64>,
    pred_calibrate: bool,
    set_bitrate: Option<u32>,
    set_encode_width: Option<Option<u32>>,
    set_render_res: Option<Option<u32>>,
    set_asw: Option<bool>,
    set_hz: Option<u32>,
    reset_hz: bool,
    target: Option<TargetMode>,
    no_restart: bool,
    force: bool,
    asar: Option<String>,
    adb: Option<String>,
    elevated_ops: Option<String>,
    elevated_out: Option<String>,
}

impl CliArgs {
    fn has_any_action(&self) -> bool {
        self.help
            || self.version
            || self.install
            || self.remove
            || self.fix_launch
            || self.status
            || self.diagnose
            || self.check_ui
            || self.export_log
            || self.inject
            || self.restart_link_service
            || self.watch
            || self.stop_watch
            || self.pred_watch
            || self.pred_status
            || self.pred_preset.is_some()
            || self.pred_offset.is_some()
            || self.pred_calibrate
            || self.set_bitrate.is_some()
            || self.set_encode_width.is_some()
            || self.set_render_res.is_some()
            || self.set_asw.is_some()
            || self.set_hz.is_some()
            || self.reset_hz
    }
}

fn parse_str_flag(flag: &str, val: Option<String>) -> Result<String, String> {
    val.ok_or_else(|| format!("Option {flag} requires a value."))
}

fn parse_args(raw: &[String]) -> Result<CliArgs, String> {
    let mut args = CliArgs {
        gui: false,
        advanced: false,
        ui_mode: None,
        help: false,
        version: false,
        install: false,
        remove: false,
        fix_launch: false,
        status: false,
        diagnose: false,
        check_ui: false,
        export_log: false,
        export_log_path: None,
        inject: false,
        restart_link_service: false,
        watch: false,
        stop_watch: false,
        pred_watch: false,
        pred_status: false,
        pred_preset: None,
        pred_offset: None,
        pred_calibrate: false,
        set_bitrate: None,
        set_encode_width: None,
        set_render_res: None,
        set_asw: None,
        set_hz: None,
        reset_hz: false,
        target: None,
        no_restart: false,
        force: false,
        asar: None,
        adb: None,
        elevated_ops: None,
        elevated_out: None,
    };

    let mut i = 0usize;
    while i < raw.len() {
        let arg = raw[i].as_str();
        let next = || raw.get(i + 1).cloned();
        match arg {
            "-h" | "--help" => args.help = true,
            "-V" | "--version" => args.version = true,
            "--gui" => args.gui = true,
            "--advanced" => args.advanced = true,
            "--ui-mode" => {
                let raw_m = parse_str_flag("--ui-mode", next())?;
                let norm = match raw_m.trim().to_ascii_lowercase().as_str() {
                    "meta" | "link" | "in_meta_link" => "meta".to_string(),
                    "app" | "unlinked" | "unlinked_app" => "app".to_string(),
                    "choose" | "reset" => "choose".to_string(),
                    _ => return Err(format!("Invalid --ui-mode '{raw_m}'. Expected meta, app, or choose.")),
                };
                args.ui_mode = Some(norm);
                i += 1;
            }
            "--install" => args.install = true,
            "--remove" | "--reset" => args.remove = true,
            "--fix-launch" => args.fix_launch = true,
            "--status" => args.status = true,
            "--diagnose" => args.diagnose = true,
            "--check-ui" => args.check_ui = true,
            "--export-log" => {
                args.export_log = true;
                if let Some(val) = next() {
                    if !val.starts_with('-') {
                        args.export_log_path = Some(val);
                        i += 1;
                    }
                }
            }
            "--inject" => args.inject = true,
            "--restart-link-service" => args.restart_link_service = true,
            "--watch" => args.watch = true,
            "--stop-watch" => args.stop_watch = true,
            "--pred-watch" => args.pred_watch = true,
            "--pred-status" => args.pred_status = true,
            "--pred-calibrate" => args.pred_calibrate = true,
            "--set-bitrate" => {
                let raw_b = parse_str_flag("--set-bitrate", next())?;
                let val = raw_b.parse::<u32>().map_err(|_| {
                    format!(
                        "Invalid --set-bitrate '{raw_b}'. Expected {}-{} Mbps.",
                        ops::BITRATE_MIN_MBPS,
                        ops::BITRATE_MAX_MBPS
                    )
                })?;
                args.set_bitrate = Some(val.clamp(ops::BITRATE_MIN_MBPS, ops::BITRATE_MAX_MBPS));
                i += 1;
            }
            "--set-encode-width" => {
                let raw_w = parse_str_flag("--set-encode-width", next())?;
                let opt = if raw_w.eq_ignore_ascii_case("auto") || raw_w.trim() == "0" {
                    None
                } else {
                    let val = raw_w.parse::<u32>().map_err(|_| {
                        format!(
                            "Invalid --set-encode-width '{raw_w}'. Expected auto or {}-{}.",
                            ops::Q3_ENCODE_WIDTH_MIN,
                            ops::Q3_ENCODE_WIDTH_MAX
                        )
                    })?;
                    Some(val)
                };
                args.set_encode_width = Some(opt);
                i += 1;
            }
            "--set-render-res" => {
                let raw_r = parse_str_flag("--set-render-res", next())?;
                let opt = if raw_r.eq_ignore_ascii_case("auto") || raw_r.trim() == "0" {
                    None
                } else {
                    let val = raw_r.parse::<u32>().map_err(|_| {
                        format!(
                            "Invalid --set-render-res '{raw_r}'. Expected auto or {}-{}.",
                            ops::Q3_RENDER_WIDTH_MIN,
                            ops::Q3_RENDER_WIDTH_MAX
                        )
                    })?;
                    Some(val)
                };
                args.set_render_res = Some(opt);
                i += 1;
            }
            "--set-asw" => {
                let raw_a = parse_str_flag("--set-asw", next())?;
                let val = match raw_a.trim().to_ascii_lowercase().as_str() {
                    "on" | "auto" | "1" | "true" => true,
                    "off" | "0" | "false" => false,
                    _ => return Err(format!("Invalid --set-asw '{raw_a}'. Expected on or off.")),
                };
                args.set_asw = Some(val);
                i += 1;
            }
            "--pred-preset" => {
                let raw_p = parse_str_flag("--pred-preset", next())?;
                args.pred_preset = Some(pred::PredPreset::from_cli(&raw_p).ok_or_else(|| {
                    format!("Invalid --pred-preset '{raw_p}'. Expected off, 72, 90, 120, 144, or custom.")
                })?);
                i += 1;
            }
            "--pred-offset" => {
                let raw_o = parse_str_flag("--pred-offset", next())?;
                let val = raw_o.parse::<f64>().map_err(|_| {
                    format!("Invalid --pred-offset '{raw_o}'. Expected number in [-25.0, 50.0].")
                })?;
                args.pred_offset = Some(pred::clamp_offset_ms(val));
                i += 1;
            }
            "--reset-hz" => args.reset_hz = true,
            "--set-hz" => {
                let raw_hz = parse_str_flag("--set-hz", next())?;
                let hz = raw_hz
                    .parse::<u32>()
                    .map_err(|_| format!("Invalid --set-hz value '{raw_hz}' (expected {Q3_MIN_HZ}-{Q3_MAX_HZ})."))?;
                if !(Q3_MIN_HZ..=Q3_MAX_HZ).contains(&hz) {
                    return Err(format!(
                        "--set-hz must be between {Q3_MIN_HZ} and {Q3_MAX_HZ} (got {hz})."
                    ));
                }
                args.set_hz = Some(hz);
                i += 1;
            }
            "--target" => {
                let raw_t = parse_str_flag("--target", next())?;
                args.target = Some(TargetMode::from_str_opt(&raw_t).ok_or_else(|| {
                    format!("Invalid --target '{raw_t}'. Expected quest1, questpro, or quest3.")
                })?);
                i += 1;
            }
            "--no-restart" => args.no_restart = true,
            "--force" => args.force = true,
            "--asar" => {
                args.asar = Some(parse_str_flag("--asar", next())?);
                i += 1;
            }
            "--adb" => {
                args.adb = Some(parse_str_flag("--adb", next())?);
                i += 1;
            }
            "--elevated-ops" => {
                args.elevated_ops = Some(parse_str_flag("--elevated-ops", next())?);
                i += 1;
            }
            "--elevated-out" => {
                args.elevated_out = Some(parse_str_flag("--elevated-out", next())?);
                i += 1;
            }
            unknown => {
                return Err(format!("Unknown argument: {unknown}. Run --help for usage."));
            }
        }
        i += 1;
    }

    if args.install && args.remove {
        return Err("Options --install and --remove are mutually exclusive.".to_string());
    }

    Ok(args)
}

fn print_help() {
    println!(
        "{APP_TITLE} v{APP_VERSION} - Meta Horizon Link refresh-rate unlocker + controller prediction presets

USAGE:
  UnLinked.exe [OPTIONS]

Launch without arguments to open the native desktop window with headset mode selection.
After installing, pick your refresh rate directly inside Meta Horizon Link -> Devices -> Graphics Preferences,
and switch controller prediction presets (native/default / 72 / 90 / 120 / 144 / Custom) right inside UnLinked.

OPTIONS:
  -h, --help                Show this help message
  -V, --version             Print version
      --gui                 Launch the native desktop window
      --ui-mode <MODE>      Control UI mode: meta (inside Meta Horizon Link), app (UnLinked UI), or choose
      --advanced            Open directly into Quest 3 Advanced settings (app UI mode)
      --target <MODE>       Select headset mode: quest1, questpro, or quest3
      --install             Install the Meta Horizon Link patch (and Quest 3 hook / LinkPred hook DLL)
      --remove              Remove the patch, hook DLL, app.asar.bak restore, and overrides (also accepts --reset)
      --inject              Extract and inject ovr_timing_hook.dll into OVRServer_x64.exe (Quest 3 >120 Hz)
      --restart-link-service Restart OVRService cleanly and re-enable High-Hz Mode if active
      --watch               Run elevated background watcher for OVRServer + LinkPred client prediction
      --stop-watch          Stop the running auto-inject watcher
      --pred-watch          Run LinkPred client-only prediction watcher (no OVRServer hook)
      --pred-status         Show controller prediction preset, active Link Hz, and live telemetry
      --pred-preset <P>     Set prediction preset: native/default, 72, 90, 120, 144, or custom
      --pred-offset <MS>    Set custom controller prediction offset in ms ([-25.0, 50.0])
      --pred-calibrate      Save live OculusDash.exe lead time for the active Link refresh rate
      --set-render-res <W>  Set Quest 3 Rendering Resolution width (auto or 2048-5408)
      --set-encode-width <W> Set Quest 3 Encode Width (auto or 1600-4096) with H.264 5-slice locked
      --set-bitrate <MBPS>  Set Quest 3 H.264 5-slice bitrate (100-300 Mbps)
      --set-asw <on|off>    Toggle Async Spacewarp (default off)
      --set-hz <HZ>         Set RefreshRate ({Q3_MIN_HZ}-{Q3_MAX_HZ}) and sync Quest 3 ADB props (auto scaling >207 Hz)
      --reset-hz            Clear RefreshRate override and reset Quest 3 ADB scaling props
      --fix-launch          Fix Meta Horizon Link failing to launch (clears RefreshRate and restarts OVRService)
      --status              Show patch, hook, OVRService, app.asar, and connected headset status
      --diagnose            Analyze latest OVRService log for bottlenecks and timing aborts
      --check-ui            Print JSON status for app.asar V2 patches
      --export-log [PATH]   Export a full redacted support log (defaults to Desktop)
      --no-restart          Skip restarting OVRService
      --force               Bypass headset mode / boot / overclock safety checks during --install
      --asar <PATH>         Explicit path to app.asar
      --adb <PATH>          Explicit path to adb.exe

NOTES:
  Quest 1 90/104 Hz boot patch: {Q1_DISCORD_URL} ({Q1_DISCORD_CHANNEL})
  Quest Pro 100-180 Hz overclock: {QPRO_OC_URL}
  Quest 3 144-240 Hz (no root required): uses ovr_timing_hook.dll + ADB forceDisplayScaling (>207 Hz)"
    );
}

fn main() {
    disable_std_handle_inheritance();
    let raw_args: Vec<String> = env::args().skip(1).collect();

    let args = match parse_args(&raw_args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            process::exit(2);
        }
    };

    if let Some(ref ops_path) = args.elevated_ops {
        logger::log_event("ELEVATED", &format!("Executing elevated ops from {ops_path}"));
        let code = match fs::read_to_string(ops_path)
            .map_err(|e| format!("Failed to read elevated task file: {e}"))
            .and_then(|s| {
                serde_json::from_str::<ElevatedOps>(&s)
                    .map_err(|e| format!("Invalid elevated task JSON: {e}"))
            }) {
            Ok(ops) => {
                let res = execute_elevated_ops_direct(&ops);
                logger::log_lines("ELEVATED", &res.messages);
                if let Some(ref out_path) = args.elevated_out {
                    let _ = fs::write(out_path, serde_json::to_string(&res).unwrap_or_default());
                } else {
                    for m in &res.messages {
                        println!("{m}");
                    }
                }
                if res.ok { 0 } else { 1 }
            }
            Err(err) => {
                logger::log_event("ELEVATED", &err);
                if let Some(ref out_path) = args.elevated_out {
                    let payload = serde_json::json!({ "ok": false, "messages": [err] });
                    let _ = fs::write(out_path, payload.to_string());
                } else {
                    eprintln!("{err}");
                }
                1
            }
        };
        process::exit(code);
    }

    if args.help {
        attach_parent_console_if_cli();
        print_help();
        return;
    }

    if args.version {
        attach_parent_console_if_cli();
        println!("{APP_TITLE} {APP_VERSION}");
        return;
    }

    let asar_path = find_app_asar(args.asar.as_deref());
    logger::log_event(
        "STARTUP",
        &format!(
            "{APP_TITLE} v{APP_VERSION} args={raw_args:?} asar={}",
            asar_path.display()
        ),
    );

    if args.gui || !args.has_any_action() {
        if !args.gui && (args.no_restart || args.force) {
            attach_parent_console_if_cli();
            println!("Nothing to apply: --no-restart and --force only modify --install, --remove, or --fix-launch.");
            println!("Run without flags to open the GUI, or pass --help for usage.");
            process::exit(2);
        }
        process::exit(launch_native_gui(
            &asar_path,
            args.adb.as_deref(),
            args.target,
            args.advanced,
            args.ui_mode.as_deref(),
        ));
    }

    if !args.watch && !args.pred_watch {
        attach_parent_console_if_cli();
    }

    if args.watch {
        hook::run_watch_loop();
        return;
    }

    if args.pred_watch {
        if let Err(e) = pred::run_pred_watch_loop() {
            eprintln!("{e}");
            process::exit(1);
        }
        return;
    }

    if args.pred_preset.is_some() || args.pred_offset.is_some() {
        let mut cfg = pred::load_pred_config();
        if let Some(p) = args.pred_preset {
            cfg.preset = p;
        }
        if let Some(off) = args.pred_offset {
            cfg.custom_offset_ms = off;
            if args.pred_preset.is_none() {
                cfg.preset = pred::PredPreset::Custom;
            }
        }
        match pred::save_and_sync_pred_config(&cfg, None) {
            Ok(eff) => println!("Controller prediction updated: {}", eff.summary),
            Err(e) => {
                eprintln!("{e}");
                process::exit(1);
            }
        }
    }

    if args.pred_calibrate {
        match pred::calibrate_current_hz_from_telemetry() {
            Ok((hz, lead, eff)) => {
                println!("Calibrated {hz} Hz lead = {lead:.2} ms -> {}", eff.summary);
            }
            Err(e) => {
                eprintln!("{e}");
                process::exit(1);
            }
        }
    }

    if args.pred_status {
        println!("{}", pred::format_pred_status());
        return;
    }

    if args.stop_watch {
        let (ok, msgs) = stop_watcher_action();
        for m in msgs {
            println!("{m}");
        }
        process::exit(if ok { 0 } else { 1 });
    }

    if args.inject {
        let (ok, msgs) = inject_hook_action();
        for m in msgs {
            println!("{m}");
        }
        process::exit(if ok { 0 } else { 1 });
    }

    if args.restart_link_service {
        let (ok, msgs) = ops::restart_link_service_action();
        for m in msgs {
            println!("{m}");
        }
        process::exit(if ok { 0 } else { 1 });
    }

    if let Some(opt_w) = args.set_encode_width {
        let (ok, msgs) = ops::set_encode_width_action(opt_w);
        for m in msgs {
            println!("{m}");
        }
        if !ok {
            process::exit(1);
        }
    }

    if let Some(opt_r) = args.set_render_res {
        let (ok, msgs) = ops::set_render_resolution_action(opt_r);
        for m in msgs {
            println!("{m}");
        }
        if !ok {
            process::exit(1);
        }
    }

    if let Some(mbps) = args.set_bitrate {
        let (ok, msgs) = ops::set_bitrate_action(mbps);
        for m in msgs {
            println!("{m}");
        }
        if !ok {
            process::exit(1);
        }
    }

    if let Some(asw_on) = args.set_asw {
        let (ok, msgs) = ops::set_asw_action(asw_on);
        for m in msgs {
            println!("{m}");
        }
        if !ok {
            process::exit(1);
        }
    }

    if let Some(hz) = args.set_hz {
        let (ok, msgs) = set_hz_action(hz, args.adb.as_deref());
        for m in msgs {
            println!("{m}");
        }
        process::exit(if ok { 0 } else { 1 });
    }

    if args.reset_hz {
        let (ok, msgs) = reset_hz_action(args.adb.as_deref());
        for m in msgs {
            println!("{m}");
        }
        process::exit(if ok { 0 } else { 1 });
    }

    if args.status {
        println!("{}", format_status_report(&asar_path, args.adb.as_deref()));
        return;
    }

    if args.check_ui {
        let info = check_asar_status(&asar_path);
        println!("{}", serde_json::to_string_pretty(&info).unwrap_or_default());
        let ok = info.exists && info.unknown == 0;
        process::exit(if ok { 0 } else { 1 });
    }

    if args.diagnose {
        let diag = diagnose_latest_log();
        println!("{}", format_diagnose_report(&diag));
        return;
    }

    if args.export_log {
        let out_override = args.export_log_path.as_deref().map(std::path::Path::new);
        match logger::export_support_log(&asar_path, args.adb.as_deref(), out_override) {
            Ok(p) => {
                println!("Support log saved to: {}", p.display());
                return;
            }
            Err(e) => {
                eprintln!("{e}");
                process::exit(1);
            }
        }
    }

    if args.install {
        let (ok, msgs) = install_patch_for_target(
            &asar_path,
            args.adb.as_deref(),
            args.target,
            args.force,
            !args.no_restart,
        );
        for m in msgs {
            println!("{m}");
        }
        process::exit(if ok { 0 } else { 1 });
    }

    if args.remove {
        let (ok, msgs) = remove_patch_for_target(
            &asar_path,
            args.adb.as_deref(),
            args.target,
            !args.no_restart,
        );
        for m in msgs {
            println!("{m}");
        }
        process::exit(if ok { 0 } else { 1 });
    }

    if args.fix_launch {
        let (ok, msgs) = fix_link_wont_launch(!args.no_restart);
        for m in msgs {
            println!("{m}");
        }
        process::exit(if ok { 0 } else { 1 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_action_flags_cover_one_click_commands() {
        assert!(parse_args(&["--install".to_string()]).unwrap().has_any_action());
        assert!(parse_args(&["--remove".to_string()]).unwrap().has_any_action());
        assert!(parse_args(&["--reset".to_string()]).unwrap().remove);
        assert!(parse_args(&["--fix-launch".to_string()]).unwrap().has_any_action());
        assert!(!parse_args(&["--no-restart".to_string()]).unwrap().has_any_action());
        assert!(parse_args(&["--install".to_string(), "--remove".to_string()]).is_err());

        let exp_default = parse_args(&["--export-log".to_string()]).unwrap();
        assert!(exp_default.export_log);
        assert!(exp_default.export_log_path.is_none());
        assert!(exp_default.has_any_action());

        let exp_custom = parse_args(&["--export-log".to_string(), "out.txt".to_string()]).unwrap();
        assert!(exp_custom.export_log);
        assert_eq!(exp_custom.export_log_path.as_deref(), Some("out.txt"));

        let exp_before_flag = parse_args(&["--export-log".to_string(), "--status".to_string()]).unwrap();
        assert!(exp_before_flag.export_log);
        assert!(exp_before_flag.export_log_path.is_none());
        assert!(exp_before_flag.status);

        let q3_args = parse_args(&["--target".to_string(), "quest3".to_string(), "--install".to_string()]).unwrap();
        assert_eq!(q3_args.target, Some(TargetMode::Quest3));
        assert!(q3_args.install);
        assert!(parse_args(&["--target".to_string(), "quest2".to_string()]).is_err());

        assert!(parse_args(&["--inject".to_string()]).unwrap().has_any_action());
        assert!(parse_args(&["--watch".to_string()]).unwrap().has_any_action());
        assert!(parse_args(&["--stop-watch".to_string()]).unwrap().has_any_action());
        assert!(parse_args(&["--reset-hz".to_string()]).unwrap().has_any_action());
        assert_eq!(parse_args(&["--set-hz".to_string(), "207".to_string()]).unwrap().set_hz, Some(207));
        assert!(parse_args(&["--set-hz".to_string(), "300".to_string()]).is_err());

        let ui_meta = parse_args(&["--gui".to_string(), "--ui-mode".to_string(), "meta".to_string()]).unwrap();
        assert_eq!(ui_meta.ui_mode.as_deref(), Some("meta"));
        let ui_app = parse_args(&["--gui".to_string(), "--ui-mode".to_string(), "app".to_string(), "--advanced".to_string()]).unwrap();
        assert_eq!(ui_app.ui_mode.as_deref(), Some("app"));
        assert!(ui_app.advanced);
        assert!(parse_args(&["--ui-mode".to_string(), "bogus".to_string()]).is_err());
        assert_eq!(
            parse_args(&["--set-encode-width".to_string(), "3104".to_string()]).unwrap().set_encode_width,
            Some(Some(3104))
        );
        assert_eq!(
            parse_args(&["--set-encode-width".to_string(), "auto".to_string()]).unwrap().set_encode_width,
            Some(None)
        );
        assert_eq!(
            parse_args(&["--set-render-res".to_string(), "4128".to_string()]).unwrap().set_render_res,
            Some(Some(4128))
        );
        assert!(parse_args(&["--restart-link-service".to_string()]).unwrap().has_any_action());
    }
}
