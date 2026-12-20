mod adb;
mod asar;
mod capnp;
mod config;
mod diagnostics;
mod gui;
mod hook;
mod logger;
mod ops;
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
    detach_own_console_if_gui, disable_std_handle_inheritance, execute_elevated_ops_direct,
    ElevatedOps,
};

struct CliArgs {
    gui: bool,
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
    watch: bool,
    stop_watch: bool,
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
            || self.watch
            || self.stop_watch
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
        watch: false,
        stop_watch: false,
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
            "--watch" => args.watch = true,
            "--stop-watch" => args.stop_watch = true,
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
        "{APP_TITLE} v{APP_VERSION} - Universal one-click Meta Horizon Link unlocker (Quest 1, Quest Pro & Quest 3)

USAGE:
  UnLinked.exe [OPTIONS]

Launch without arguments to open the native desktop window with headset mode selection.
After installing, pick your refresh rate directly inside Meta Horizon Link -> Devices -> Graphics Preferences.

OPTIONS:
  -h, --help             Show this help message
  -V, --version          Print version
      --gui              Launch the native desktop window
      --target <MODE>    Select headset mode: quest1, questpro, or quest3
      --install          Install the Meta Horizon Link patch (and Quest 3 hook / Quest 1 & Pro timing module)
      --remove           Remove the patch, hook DLL, app.asar.bak restore, and overrides (also accepts --reset)
      --inject           Extract and inject ovr_timing_hook.dll into OVRServer_x64.exe (Quest 3 >120 Hz)
      --watch            Run elevated background watcher that auto-injects ovr_timing_hook.dll on OVRServer restarts
      --stop-watch       Stop the running auto-inject watcher
      --set-hz <HZ>      Set RefreshRate ({Q3_MIN_HZ}-{Q3_MAX_HZ}) and sync Quest 3 ADB props (auto scaling >207 Hz)
      --reset-hz         Clear RefreshRate override and reset Quest 3 ADB scaling props
      --fix-launch       Fix Meta Horizon Link failing to launch (clears RefreshRate and restarts OVRService)
      --status           Show patch, hook, OVRService, app.asar, and connected headset status
      --diagnose         Analyze latest OVRService log for bottlenecks and timing aborts
      --check-ui         Print JSON status for app.asar V2 patches
      --export-log [PATH] Export a full redacted support log (defaults to Desktop)
      --no-restart       Skip restarting OVRService
      --force            Bypass headset mode / boot / overclock safety checks during --install
      --asar <PATH>      Explicit path to app.asar
      --adb <PATH>       Explicit path to adb.exe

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
        print_help();
        return;
    }

    if args.version {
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
            println!("Nothing to apply: --no-restart and --force only modify --install, --remove, or --fix-launch.");
            println!("Run without flags to open the GUI, or pass --help for usage.");
            process::exit(2);
        }
        detach_own_console_if_gui();
        process::exit(launch_native_gui(&asar_path, args.adb.as_deref(), args.target));
    }

    if args.watch {
        hook::run_watch_loop();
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
    }
}
