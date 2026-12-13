mod adb;
mod asar;
mod capnp;
mod config;
mod diagnostics;
mod gui;
mod ops;
mod win32;

use std::env;
use std::fs;
use std::process;

use adb::{deploy_q1_timing_module, deploy_qpro_timing_module};
use asar::{check_asar_status, find_app_asar};
use config::{find_preset, APP_TITLE, APP_VERSION, PRESETS};
use diagnostics::{diagnose_latest_log, format_diagnose_report};
use ops::{
    apply_configuration, fix_link_wont_launch, format_status_report, reset_to_stock, ApplyRequest,
};
use gui::launch_native_gui;
use win32::{
    detach_own_console_if_gui, disable_std_handle_inheritance, execute_elevated_ops_direct,
    read_hkcu_remote_headset, ElevatedOps,
};

struct CliArgs {
    gui: bool,
    help: bool,
    version: bool,
    status: bool,
    diagnose: bool,
    check_ui: bool,
    list_presets: bool,
    fix_launch: bool,
    install_q1_module: bool,
    install_qpro_module: bool,
    preset: Option<String>,
    hz: Option<u32>,
    bitrate: Option<u32>,
    dbr: Option<u32>,
    dbr_max: Option<u32>,
    encode_width: Option<u32>,
    codec: Option<String>,
    slices: Option<u32>,
    ui_rates: Option<Vec<u32>>,
    disable_asw: bool,
    enable_asw: bool,
    patch_ui: bool,
    no_patch_ui: bool,
    revert_ui: bool,
    reset: bool,
    no_restart: bool,
    apply_adb: bool,
    adb_only: bool,
    allow_offline: bool,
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
            || self.status
            || self.diagnose
            || self.check_ui
            || self.list_presets
            || self.fix_launch
            || self.install_q1_module
            || self.install_qpro_module
            || self.preset.is_some()
            || self.hz.is_some()
            || self.bitrate.is_some()
            || self.dbr.is_some()
            || self.dbr_max.is_some()
            || self.encode_width.is_some()
            || self.codec.is_some()
            || self.slices.is_some()
            || self.ui_rates.is_some()
            || self.disable_asw
            || self.enable_asw
            || self.apply_adb
            || self.adb_only
            || self.patch_ui
            || self.revert_ui
            || self.reset
    }
}

fn parse_u32_flag(flag: &str, val: Option<String>) -> Result<u32, String> {
    let s = val.ok_or_else(|| format!("Option {flag} requires a numeric value."))?;
    s.trim()
        .parse::<u32>()
        .map_err(|_| format!("Invalid integer for {flag}: '{s}'"))
}

fn parse_str_flag(flag: &str, val: Option<String>) -> Result<String, String> {
    val.ok_or_else(|| format!("Option {flag} requires a value."))
}

fn parse_args(raw: &[String]) -> Result<CliArgs, String> {
    let mut args = CliArgs {
        gui: false,
        help: false,
        version: false,
        status: false,
        diagnose: false,
        check_ui: false,
        list_presets: false,
        fix_launch: false,
        install_q1_module: false,
        install_qpro_module: false,
        preset: None,
        hz: None,
        bitrate: None,
        dbr: None,
        dbr_max: None,
        encode_width: None,
        codec: None,
        slices: None,
        ui_rates: None,
        disable_asw: false,
        enable_asw: false,
        patch_ui: false,
        no_patch_ui: false,
        revert_ui: false,
        reset: false,
        no_restart: false,
        apply_adb: false,
        adb_only: false,
        allow_offline: false,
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
            "--status" => args.status = true,
            "--diagnose" => args.diagnose = true,
            "--check-ui" => args.check_ui = true,
            "--list-presets" => args.list_presets = true,
            "--fix-launch" => args.fix_launch = true,
            "--install-q1-module" => args.install_q1_module = true,
            "--install-qpro-module" => args.install_qpro_module = true,
            "--disable-asw" => args.disable_asw = true,
            "--enable-asw" => args.enable_asw = true,
            "--patch-ui" => args.patch_ui = true,
            "--no-patch-ui" => args.no_patch_ui = true,
            "--revert-ui" => args.revert_ui = true,
            "--reset" => args.reset = true,
            "--no-restart" => args.no_restart = true,
            "--apply-adb" => args.apply_adb = true,
            "--adb-only" => args.adb_only = true,
            "--allow-offline" => args.allow_offline = true,
            "--force" => args.force = true,
            "--preset" => {
                let v = parse_str_flag("--preset", next())?;
                if find_preset(&v).is_none() {
                    return Err(format!("Unknown preset '{v}'. Run --list-presets to inspect available profiles."));
                }
                args.preset = Some(v);
                i += 1;
            }
            "--hz" => {
                args.hz = Some(parse_u32_flag("--hz", next())?);
                i += 1;
            }
            "--bitrate" => {
                args.bitrate = Some(parse_u32_flag("--bitrate", next())?);
                i += 1;
            }
            "--dbr" => {
                args.dbr = Some(parse_u32_flag("--dbr", next())?);
                i += 1;
            }
            "--dbr-max" => {
                args.dbr_max = Some(parse_u32_flag("--dbr-max", next())?);
                i += 1;
            }
            "--encode-width" => {
                args.encode_width = Some(parse_u32_flag("--encode-width", next())?);
                i += 1;
            }
            "--codec" => {
                let c = parse_str_flag("--codec", next())?.to_ascii_lowercase();
                if c != "avc" && c != "hevc" {
                    return Err("Invalid --codec: expected 'avc' or 'hevc'.".to_string());
                }
                args.codec = Some(c);
                i += 1;
            }
            "--slices" => {
                let s = parse_u32_flag("--slices", next())?;
                if !(1..=5).contains(&s) {
                    return Err("Invalid --slices: expected 1..5.".to_string());
                }
                args.slices = Some(s);
                i += 1;
            }
            "--ui-rates" => {
                let s = parse_str_flag("--ui-rates", next())?;
                let mut parsed = Vec::new();
                for part in s.split(',') {
                    let t = part.trim();
                    if t.is_empty() {
                        continue;
                    }
                    let n = t
                        .parse::<u32>()
                        .map_err(|_| format!("Invalid refresh rate '{t}' in --ui-rates"))?;
                    parsed.push(n);
                }
                args.ui_rates = Some(parsed);
                i += 1;
            }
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

    if args.disable_asw && args.enable_asw {
        return Err("Options --disable-asw and --enable-asw are mutually exclusive.".to_string());
    }

    Ok(args)
}

fn print_help() {
    println!(
        "{APP_TITLE} v{APP_VERSION} - Meta Horizon Link custom refresh rate tool (Quest 1 & Quest Pro)

USAGE:
  UnLinked.exe [OPTIONS]

Launch without arguments to open the desktop UI.

GENERAL:
  -h, --help                 Show this help message
  -V, --version              Print version
      --gui                  Launch desktop UI explicitly
      --status               Show registry, app.asar V2, OVRService, and ADB status
      --diagnose             Analyze latest OVRService log for bottlenecks and timing errors
      --check-ui             Print JSON status for app.asar V2 patches
      --list-presets         List built-in Quest 1 and Quest Pro presets
      --fix-launch           1-click fix when Meta Horizon Link won't launch (clears RefreshRate & restarts OVRService)
      --install-q1-module    Push and install Quest 1 timing module (q1_link_104hz.zip) over ADB
      --install-qpro-module  Generate and install Quest Pro timing module (qpro_link_oc.zip) over ADB

CONFIGURATION:
      --preset <KEY>         Apply a built-in preset
      --hz <60..180>         Target refresh rate in Hz
      --bitrate <MBPS>       Fixed bitrate in Mbps
      --dbr <0|1>            Dynamic Bitrate toggle
      --dbr-max <MBPS>       Dynamic Bitrate cap (0 = disabled)
      --encode-width <PX>    EncodeWidth in pixels (multiple of 16; 0 = auto)
      --codec <avc|hevc>     Video encoder codec
      --slices <1..5>        Encoder slice count
      --ui-rates <CSV>       Comma-separated refresh rates to expose in Horizon Client UI
      --disable-asw          Set HKLM\\Software\\Oculus\\AswDisabled = 1
      --enable-asw           Set HKLM\\Software\\Oculus\\AswDisabled = 0
      --apply-adb            Push refresh rate properties over ADB (default when applying)
      --adb-only             Push refresh rate over ADB without changing PC Link registry
      --patch-ui             Apply V2 patch to app.asar and write UI hook
      --no-patch-ui          Skip patching app.asar
      --revert-ui            Restore app.asar.bak and remove UI hook
      --reset                Remove custom RemoteHeadset registry overrides
      --no-restart           Skip restarting OVRService
      --allow-offline        Apply PC settings without requiring an ADB headset connection
      --force                Bypass Quest 1 retimed boot / timing module safety check
      --asar <PATH>          Explicit path to app.asar
      --adb <PATH>           Explicit path to adb.exe"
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
        let code = match fs::read_to_string(ops_path)
            .map_err(|e| format!("Failed to read elevated task file: {e}"))
            .and_then(|s| serde_json::from_str::<ElevatedOps>(&s).map_err(|e| format!("Invalid elevated task JSON: {e}")))
        {
            Ok(ops) => {
                let res = execute_elevated_ops_direct(&ops);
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

    if args.list_presets {
        for pr in PRESETS {
            println!("{:<16} | {} | {}", pr.key, pr.label, pr.description);
        }
        return;
    }

    if args.gui || !args.has_any_action() {
        if !args.gui && (args.no_patch_ui || args.no_restart) {
            println!("Nothing to apply: --no-patch-ui and --no-restart only modify another action.");
            println!("Add --hz, --preset, --dbr or another setting, or run without flags to open the GUI.");
            process::exit(2);
        }
        detach_own_console_if_gui();
        process::exit(launch_native_gui(&asar_path, args.adb.as_deref()));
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

    if args.fix_launch {
        let (ok, msgs) = fix_link_wont_launch(!args.no_restart);
        for m in msgs {
            println!("{m}");
        }
        process::exit(if ok { 0 } else { 1 });
    }

    if args.install_q1_module {
        match deploy_q1_timing_module(args.adb.as_deref()) {
            Ok(msg) => {
                println!("{msg}");
                process::exit(0);
            }
            Err(err) => {
                eprintln!("{err}");
                process::exit(1);
            }
        }
    }

    if args.install_qpro_module {
        match deploy_qpro_timing_module(args.adb.as_deref()) {
            Ok(msg) => {
                println!("{msg}");
                process::exit(0);
            }
            Err(err) => {
                eprintln!("{err}");
                process::exit(1);
            }
        }
    }

    if args.reset {
        let asw = if args.disable_asw { 1 } else { 0 };
        let (ok, msgs) = reset_to_stock(args.revert_ui, !args.no_restart, asw, &asar_path);
        for m in msgs {
            println!("{m}");
        }
        process::exit(if ok { 0 } else { 1 });
    }

    if args.revert_ui && args.hz.is_none() && args.preset.is_none() && !args.apply_adb && !args.adb_only {
        let ops = ElevatedOps {
            asar_action: Some("revert".to_string()),
            asar_path: Some(asar_path.to_string_lossy().to_string()),
            restart_service: !args.no_restart,
            ..Default::default()
        };
        match win32::run_elevated_ops(&ops) {
            Ok(msgs) => {
                asar::remove_ui_hook_files();
                for m in msgs {
                    println!("{m}");
                }
                process::exit(0);
            }
            Err(err) => {
                eprintln!("{err}");
                process::exit(1);
            }
        }
    }

    let pr = args.preset.as_deref().and_then(find_preset);
    let current = read_hkcu_remote_headset();

    let hz = args.hz.or_else(|| pr.and_then(|p| p.hz)).or(current.refresh_rate);
    let bitrate = args.bitrate.or_else(|| pr.and_then(|p| p.bitrate)).or(current.bitrate_mbps);
    let dbr = args.dbr.or_else(|| pr.and_then(|p| p.dbr)).or(current.dbr);
    let dbr_max = args.dbr_max.or_else(|| pr.and_then(|p| p.dbr_max)).or(current.dbr_max);
    let encode_width = args.encode_width.or_else(|| pr.and_then(|p| p.encode_width)).or(current.encode_width);
    let hevc = match args.codec.as_deref() {
        Some("hevc") => Some(1),
        Some("avc") => Some(0),
        _ => pr.and_then(|p| p.hevc).or(current.hevc),
    };
    let num_slices = args.slices.or_else(|| pr.and_then(|p| p.num_slices)).or(current.num_slices);
    let asw_disabled = if args.disable_asw {
        Some(1)
    } else if args.enable_asw {
        Some(0)
    } else {
        pr.and_then(|p| p.asw_disabled)
    };

    let ui_rates = args
        .ui_rates
        .clone()
        .or_else(|| pr.filter(|p| !p.ui_rates.is_empty()).map(|p| p.ui_rates.to_vec()));

    let should_patch_ui = if args.no_patch_ui {
        false
    } else {
        args.patch_ui || pr.and_then(|p| p.hz).is_some()
    };

    let req = ApplyRequest {
        hz,
        bitrate,
        dbr,
        dbr_max,
        encode_width,
        hevc,
        num_slices,
        asw_disabled,
        patch_ui: should_patch_ui,
        apply_adb: args.apply_adb || args.adb_only || pr.and_then(|p| p.hz).is_some(),
        restart_service: !args.no_restart,
        ui_rates,
        headset_family: pr.map(|p| p.headset_family.to_string()),
        allow_offline: args.allow_offline,
        force: args.force,
        adb_only: args.adb_only,
    };

    let (ok, msgs) = apply_configuration(req, &asar_path, args.adb.as_deref());
    for m in msgs {
        println!("{m}");
    }
    process::exit(if ok { 0 } else { 1 });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_action_flags_include_dbr_and_ui_rates() {
        let a = parse_args(&["--dbr".to_string(), "1".to_string()]).unwrap();
        assert!(a.has_any_action());
        let b = parse_args(&["--ui-rates".to_string(), "90,104".to_string()]).unwrap();
        assert!(b.has_any_action());
        let c = parse_args(&["--fix-launch".to_string()]).unwrap();
        assert!(c.has_any_action());
    }
}
