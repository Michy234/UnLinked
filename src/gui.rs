use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontId, Layout, Pos2, Rect, RichText, Sense,
    Shape, Stroke, TextureHandle, Vec2,
};
use std::cell::Cell;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::adb::{AdbStatus, Quest1BootKind};
use crate::asar::{
    read_ui_hook_config, save_ui_mode_preference, sync_unlinked_exe_path_if_installed,
};
use crate::config::{
    TargetMode, APP_TITLE, ICON_DARK_PNG, ICON_LIGHT_PNG, MONTEREY_CLUB_NAME, Q1_DISCORD_CHANNEL,
    Q1_DISCORD_URL, QPRO_OC_URL, QUEST1_PNG, QUEST3_PNG, QUESTPRO_PNG, QUESTSTACK_REPO_URL,
    REPO_URL,
};
use crate::diagnostics::{diagnose_latest_log, DiagnoseReport};
use crate::hook::is_watcher_running;
use crate::logger::export_support_log;
use crate::ops::{
    download_adb_action, download_and_launch_queststack_action, ensure_forced_five_slices,
    fix_link_wont_launch, get_full_status, inject_hook_action, install_headset_timing_module,
    install_patch_for_target, install_patch_for_target_with_q1_hz, is_q1_root_missing,
    query_asw_enabled, quest3_render_height_for_width, remove_patch_for_target,
    restart_link_service_action, set_asw_action, set_bitrate_action, set_encode_width_action,
    set_hz_action, set_render_resolution_action, start_watcher_action, stop_watcher_action,
    validate_q1_boot_for_target_hz, FullStatus, BITRATE_DEFAULT_MBPS, BITRATE_MAX_MBPS,
    BITRATE_MIN_MBPS, Q3_ENCODE_WIDTH_DEFAULT, Q3_RENDER_WIDTH_MAX, Q3_RENDER_WIDTH_MIN,
    Q3_RENDER_WIDTH_NATIVE, Q3_SAFE_HZ_CEILING,
};
use crate::pred::{
    self, ClientTelemetry, PredConfig, PredPreset, MAX_OFFSET_MS, MIN_OFFSET_MS,
};
use crate::updater::{
    self, DownloadProgress, UpdateInfo,
};
use crate::win32::{
    is_windows_light_theme, open_url_in_browser, read_hkcu_remote_headset, reveal_file_in_explorer,
};

// --- Google Material You (Material Design 3) Dynamic Dark/Light Palette (Seed: Periwinkle Indigo) ---
#[derive(Clone, Copy)]
struct M3Palette {
    is_light: bool,
    bg: Color32,
    surf_low: Color32,
    surf: Color32,
    surf_hi: Color32,
    surf_max: Color32,
    primary: Color32,
    primary_hi: Color32,
    on_prim: Color32,
    prim_ctr: Color32,
    prim_ctr_hi: Color32,
    on_pctr: Color32,
    sec_ctr: Color32,
    on_sctr: Color32,
    tert_ctr: Color32,
    on_tctr: Color32,
    warn_ctr: Color32,
    on_wctr: Color32,
    err_ctr: Color32,
    on_ectr: Color32,
    text: Color32,
    text_var: Color32,
    outline: Color32,
    badge_red: Color32,
    hover_tint: Color32,
    well_selected_hi: Color32,
}

const M3_DARK: M3Palette = M3Palette {
    is_light: false,
    bg: Color32::from_rgb(0x11, 0x13, 0x18),
    surf_low: Color32::from_rgb(0x19, 0x1c, 0x22),
    surf: Color32::from_rgb(0x1d, 0x20, 0x27),
    surf_hi: Color32::from_rgb(0x27, 0x2b, 0x33),
    surf_max: Color32::from_rgb(0x32, 0x36, 0x40),
    primary: Color32::from_rgb(0xab, 0xc7, 0xff),
    primary_hi: Color32::from_rgb(0xc4, 0xd9, 0xff),
    on_prim: Color32::from_rgb(0x0b, 0x2f, 0x60),
    prim_ctr: Color32::from_rgb(0x24, 0x46, 0x78),
    prim_ctr_hi: Color32::from_rgb(0x31, 0x58, 0x92),
    on_pctr: Color32::from_rgb(0xd7, 0xe3, 0xff),
    sec_ctr: Color32::from_rgb(0x3c, 0x47, 0x5a),
    on_sctr: Color32::from_rgb(0xda, 0xe2, 0xf7),
    tert_ctr: Color32::from_rgb(0x33, 0x50, 0x43),
    on_tctr: Color32::from_rgb(0xb8, 0xf1, 0xd4),
    warn_ctr: Color32::from_rgb(0x53, 0x3f, 0x1b),
    on_wctr: Color32::from_rgb(0xff, 0xde, 0xa8),
    err_ctr: Color32::from_rgb(0x5d, 0x2f, 0x2b),
    on_ectr: Color32::from_rgb(0xff, 0xda, 0xd4),
    text: Color32::from_rgb(0xe2, 0xe2, 0xe9),
    text_var: Color32::from_rgb(0xb8, 0xbd, 0xca),
    outline: Color32::from_rgb(0x43, 0x47, 0x52),
    badge_red: Color32::from_rgb(0xff, 0xb4, 0xab),
    hover_tint: Color32::WHITE,
    well_selected_hi: Color32::from_rgb(0x3a, 0x67, 0xa8),
};

const M3_LIGHT: M3Palette = M3Palette {
    is_light: true,
    bg: Color32::from_rgb(0xf8, 0xf9, 0xfd),
    surf_low: Color32::from_rgb(0xf0, 0xf2, 0xf9),
    surf: Color32::from_rgb(0xe9, 0xec, 0xf5),
    surf_hi: Color32::from_rgb(0xdf, 0xe4, 0xf0),
    surf_max: Color32::from_rgb(0xd3, 0xda, 0xe9),
    primary: Color32::from_rgb(0x2f, 0x5c, 0xa8),
    primary_hi: Color32::from_rgb(0x24, 0x4a, 0x8d),
    on_prim: Color32::WHITE,
    prim_ctr: Color32::from_rgb(0xd7, 0xe3, 0xff),
    prim_ctr_hi: Color32::from_rgb(0xc4, 0xd7, 0xff),
    on_pctr: Color32::from_rgb(0x0a, 0x24, 0x50),
    sec_ctr: Color32::from_rgb(0xdc, 0xe2, 0xf0),
    on_sctr: Color32::from_rgb(0x1b, 0x26, 0x38),
    tert_ctr: Color32::from_rgb(0xc8, 0xf1, 0xda),
    on_tctr: Color32::from_rgb(0x0b, 0x38, 0x24),
    warn_ctr: Color32::from_rgb(0xff, 0xe2, 0xa8),
    on_wctr: Color32::from_rgb(0x47, 0x2f, 0x00),
    err_ctr: Color32::from_rgb(0xff, 0xda, 0xd6),
    on_ectr: Color32::from_rgb(0x5c, 0x18, 0x14),
    text: Color32::from_rgb(0x1a, 0x1c, 0x22),
    text_var: Color32::from_rgb(0x4a, 0x4f, 0x5e),
    outline: Color32::from_rgb(0x7a, 0x80, 0x90),
    badge_red: Color32::from_rgb(0xba, 0x1a, 0x1a),
    hover_tint: Color32::BLACK,
    well_selected_hi: Color32::from_rgb(0xb4, 0xcc, 0xff),
};

thread_local! {
    static CURRENT_LIGHT: Cell<bool> = const { Cell::new(false) };
}

fn pal() -> M3Palette {
    CURRENT_LIGHT.with(|c| if c.get() { M3_LIGHT } else { M3_DARK })
}

fn set_palette_light(light: bool) {
    CURRENT_LIGHT.with(|c| c.set(light));
}

fn icon_bytes_for_theme(light: bool) -> &'static [u8] {
    if light {
        ICON_LIGHT_PNG
    } else {
        ICON_DARK_PNG
    }
}

const WIN_W: f32 = 940.0;
const WIN_H: f32 = 592.0;
const MIN_W: f32 = 820.0;
const MIN_H: f32 = 520.0;
const RAIL_W: f32 = 90.0;

// --- Material Design 3 Motion Curves ---
fn clamp01(t: f32) -> f32 {
    t.clamp(0.0, 1.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = clamp01(t);
    Color32::from_rgba_unmultiplied(
        lerp(a.r() as f32, b.r() as f32, t).round() as u8,
        lerp(a.g() as f32, b.g() as f32, t).round() as u8,
        lerp(a.b() as f32, b.b() as f32, t).round() as u8,
        lerp(a.a() as f32, b.a() as f32, t).round() as u8,
    )
}

fn with_alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (c.a() as f32 * clamp01(a)) as u8)
}

fn m3_decel(t: f32) -> f32 {
    let t = clamp01(t);
    1.0 - (1.0 - t).powf(4.0)
}

fn m3_spring(t: f32) -> f32 {
    let t = clamp01(t);
    if t >= 1.0 {
        return 1.0;
    }
    1.0 - (-7.8 * t).exp() * (10.5 * t).cos()
}

// --- Public / Shared Types ---
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UiControlMode {
    MetaLink,
    UnLinkedApp,
}

impl UiControlMode {
    fn from_str_opt(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "meta" | "link" | "in_meta_link" => Some(Self::MetaLink),
            "app" | "unlinked" | "unlinked_app" => Some(Self::UnLinkedApp),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::MetaLink => "meta",
            Self::UnLinkedApp => "app",
        }
    }
}

fn resolve_initial_ui_mode(
    cli_ui_mode: Option<&str>,
    _initial_mode: Option<TargetMode>,
    initial_advanced: bool,
) -> Option<UiControlMode> {
    if let Some(m) = cli_ui_mode {
        if let Some(parsed) = UiControlMode::from_str_opt(m) {
            return Some(parsed);
        }
    }
    if initial_advanced {
        return Some(UiControlMode::UnLinkedApp);
    }
    let saved = read_ui_hook_config()
        .ui_mode
        .as_deref()
        .and_then(UiControlMode::from_str_opt);
    Some(saved.unwrap_or(UiControlMode::MetaLink))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallGate {
    pub allowed: bool,
    pub reason: String,
}

pub fn evaluate_install_gate(adb: Option<&AdbStatus>) -> InstallGate {
    evaluate_install_gate_for_mode(adb, None)
}

pub fn evaluate_install_gate_for_mode(
    adb: Option<&AdbStatus>,
    mode: Option<TargetMode>,
) -> InstallGate {
    let Some(adb) = adb else {
        return InstallGate {
            allowed: false,
            reason: "Checking USB headset...".to_string(),
        };
    };
    if !adb.connected {
        return InstallGate {
            allowed: true,
            reason: String::new(),
        };
    }
    if !adb.supported {
        return InstallGate {
            allowed: false,
            reason: adb
                .unsupported_reason
                .clone()
                .unwrap_or_else(|| "Unsupported headset connected.".to_string()),
        };
    }
    let dev_code = adb.device_code.as_deref().unwrap_or("");
    if let Some(selected) = mode {
        if TargetMode::from_device_code(dev_code) != Some(selected) {
            return InstallGate {
                allowed: false,
                reason: format!(
                    "Connected headset is {} ({dev_code}), not {}.",
                    adb.device_name.as_deref().unwrap_or(dev_code),
                    selected.display_name()
                ),
            };
        }
    }
    match dev_code {
        "monterey" => {
            if adb.retimed_boot_detected == Some(false) {
                return InstallGate {
                    allowed: false,
                    reason: format!(
                        "Stock Quest 1 boot image (72 Hz max). Get the 90/104 Hz patch in {Q1_DISCORD_CHANNEL}: {Q1_DISCORD_URL}"
                    ),
                };
            }
            InstallGate {
                allowed: true,
                reason: String::new(),
            }
        }
        "seacliff" => {
            let panel_max = adb.panel_max_fps.unwrap_or(90);
            if adb.oc_module.is_none() && panel_max <= 90 {
                return InstallGate {
                    allowed: false,
                    reason: format!(
                        "Stock Quest Pro ({panel_max} Hz max). Install CreoleVR/quest-pro-display-overclock first: {QPRO_OC_URL}"
                    ),
                };
            }
            InstallGate {
                allowed: true,
                reason: String::new(),
            }
        }
        "eureka" => InstallGate {
            allowed: true,
            reason: String::new(),
        },
        _ => InstallGate {
            allowed: false,
            reason: "Unsupported headset connected.".to_string(),
        },
    }
}

pub fn decode_png_rgba(bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("PNG decode error: {e}"))?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("PNG frame error: {e}"))?;
    let raw = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => raw.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for c in raw.chunks_exact(3) {
                out.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for c in raw.chunks_exact(2) {
                out.extend_from_slice(&[c[0], c[0], c[0], c[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for &g in raw {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        other => return Err(format!("Unsupported PNG color type: {other:?}")),
    };
    Ok((rgba, info.width, info.height))
}

fn load_tex(ctx: &egui::Context, name: &str, bytes: &[u8]) -> Option<TextureHandle> {
    let (rgba, w, h) = decode_png_rgba(bytes).ok()?;
    let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
    Some(ctx.load_texture(name, img, egui::TextureOptions::LINEAR))
}

// --- Navigation & Background Events ---
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Devices,
    Updates,
    Credits,
    Options,
}

impl NavTab {
    fn index(self) -> usize {
        match self {
            NavTab::Devices => 0,
            NavTab::Updates => 1,
            NavTab::Credits => 2,
            NavTab::Options => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Q3AutoStage {
    Idle,
    RunningPatch,
    RunningHook,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BusyKind {
    Idle,
    InitialCheck,
    Refreshing,
    Action { label: String },
    Diagnosing,
    ExportingLog,
    CheckingUpdate,
    DownloadingUpdate,
}

#[derive(Debug, Clone)]
struct ToastNotice {
    ok: bool,
    text: String,
    created: Instant,
}

#[derive(Debug, Clone)]
struct Ripple {
    id: egui::Id,
    pos: Pos2,
    start: Instant,
}

enum BgEvent {
    StatusReady(FullStatus),
    ActionFinished {
        title: String,
        ok: bool,
        logs: Vec<String>,
        status: FullStatus,
    },
    Q3AutoPatchDone {
        ok: bool,
        logs: Vec<String>,
        status: FullStatus,
    },
    Q3AutoHookDone {
        ok: bool,
        logs: Vec<String>,
        status: FullStatus,
    },
    DiagnoseReady(DiagnoseReport),
    ExportFinished(Result<PathBuf, String>),
    UpdateChecked(Result<UpdateInfo, String>),
    UpdateDownloaded(Result<PathBuf, String>),
}

pub struct UnLinkedApp {
    asar_path: PathBuf,
    adb_path: Option<String>,
    adb_auto_download_tried: bool,

    // Navigation & Material 3 Motion State
    active_tab: NavTab,
    tab_switch_at: Instant,
    rail_pill_from_idx: usize,
    rail_pill_at: Instant,
    app_start_at: Instant,
    ripple: Option<Ripple>,
    selected_mode: Option<TargetMode>,
    show_diagnostics_view: bool,

    // UI Control Mode (default: inside Meta Horizon Link)
    ui_mode: UiControlMode,
    in_app_switch_anim: f32,

    // Quest 3 Automated Wizard State
    q3_auto_stage: Q3AutoStage,
    q3_auto_started_for_visit: bool,
    q3_auto_error: Option<String>,
    q3_stage_changed_at: Instant,
    q3_show_in_app_panel: bool,
    q3_watcher_prompt_dismissed: bool,

    // Quest 1 Boot-Image Guard State
    q1_selected_hz: u32,
    q1_seg_from: f32,
    q1_seg_to: f32,
    q1_seg_at: Instant,

    // Background & Status
    tx: Sender<BgEvent>,
    rx: Receiver<BgEvent>,
    busy: BusyKind,
    status: Option<FullStatus>,
    diag: Option<DiagnoseReport>,
    tech_log: String,
    toast: Option<ToastNotice>,

    // OTA Updater
    update_info: Option<UpdateInfo>,
    update_error: Option<String>,
    update_progress: Option<DownloadProgress>,
    update_ready_path: Option<PathBuf>,
    update_checked_auto: bool,

    // Assets & System Theme
    is_light: bool,
    last_theme_poll: Instant,
    icon_dark_tex: Option<TextureHandle>,
    icon_light_tex: Option<TextureHandle>,
    q1_tex: Option<TextureHandle>,
    qpro_tex: Option<TextureHandle>,
    q3_tex: Option<TextureHandle>,

    // Optional In-App Quest 3 Tuning State
    custom_hz_input: String,
    app_width_auto: bool,
    app_width: u32,
    encode_width_opt: Option<u32>,
    bitrate_mbps: u32,
    asw_enabled: bool,
    pred_cfg: PredConfig,
    pred_active_hz: u32,
    pred_telemetry: Vec<ClientTelemetry>,
    pred_last_poll: Instant,
    pred_gui_stop: Arc<AtomicBool>,
    pred_gui_thread: Option<thread::JoinHandle<()>>,
}

impl Drop for UnLinkedApp {
    fn drop(&mut self) {
        self.pred_gui_stop.store(true, Ordering::Release);
        if let Some(handle) = self.pred_gui_thread.take() {
            let _ = handle.join();
        }
        if !is_watcher_running() {
            pred::signal_shutdown_event();
            thread::sleep(Duration::from_millis(700));
        }
    }
}

impl UnLinkedApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        asar_path: PathBuf,
        adb_path: Option<String>,
        initial_mode: Option<TargetMode>,
        initial_advanced: bool,
        initial_ui_mode: Option<&str>,
    ) -> Self {
        let is_light = is_windows_light_theme();
        set_palette_light(is_light);
        apply_material_you_style(&cc.egui_ctx, is_light);
        sync_unlinked_exe_path_if_installed();
        let ui_mode = resolve_initial_ui_mode(initial_ui_mode, initial_mode, initial_advanced)
            .unwrap_or(UiControlMode::MetaLink);

        let icon_dark_tex = load_tex(&cc.egui_ctx, "m3-icon-dark", ICON_DARK_PNG);
        let icon_light_tex = load_tex(&cc.egui_ctx, "m3-icon-light", ICON_LIGHT_PNG);
        let q1_tex = load_tex(&cc.egui_ctx, "m3-q1", QUEST1_PNG);
        let qpro_tex = load_tex(&cc.egui_ctx, "m3-qpro", QUESTPRO_PNG);
        let q3_tex = load_tex(&cc.egui_ctx, "m3-q3", QUEST3_PNG);

        let reg = read_hkcu_remote_headset();
        let app_width_auto = reg.app_width.is_none() || reg.app_width == Some(0);
        let app_width = reg
            .app_width
            .filter(|&w| w > 0)
            .unwrap_or(Q3_RENDER_WIDTH_NATIVE)
            .clamp(Q3_RENDER_WIDTH_MIN, Q3_RENDER_WIDTH_MAX);
        let encode_width_opt = match reg.encode_width {
            None => Some(Q3_ENCODE_WIDTH_DEFAULT),
            Some(0) => None,
            Some(w) => Some(w),
        };
        let bitrate_mbps = reg
            .bitrate_mbps
            .filter(|&b| b > 0)
            .unwrap_or(BITRATE_DEFAULT_MBPS)
            .clamp(BITRATE_MIN_MBPS, BITRATE_MAX_MBPS);
        let asw_enabled = query_asw_enabled();

        let pred_cfg = pred::load_pred_config();
        let pred_active_hz = pred::active_link_hz();
        let _ = pred::save_and_sync_pred_config(&pred_cfg, Some(pred_active_hz));

        let pred_gui_stop = Arc::new(AtomicBool::new(false));
        let stop_clone = pred_gui_stop.clone();
        let pred_gui_thread = Some(thread::spawn(move || {
            let (h_ev, h_map, view) = pred::create_ipc_handles();
            let mut pw = pred::PredWatcher::new().ok();
            while !stop_clone.load(Ordering::Acquire) {
                if let Some(ref mut w) = pw {
                    w.step();
                } else {
                    pw = pred::PredWatcher::new().ok();
                }
                thread::sleep(Duration::from_millis(50));
            }
            pred::unmap_shared_state(view);
            unsafe {
                if !h_map.is_null() {
                    windows_sys::Win32::Foundation::CloseHandle(h_map);
                }
                if !h_ev.is_null() {
                    windows_sys::Win32::Foundation::CloseHandle(h_ev);
                }
            }
        }));

        let (tx, rx) = mpsc::channel();
        let now = Instant::now();
        let mut app = Self {
            asar_path,
            adb_path,
            adb_auto_download_tried: false,
            active_tab: NavTab::Devices,
            tab_switch_at: now,
            rail_pill_from_idx: 0,
            rail_pill_at: now - Duration::from_secs(5),
            app_start_at: now,
            ripple: None,
            selected_mode: initial_mode,
            show_diagnostics_view: false,
            ui_mode,
            in_app_switch_anim: if ui_mode == UiControlMode::UnLinkedApp {
                1.0
            } else {
                0.0
            },
            q3_auto_stage: Q3AutoStage::Idle,
            q3_auto_started_for_visit: false,
            q3_auto_error: None,
            q3_stage_changed_at: now,
            q3_show_in_app_panel: initial_advanced && ui_mode == UiControlMode::UnLinkedApp,
            q3_watcher_prompt_dismissed: false,
            q1_selected_hz: 90,
            q1_seg_from: 0.0,
            q1_seg_to: 0.0,
            q1_seg_at: now - Duration::from_secs(5),
            tx,
            rx,
            busy: BusyKind::Idle,
            status: None,
            diag: None,
            tech_log: "Ready.".to_string(),
            toast: None,
            update_info: None,
            update_error: None,
            update_progress: None,
            update_ready_path: None,
            update_checked_auto: false,
            is_light,
            last_theme_poll: now,
            icon_dark_tex,
            icon_light_tex,
            q1_tex,
            qpro_tex,
            q3_tex,
            custom_hz_input: pred_active_hz.to_string(),
            app_width_auto,
            app_width,
            encode_width_opt,
            bitrate_mbps,
            asw_enabled,
            pred_cfg,
            pred_active_hz,
            pred_telemetry: Vec::new(),
            pred_last_poll: now - Duration::from_secs(10),
            pred_gui_stop,
            pred_gui_thread,
        };
        app.spawn_refresh_status(&cc.egui_ctx);
        app.spawn_check_update(&cc.egui_ctx, true);
        app
    }

    fn headset_tex(&self, mode: TargetMode) -> Option<&TextureHandle> {
        match mode {
            TargetMode::Quest1 => self.q1_tex.as_ref(),
            TargetMode::QuestPro => self.qpro_tex.as_ref(),
            TargetMode::Quest3 => self.q3_tex.as_ref(),
        }
    }

    fn is_busy(&self) -> bool {
        !matches!(
            self.busy,
            BusyKind::Idle | BusyKind::CheckingUpdate | BusyKind::DownloadingUpdate
        )
    }

    fn append_log(&mut self, lines: &[String]) {
        if lines.is_empty() {
            return;
        }
        let joined = lines.join("\n");
        if self.tech_log == "Ready." {
            self.tech_log = joined;
        } else {
            self.tech_log = format!("{joined}\n{}", self.tech_log);
        }
    }

    fn show_toast(&mut self, ok: bool, text: impl Into<String>) {
        self.toast = Some(ToastNotice {
            ok,
            text: text.into(),
            created: Instant::now(),
        });
    }

    fn switch_tab(&mut self, tab: NavTab) {
        if self.active_tab == tab {
            if tab == NavTab::Devices {
                self.selected_mode = None;
                self.show_diagnostics_view = false;
                self.q3_auto_started_for_visit = false;
                self.q3_auto_error = None;
                self.q3_show_in_app_panel = false;
            }
            return;
        }
        self.rail_pill_from_idx = self.active_tab.index();
        self.rail_pill_at = Instant::now();
        self.active_tab = tab;
        self.tab_switch_at = Instant::now();
        if tab != NavTab::Options {
            self.show_diagnostics_view = false;
        }
    }

    fn select_headset(&mut self, ctx: &egui::Context, mode: TargetMode) {
        self.selected_mode = Some(mode);
        self.active_tab = NavTab::Devices;
        self.tab_switch_at = Instant::now();
        self.q3_auto_error = None;
        self.q3_auto_started_for_visit = false;
        self.q3_show_in_app_panel = false;
        self.q3_watcher_prompt_dismissed = false;
        if mode == TargetMode::Quest3 {
            let _ = ensure_forced_five_slices();
            self.maybe_start_q3_auto_setup(ctx);
        } else if mode == TargetMode::Quest1 {
            if let Some(st) = &self.status {
                if st.adb.q1_boot_kind == Quest1BootKind::Hz104 {
                    self.q1_selected_hz = 104;
                    self.q1_seg_from = 1.0;
                    self.q1_seg_to = 1.0;
                } else {
                    self.q1_selected_hz = 90;
                    self.q1_seg_from = 0.0;
                    self.q1_seg_to = 0.0;
                }
                self.q1_seg_at = Instant::now() - Duration::from_secs(5);
            }
        }
    }

    /// Automatically runs Quest 3 setup steps without forcing the user to click each step.
    /// Stops only if a step actually fails and requires user intervention.
    fn maybe_start_q3_auto_setup(&mut self, ctx: &egui::Context) {
        if self.q3_auto_started_for_visit || self.is_busy() {
            return;
        }
        let Some(ref st) = self.status else {
            return;
        };
        let patch_ok = st.is_mode_installed(TargetMode::Quest3);
        let hook_ok = st.hook.hook_loaded == Some(true);

        self.q3_auto_started_for_visit = true;
        self.q3_auto_error = None;
        self.q3_stage_changed_at = Instant::now();

        if patch_ok && hook_ok {
            self.q3_auto_stage = Q3AutoStage::Done;
            return;
        }
        if !patch_ok {
            self.spawn_q3_auto_patch(ctx);
        } else if st.hook.ovr_running {
            self.spawn_q3_auto_hook(ctx);
        } else {
            // OVRService isn't running yet — let's try inject_hook_action (which starts/recovers it) automatically!
            self.spawn_q3_auto_hook(ctx);
        }
    }

    fn spawn_q3_auto_patch(&mut self, ctx: &egui::Context) {
        self.q3_auto_stage = Q3AutoStage::RunningPatch;
        self.q3_stage_changed_at = Instant::now();
        self.busy = BusyKind::Action {
            label: "Patching Meta Horizon Link...".to_string(),
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let asar_path = self.asar_path.clone();
        let adb_path = self.adb_path.clone();
        thread::spawn(move || {
            let (ok, logs) =
                install_patch_for_target(&asar_path, adb_path.as_deref(), Some(TargetMode::Quest3), false, true);
            let status = get_full_status(&asar_path, adb_path.as_deref());
            let _ = tx.send(BgEvent::Q3AutoPatchDone { ok, logs, status });
            ctx.request_repaint();
        });
    }

    fn spawn_q3_auto_hook(&mut self, ctx: &egui::Context) {
        self.q3_auto_stage = Q3AutoStage::RunningHook;
        self.q3_stage_changed_at = Instant::now();
        self.busy = BusyKind::Action {
            label: "Enabling High-Hz Mode...".to_string(),
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let asar_path = self.asar_path.clone();
        let adb_path = self.adb_path.clone();
        thread::spawn(move || {
            let (ok, logs) = inject_hook_action();
            let status = get_full_status(&asar_path, adb_path.as_deref());
            let _ = tx.send(BgEvent::Q3AutoHookDone { ok, logs, status });
            ctx.request_repaint();
        });
    }

    fn spawn_refresh_status(&mut self, ctx: &egui::Context) {
        self.busy = if self.status.is_none() {
            BusyKind::InitialCheck
        } else {
            BusyKind::Refreshing
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let asar_path = self.asar_path.clone();
        let adb_path = self.adb_path.clone();
        thread::spawn(move || {
            let status = get_full_status(&asar_path, adb_path.as_deref());
            let _ = tx.send(BgEvent::StatusReady(status));
            ctx.request_repaint();
        });
    }

    fn spawn_diagnose(&mut self, ctx: &egui::Context) {
        self.busy = BusyKind::Diagnosing;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let rep = diagnose_latest_log();
            let _ = tx.send(BgEvent::DiagnoseReady(rep));
            ctx.request_repaint();
        });
    }

    fn spawn_export_log(&mut self, ctx: &egui::Context) {
        self.busy = BusyKind::ExportingLog;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let asar_path = self.asar_path.clone();
        let adb_path = self.adb_path.clone();
        thread::spawn(move || {
            let res = export_support_log(&asar_path, adb_path.as_deref(), None);
            let _ = tx.send(BgEvent::ExportFinished(res));
            ctx.request_repaint();
        });
    }

    fn spawn_check_update(&mut self, ctx: &egui::Context, silent: bool) {
        if silent && self.update_checked_auto {
            return;
        }
        self.update_checked_auto = true;
        if !silent {
            self.busy = BusyKind::CheckingUpdate;
            self.update_error = None;
        }
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let res = updater::check_for_updates();
            let _ = tx.send(BgEvent::UpdateChecked(res));
            ctx.request_repaint();
        });
    }

    fn spawn_download_update(&mut self, ctx: &egui::Context) {
        let Some(info) = self.update_info.clone() else {
            return;
        };
        let progress = DownloadProgress::new(info.asset_size);
        self.update_progress = Some(progress.clone());
        self.update_error = None;
        self.update_ready_path = None;
        self.busy = BusyKind::DownloadingUpdate;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let res = updater::download_and_verify_update(&info, &progress);
            let _ = tx.send(BgEvent::UpdateDownloaded(res));
            ctx.request_repaint();
        });
    }

    fn spawn_action<F>(&mut self, ctx: &egui::Context, title: &str, busy_label: &str, f: F)
    where
        F: FnOnce(&Path, Option<&str>) -> (bool, Vec<String>) + Send + 'static,
    {
        self.busy = BusyKind::Action {
            label: busy_label.to_string(),
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let asar_path = self.asar_path.clone();
        let adb_path = self.adb_path.clone();
        let title = title.to_string();
        thread::spawn(move || {
            let (ok, logs) = f(&asar_path, adb_path.as_deref());
            let status = get_full_status(&asar_path, adb_path.as_deref());
            let _ = tx.send(BgEvent::ActionFinished {
                title,
                ok,
                logs,
                status,
            });
            ctx.request_repaint();
        });
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        let mut start_adb_download = false;
        let mut start_q3_hook = false;
        let mut maybe_q3_auto = false;

        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                BgEvent::StatusReady(status) => {
                    self.busy = BusyKind::Idle;
                    if let Some(b) = status.registry.bitrate_mbps {
                        self.bitrate_mbps = b.clamp(BITRATE_MIN_MBPS, BITRATE_MAX_MBPS);
                    }
                    self.app_width_auto = status.registry.app_width.is_none()
                        || status.registry.app_width == Some(0);
                    if let Some(w) = status.registry.app_width.filter(|&w| w > 0) {
                        self.app_width = w.clamp(Q3_RENDER_WIDTH_MIN, Q3_RENDER_WIDTH_MAX);
                    }
                    self.encode_width_opt = match status.registry.encode_width {
                        None => Some(Q3_ENCODE_WIDTH_DEFAULT),
                        Some(0) => None,
                        Some(w) => Some(w),
                    };
                    if !status.adb.adb_found
                        && self.adb_path.is_none()
                        && !self.adb_auto_download_tried
                    {
                        self.adb_auto_download_tried = true;
                        start_adb_download = true;
                    }
                    self.status = Some(status);
                    if self.selected_mode == Some(TargetMode::Quest3) {
                        maybe_q3_auto = true;
                    }
                }
                BgEvent::Q3AutoPatchDone { ok, logs, status } => {
                    self.busy = BusyKind::Idle;
                    self.append_log(&logs);
                    self.status = Some(status);
                    if ok {
                        start_q3_hook = true;
                    } else {
                        self.q3_auto_stage = Q3AutoStage::Failed;
                        self.q3_stage_changed_at = Instant::now();
                        self.q3_auto_error = logs
                            .first()
                            .cloned()
                            .or_else(|| Some("Patch failed. Check Diagnostics.".to_string()));
                    }
                }
                BgEvent::Q3AutoHookDone { ok, logs, status } => {
                    self.busy = BusyKind::Idle;
                    self.append_log(&logs);
                    self.status = Some(status);
                    if ok {
                        self.q3_auto_stage = Q3AutoStage::Done;
                        self.q3_stage_changed_at = Instant::now();
                        self.q3_auto_error = None;
                        self.show_toast(true, "Quest 3 ready — open Meta Horizon Link");
                    } else {
                        self.q3_auto_stage = Q3AutoStage::Failed;
                        self.q3_stage_changed_at = Instant::now();
                        self.q3_auto_error = logs
                            .first()
                            .cloned()
                            .or_else(|| Some("Could not enable High-Hz Mode.".to_string()));
                    }
                }
                BgEvent::ActionFinished {
                    title,
                    ok,
                    logs,
                    status,
                } => {
                    self.busy = BusyKind::Idle;
                    self.append_log(&logs);
                    self.pred_active_hz = pred::active_link_hz();
                    self.custom_hz_input = self.pred_active_hz.to_string();
                    if ok {
                        if title == "Uninstall Patch" {
                            self.q3_auto_stage = Q3AutoStage::Idle;
                            self.q3_auto_started_for_visit = false;
                            self.q3_watcher_prompt_dismissed = false;
                        }
                        self.show_toast(true, format!("{title} done"));
                    } else {
                        let msg = logs
                            .first()
                            .cloned()
                            .unwrap_or_else(|| format!("{title} failed"));
                        self.show_toast(false, msg);
                    }
                    self.status = Some(status);
                }
                BgEvent::DiagnoseReady(rep) => {
                    self.busy = BusyKind::Idle;
                    self.diag = Some(rep);
                }
                BgEvent::ExportFinished(res) => {
                    self.busy = BusyKind::Idle;
                    match res {
                        Ok(path) => {
                            self.append_log(&[format!("Saved log to {}", path.display())]);
                            self.show_toast(true, "Support log saved");
                            reveal_file_in_explorer(&path);
                        }
                        Err(e) => {
                            self.append_log(std::slice::from_ref(&e));
                            self.show_toast(false, e);
                        }
                    }
                }
                BgEvent::UpdateChecked(res) => {
                    if matches!(self.busy, BusyKind::CheckingUpdate) {
                        self.busy = BusyKind::Idle;
                    }
                    match res {
                        Ok(info) => {
                            self.update_error = None;
                            self.update_info = Some(info);
                        }
                        Err(e) => {
                            if self.active_tab == NavTab::Updates {
                                self.update_error = Some(e);
                            }
                        }
                    }
                }
                BgEvent::UpdateDownloaded(res) => {
                    self.busy = BusyKind::Idle;
                    match res {
                        Ok(path) => {
                            self.update_ready_path = Some(path);
                            self.show_toast(true, "Update verified — ready to restart");
                        }
                        Err(e) => {
                            self.update_error = Some(e);
                            self.update_progress = None;
                        }
                    }
                }
            }
        }

        if start_q3_hook && !self.is_busy() {
            self.spawn_q3_auto_hook(ctx);
        } else if maybe_q3_auto && !self.is_busy() {
            self.maybe_start_q3_auto_setup(ctx);
        } else if start_adb_download && !self.is_busy() {
            self.spawn_action(ctx, "Download ADB", "Downloading ADB...", |_, _| {
                download_adb_action()
            });
        }
    }

    fn poll_prediction_telemetry(&mut self, ctx: &egui::Context) {
        if self.pred_last_poll.elapsed() >= Duration::from_secs(1) {
            self.pred_last_poll = Instant::now();
            let hz = pred::active_link_hz();
            if hz != self.pred_active_hz {
                self.pred_active_hz = hz;
                let _ = pred::sync_pred_config(&self.pred_cfg, Some(hz));
            }
            self.pred_telemetry = pred::read_live_telemetry();
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn update_animations(&mut self, ctx: &egui::Context) {
        let dt = ctx.input(|i| i.unstable_dt).min(0.05);
        let mut animating = false;

        let target_sw = if self.ui_mode == UiControlMode::UnLinkedApp {
            1.0
        } else {
            0.0
        };
        if (self.in_app_switch_anim - target_sw).abs() > 0.005 {
            self.in_app_switch_anim += (target_sw - self.in_app_switch_anim) * (dt * 12.0).min(1.0);
            animating = true;
        } else {
            self.in_app_switch_anim = target_sw;
        }

        if self.q1_seg_at.elapsed().as_secs_f32() < 0.30 {
            animating = true;
        }

        if self.app_start_at.elapsed().as_secs_f32() < 0.85
            || self.tab_switch_at.elapsed().as_secs_f32() < 0.45
            || self.rail_pill_at.elapsed().as_secs_f32() < 0.45
            || self.q3_stage_changed_at.elapsed().as_secs_f32() < 0.55
            || matches!(self.busy, BusyKind::DownloadingUpdate)
            || matches!(self.q3_auto_stage, Q3AutoStage::RunningPatch | Q3AutoStage::RunningHook)
        {
            animating = true;
        }

        if let Some(ref r) = self.ripple {
            if r.start.elapsed().as_secs_f32() < 0.48 {
                animating = true;
            } else {
                self.ripple = None;
            }
        }

        if let Some(ref t) = self.toast {
            if t.created.elapsed() > Duration::from_secs(4) {
                self.toast = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        }

        if animating {
            ctx.request_repaint();
        }
    }

    fn trigger_ripple(&mut self, id: egui::Id, resp: &egui::Response) {
        if resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                self.ripple = Some(Ripple {
                    id,
                    pos,
                    start: Instant::now(),
                });
            }
        }
    }

    fn paint_ripple(&self, ui: &egui::Ui, id: egui::Id, rect: Rect, radius: u8, col: Color32) {
        if let Some(ref r) = self.ripple {
            if r.id == id {
                let age = r.start.elapsed().as_secs_f32();
                if age < 0.48 {
                    let p = age / 0.48;
                    let max_r = rect.width().max(rect.height()) * 0.95;
                    let rad = 10.0 + max_r * m3_decel(p);
                    let al = (1.0 - p).powf(1.4) * 0.24;
                    let clip = ui.clip_rect().intersect(rect);
                    let painter = ui.painter().with_clip_rect(clip);
                    painter.circle_filled(r.pos, rad, with_alpha(col, al));
                    let _ = radius;
                }
            }
        }
    }

    // --- Material 3 Navigation Rail ---
    fn render_rail(&mut self, ui: &mut egui::Ui) {
        let rail_rect = ui.available_rect_before_wrap();
        ui.painter().rect_filled(rail_rect, CornerRadius::ZERO, pal().surf_low);

        let rx = rail_rect.center().x;
        let top = rail_rect.top();
        let bot = rail_rect.bottom();

        // App Logo — Split Visor follows Windows dark/light theme (clickable -> Home)
        let logo_rect = Rect::from_center_size(Pos2::new(rx, top + 42.0), Vec2::splat(46.0));
        let logo_resp = ui.interact(logo_rect, ui.make_persistent_id("m3_logo_home"), Sense::click());
        let logo_hov = ui.ctx().animate_bool_with_time(logo_resp.id, logo_resp.hovered(), 0.18);
        if logo_resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if logo_hov > 0.01 {
            ui.painter().rect_filled(
                logo_rect.expand(4.0),
                CornerRadius::same(16),
                with_alpha(pal().primary, 0.12 * logo_hov),
            );
        }
        let active_icon = if self.is_light {
            self.icon_light_tex.as_ref().or(self.icon_dark_tex.as_ref())
        } else {
            self.icon_dark_tex.as_ref().or(self.icon_light_tex.as_ref())
        };
        if let Some(tex) = active_icon {
            let draw_r = logo_rect.expand(1.5 * logo_hov);
            ui.painter().image(
                tex.id(),
                draw_r,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        if logo_resp.on_hover_text("Home").clicked() {
            self.rail_pill_from_idx = self.active_tab.index();
            self.rail_pill_at = Instant::now();
            self.active_tab = NavTab::Devices;
            self.tab_switch_at = Instant::now();
            self.selected_mode = None;
            self.show_diagnostics_view = false;
            self.q3_show_in_app_panel = false;
            self.q3_auto_error = None;
            self.q3_auto_started_for_visit = false;
            self.q3_watcher_prompt_dismissed = false;
        }

        let item_ys = [top + 114.0, top + 190.0, top + 266.0, bot - 58.0];
        let tabs = [
            (NavTab::Devices, "Devices"),
            (NavTab::Updates, "Updates"),
            (NavTab::Credits, "Credits"),
            (NavTab::Options, "Options"),
        ];

        // Animated sliding pill!
        let anim_u = m3_spring(self.rail_pill_at.elapsed().as_secs_f32() / 0.36);
        let y_from = item_ys[self.rail_pill_from_idx];
        let y_to = item_ys[self.active_tab.index()];
        let pill_y = lerp(y_from, y_to, anim_u);
        let pill_rect = Rect::from_center_size(Pos2::new(rx, pill_y), Vec2::new(56.0, 32.0));
        ui.painter()
            .rect_filled(pill_rect, CornerRadius::same(16), pal().prim_ctr);

        let has_update = self
            .update_info
            .as_ref()
            .is_some_and(|u| u.update_available);

        for (i, (tab, label)) in tabs.iter().enumerate() {
            let cy = item_ys[i];
            let hit = Rect::from_center_size(Pos2::new(rx, cy + 8.0), Vec2::new(74.0, 62.0));
            let resp = ui.interact(hit, ui.make_persistent_id(("m3_rail", i)), Sense::click());
            let is_on = self.active_tab == *tab;
            let hov_t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() && !is_on, 0.18);
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if hov_t > 0.005 {
                ui.painter().rect_filled(
                    Rect::from_center_size(Pos2::new(rx, cy), Vec2::new(56.0, 32.0)),
                    CornerRadius::same(16),
                    with_alpha(pal().text, 0.09 * hov_t),
                );
            }
            let col = if is_on {
                pal().on_pctr
            } else {
                lerp_color(pal().text_var, pal().text, hov_t)
            };
            let p = ui.painter();
            match tab {
                NavTab::Devices => {
                    p.rect_stroke(
                        Rect::from_center_size(Pos2::new(rx, cy), Vec2::new(20.0, 12.0)),
                        CornerRadius::same(4),
                        Stroke::new(1.8_f32, col),
                        egui::StrokeKind::Inside,
                    );
                    p.circle_filled(Pos2::new(rx, cy), 2.5, col);
                }
                NavTab::Updates => {
                    p.line_segment([Pos2::new(rx, cy - 7.0), Pos2::new(rx, cy + 4.0)], Stroke::new(1.8_f32, col));
                    p.line_segment([Pos2::new(rx - 5.0, cy), Pos2::new(rx, cy + 5.0)], Stroke::new(1.8_f32, col));
                    p.line_segment([Pos2::new(rx + 5.0, cy), Pos2::new(rx, cy + 5.0)], Stroke::new(1.8_f32, col));
                    p.line_segment([Pos2::new(rx - 7.0, cy + 8.0), Pos2::new(rx + 7.0, cy + 8.0)], Stroke::new(1.8_f32, col));
                    if has_update && self.active_tab != NavTab::Updates {
                        p.circle_filled(Pos2::new(rx + 16.0, cy - 9.0), 4.0, pal().badge_red);
                    }
                }
                NavTab::Credits => {
                    let mut pts = Vec::with_capacity(10);
                    for k in 0..10 {
                        let ang = -std::f32::consts::FRAC_PI_2 + (k as f32) * std::f32::consts::PI / 5.0;
                        let r = if k % 2 == 0 { 8.5 } else { 4.0 };
                        pts.push(Pos2::new(rx + ang.cos() * r, cy + ang.sin() * r));
                    }
                    if is_on {
                        p.add(Shape::convex_polygon(pts, col, Stroke::NONE));
                    } else {
                        pts.push(pts[0]);
                        p.add(Shape::line(pts, Stroke::new(1.5_f32, col)));
                    }
                }
                NavTab::Options => {
                    for dy in [-5.0_f32, 0.0, 5.0] {
                        p.line_segment([Pos2::new(rx - 8.0, cy + dy), Pos2::new(rx + 8.0, cy + dy)], Stroke::new(1.7_f32, col));
                    }
                    p.circle_filled(Pos2::new(rx - 3.0, cy - 5.0), 2.6, col);
                    p.circle_filled(Pos2::new(rx + 3.0, cy), 2.6, col);
                    p.circle_filled(Pos2::new(rx - 2.0, cy + 5.0), 2.6, col);
                }
            }

            p.text(
                Pos2::new(rx, cy + 27.0),
                egui::Align2::CENTER_CENTER,
                *label,
                FontId::proportional(10.5),
                if is_on { pal().text } else { pal().text_var },
            );

            if resp.clicked() {
                self.switch_tab(*tab);
            }
        }
    }

    // --- Screen 1: Devices (clean, NO redundant bottom bar!) ---
    fn render_devices_home(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        // Header: UnLinked + live USB status chip
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(APP_TITLE)
                    .size(28.0)
                    .strong()
                    .color(pal().text),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (bg, fg, txt) = match self.status.as_ref().map(|s| &s.adb) {
                    None => (pal().surf_hi, pal().text_var, "Checking USB...".to_string()),
                    Some(a) if !a.adb_found => (pal().warn_ctr, pal().on_wctr, "ADB missing".to_string()),
                    Some(a) if a.connected && a.supported => (
                        pal().tert_ctr,
                        pal().on_tctr,
                        format!("{} · USB", a.device_name.as_deref().unwrap_or("Headset")),
                    ),
                    Some(a) if a.connected => (pal().err_ctr, pal().on_ectr, "Unsupported USB".to_string()),
                    Some(_) => (pal().surf_hi, pal().text_var, "No USB headset".to_string()),
                };
                if m3_status_chip(ui, &txt, bg, fg).clicked() {
                    self.spawn_refresh_status(ctx);
                }
            });
        });

        ui.add_space(26.0);

        let detected_mode = self.status.as_ref().and_then(|st| {
            if st.adb.connected && st.adb.supported {
                st.adb
                    .device_code
                    .as_deref()
                    .and_then(TargetMode::from_device_code)
            } else {
                None
            }
        });

        let gap = 18.0;
        let card_w = ((ui.available_width() - gap * 2.0) / 3.0).max(190.0);
        let card_h = (ui.available_height() - 16.0).clamp(320.0, 420.0);

        let items: [(TargetMode, &str, &str, &str); 3] = [
            (TargetMode::Quest1, "Quest 1", "72 · 90 · 104 Hz", "Root + boot.img"),
            (TargetMode::QuestPro, "Quest Pro", "72 – 180 Hz", "Root + OC"),
            (TargetMode::Quest3, "Quest 3", "144 – 240 Hz", "No root"),
        ];

        let mut picked: Option<TargetMode> = None;
        let elapsed = self.app_start_at.elapsed().as_secs_f32();

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (idx, (mode, title, hz, note)) in items.iter().enumerate() {
                let st_t = ((elapsed - idx as f32 * 0.07) / 0.5).clamp(0.0, 1.0);
                let rise = (1.0 - m3_spring(st_t)) * 28.0;
                let selected = detected_mode == Some(*mode);
                let installed = self
                    .status
                    .as_ref()
                    .is_some_and(|st| st.is_mode_installed(*mode));

                let (base_rect, resp) =
                    ui.allocate_exact_size(Vec2::new(card_w, card_h), Sense::click());
                let hovered = resp.hovered();
                let pressed = resp.is_pointer_button_down_on();
                if hovered {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                let hov_t = ui.ctx().animate_bool_with_time(resp.id, hovered, 0.20);
                let press_t = ui.ctx().animate_bool_with_time(resp.id.with("press"), pressed, 0.10);

                let lift = -6.0 * m3_decel(hov_t) + 2.5 * press_t;
                let scale = 1.0 - 0.025 * press_t;
                let base_shift = base_rect.translate(Vec2::new(0.0, rise + lift));
                let rect = Rect::from_center_size(base_shift.center(), base_shift.size() * scale);
                let fill = if selected {
                    lerp_color(pal().prim_ctr, pal().prim_ctr_hi, hov_t)
                } else {
                    lerp_color(pal().surf, pal().surf_hi, hov_t)
                };
                let p = ui.painter();
                p.rect_filled(rect, CornerRadius::same(26), fill);

                // Image well
                let well = Rect::from_min_max(
                    Pos2::new(rect.left() + 14.0, rect.top() + 14.0),
                    Pos2::new(rect.right() - 14.0, rect.top() + rect.height() * 0.58),
                );
                let well_fill = if selected {
                    lerp_color(pal().prim_ctr_hi, pal().well_selected_hi, hov_t)
                } else {
                    lerp_color(pal().surf_hi, pal().surf_max, hov_t)
                };
                p.rect_filled(well, CornerRadius::same(20), well_fill);
                if let Some(tex) = self.headset_tex(*mode) {
                    let ts = tex.size_vec2();
                    let sc = ((well.width() - 30.0) / ts.x).min((well.height() - 28.0) / ts.y);
                    let ds = ts * sc;
                    p.image(
                        tex.id(),
                        Rect::from_center_size(well.center(), ds),
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }

                if installed {
                    let badge = Rect::from_min_size(
                        Pos2::new(rect.right() - 82.0, rect.top() + 24.0),
                        Vec2::new(58.0, 22.0),
                    );
                    p.rect_filled(badge, CornerRadius::same(11), pal().tert_ctr);
                    p.text(
                        badge.center(),
                        egui::Align2::CENTER_CENTER,
                        "Active",
                        FontId::proportional(10.5),
                        pal().on_tctr,
                    );
                }

                p.text(
                    Pos2::new(rect.center().x, well.bottom() + 36.0),
                    egui::Align2::CENTER_CENTER,
                    *title,
                    FontId::proportional(20.0),
                    if selected { pal().on_pctr } else { pal().text },
                );

                let hz_pill = Rect::from_center_size(
                    Pos2::new(rect.center().x, well.bottom() + 72.0),
                    Vec2::new(136.0, 28.0),
                );
                p.rect_filled(
                    hz_pill,
                    CornerRadius::same(14),
                    if selected { pal().primary } else { pal().surf_max },
                );
                p.text(
                    hz_pill.center(),
                    egui::Align2::CENTER_CENTER,
                    *hz,
                    FontId::proportional(12.0),
                    if selected { pal().on_prim } else { pal().text_var },
                );

                p.text(
                    Pos2::new(rect.center().x, well.bottom() + 112.0),
                    egui::Align2::CENTER_CENTER,
                    *note,
                    FontId::proportional(11.5),
                    if selected { pal().on_pctr } else { pal().text_var },
                );

                let rid = ui.make_persistent_id(("m3_card", idx));
                self.trigger_ripple(rid, &resp);
                self.paint_ripple(ui, rid, rect, 26, pal().primary);

                if resp.clicked() {
                    picked = Some(*mode);
                }
            }
        });

        if let Some(m) = picked {
            self.select_headset(ctx, m);
        }
    }

    // --- Screen 2: Quest 3 Automated Wizard (NO manual clicking through steps!) ---
    fn render_quest3_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        if self.q3_show_in_app_panel {
            self.poll_prediction_telemetry(ctx);
            self.render_q3_in_app_controls(ctx, ui);
            return;
        }

        // Top nav
        ui.horizontal(|ui| {
            if m3_text_btn(ui, "<  Devices", pal().text_var).clicked() {
                self.selected_mode = None;
                self.q3_auto_started_for_visit = false;
                self.q3_auto_error = None;
                self.q3_watcher_prompt_dismissed = false;
                self.tab_switch_at = Instant::now();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.ui_mode == UiControlMode::UnLinkedApp {
                    if m3_tonal_pill_btn(ui, "In-App Controls", pal().sec_ctr, pal().on_sctr, true).clicked() {
                        self.q3_show_in_app_panel = true;
                    }
                }
            });
        });

        ui.add_space(12.0);
        // Compact Hero Header
        ui.horizontal(|ui| {
            if let Some(tex) = self.headset_tex(TargetMode::Quest3) {
                let ts = tex.size_vec2();
                let sc = (82.0 / ts.x).min(58.0 / ts.y);
                ui.add(egui::Image::new(tex).fit_to_exact_size(ts * sc));
                ui.add_space(14.0);
            }
            ui.vertical(|ui| {
                ui.label(RichText::new("Meta Quest 3").size(26.0).strong().color(pal().text));
                ui.label(RichText::new("144 – 240 Hz · No root").size(12.5).color(pal().text_var));
            });
        });

        ui.add_space(26.0);

        // Stepper (1 — 2 — 3)
        let active_idx = match self.q3_auto_stage {
            Q3AutoStage::Idle | Q3AutoStage::RunningPatch => 0,
            Q3AutoStage::RunningHook => 1,
            Q3AutoStage::Done => 2,
            Q3AutoStage::Failed => {
                if self.status.as_ref().is_some_and(|s| s.is_mode_installed(TargetMode::Quest3)) {
                    1
                } else {
                    0
                }
            }
        };
        self.paint_stepper(ui, active_idx, self.q3_auto_stage == Q3AutoStage::Done);

        ui.add_space(22.0);

        // Single focused automatic wizard card
        let card_w = (ui.available_width() - 80.0).max(400.0);
        let pad_x = ((ui.available_width() - card_w) * 0.5).max(0.0);
        ui.horizontal(|ui| {
            ui.add_space(pad_x);
            let card_bg = match self.q3_auto_stage {
                Q3AutoStage::Done => pal().tert_ctr,
                Q3AutoStage::Failed => pal().err_ctr,
                _ => pal().surf_hi,
            };
            egui::Frame::new()
                .fill(card_bg)
                .corner_radius(CornerRadius::same(28))
                .inner_margin(egui::Margin::symmetric(32, 30))
                .show(ui, |ui| {
                    ui.set_width(card_w - 64.0);
                    ui.vertical_centered(|ui| {
                        let age = self.q3_stage_changed_at.elapsed().as_secs_f32();
                        match self.q3_auto_stage {
                            Q3AutoStage::Idle | Q3AutoStage::RunningPatch => {
                                ui.label(RichText::new("Step 1 of 3").size(12.0).strong().color(pal().primary));
                                ui.add_space(6.0);
                                ui.label(RichText::new("Patching Meta Horizon Link").size(24.0).strong().color(pal().text));
                                ui.add_space(8.0);
                                ui.label(RichText::new("Applying patch automatically...").size(13.0).color(pal().text_var));
                                ui.add_space(22.0);
                                self.paint_indeterminate_wave(ui, 260.0, pal().primary, age);
                            }
                            Q3AutoStage::RunningHook => {
                                ui.label(RichText::new("Step 2 of 3").size(12.0).strong().color(pal().primary));
                                ui.add_space(6.0);
                                ui.label(RichText::new("Enabling High-Hz Mode").size(24.0).strong().color(pal().text));
                                ui.add_space(8.0);
                                ui.label(RichText::new("Starting timing hook automatically...").size(13.0).color(pal().text_var));
                                ui.add_space(22.0);
                                self.paint_indeterminate_wave(ui, 260.0, pal().primary, age);
                            }
                            Q3AutoStage::Done => {
                                ui.label(RichText::new("Step 3 of 3").size(12.0).strong().color(pal().on_tctr));
                                ui.add_space(6.0);
                                ui.label(RichText::new("You're all set").size(26.0).strong().color(pal().on_tctr));
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new("Manage refresh rate and settings inside Meta Horizon Link.")
                                        .size(13.5)
                                        .color(pal().on_tctr),
                                );
                                ui.add_space(22.0);
                                let mut remove_now = false;
                                let mut restart_now = false;
                                let row_w = 276.0_f32;
                                let left_pad = ((ui.available_width() - row_w) * 0.5).max(0.0);
                                ui.allocate_ui_with_layout(
                                    Vec2::new(ui.available_width(), 38.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = 0.0;
                                        ui.add_space(left_pad);
                                        if m3_tonal_pill_btn_fixed(ui, "Restart Link", 132.0, pal().on_tctr, pal().tert_ctr, !self.is_busy()).clicked() {
                                            restart_now = true;
                                        }
                                        ui.add_space(12.0);
                                        if m3_tonal_pill_btn_fixed(ui, "Remove Patch", 132.0, pal().sec_ctr, pal().on_sctr, !self.is_busy()).clicked() {
                                            remove_now = true;
                                        }
                                    },
                                );
                                if restart_now {
                                    self.spawn_action(ctx, "Restart Link", "Restarting...", |_, _| {
                                        restart_link_service_action()
                                    });
                                } else if remove_now {
                                    self.spawn_action(ctx, "Uninstall Patch", "Removing...", |asar, adb| {
                                        remove_patch_for_target(asar, adb, Some(TargetMode::Quest3), true)
                                    });
                                }
                            }
                            Q3AutoStage::Failed => {
                                ui.label(RichText::new("Action needed").size(12.0).strong().color(pal().on_ectr));
                                ui.add_space(6.0);
                                ui.label(RichText::new("Setup couldn't finish").size(23.0).strong().color(pal().on_ectr));
                                ui.add_space(8.0);
                                let err = self
                                    .q3_auto_error
                                    .as_deref()
                                    .unwrap_or("Check Diagnostics for details.");
                                ui.label(RichText::new(err).size(12.5).color(pal().on_ectr));
                                ui.add_space(20.0);
                                let row_w = 264.0_f32;
                                let left_pad = ((ui.available_width() - row_w) * 0.5).max(0.0);
                                ui.allocate_ui_with_layout(
                                    Vec2::new(ui.available_width(), 40.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = 0.0;
                                        ui.add_space(left_pad);
                                        if m3_filled_pill_btn(ui, "Retry", 126.0, !self.is_busy()).clicked() {
                                            self.q3_auto_started_for_visit = false;
                                            self.q3_auto_error = None;
                                            self.maybe_start_q3_auto_setup(ctx);
                                        }
                                        ui.add_space(12.0);
                                        if m3_tonal_pill_btn_fixed(ui, "Diagnostics", 126.0, pal().sec_ctr, pal().on_sctr, true).clicked() {
                                            self.switch_tab(NavTab::Options);
                                            self.show_diagnostics_view = true;
                                        }
                                    },
                                );
                            }
                        }
                    });
                });
        });

        // Prompt to enable Auto-Enable Watcher at the end of Quest 3 setup
        if self.q3_auto_stage == Q3AutoStage::Done {
            let watcher_on = self.status.as_ref().is_some_and(|s| s.hook.watcher_running);
            if watcher_on {
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.add_space(pad_x);
                    egui::Frame::new()
                        .fill(pal().surf)
                        .corner_radius(CornerRadius::same(22))
                        .inner_margin(egui::Margin::symmetric(22, 14))
                        .show(ui, |ui| {
                            ui.set_width(card_w - 44.0);
                            ui.horizontal(|ui| {
                                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                                ui.painter().circle_filled(dot_rect.center(), 4.2, pal().on_tctr);
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("Watcher active — keeps high-Hz enabled automatically")
                                        .size(12.5)
                                        .color(pal().text),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if m3_tonal_pill_btn(ui, "Stop", pal().surf_max, pal().text_var, !self.is_busy()).clicked() {
                                        self.spawn_action(ctx, "Auto-Enable", "Stopping...", |_, _| {
                                            stop_watcher_action()
                                        });
                                    }
                                });
                            });
                        });
                });
            } else if !self.q3_watcher_prompt_dismissed {
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.add_space(pad_x);
                    egui::Frame::new()
                        .fill(pal().prim_ctr)
                        .corner_radius(CornerRadius::same(22))
                        .inner_margin(egui::Margin::symmetric(22, 16))
                        .show(ui, |ui| {
                            ui.set_width(card_w - 44.0);
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new("Enable Watcher?")
                                            .size(15.0)
                                            .strong()
                                            .color(pal().on_pctr),
                                    );
                                    ui.add_space(2.0);
                                    ui.label(
                                        RichText::new("Auto-enables high-Hz every time Meta Horizon Link starts.")
                                            .size(12.0)
                                            .color(with_alpha(pal().on_pctr, 0.85)),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if m3_filled_pill_btn(ui, "Enable", 92.0, !self.is_busy()).clicked() {
                                        self.spawn_action(ctx, "Auto-Enable", "Starting...", |_, _| {
                                            start_watcher_action()
                                        });
                                    }
                                    ui.add_space(8.0);
                                    if m3_tonal_pill_btn(ui, "Not now", pal().sec_ctr, pal().on_sctr, !self.is_busy()).clicked() {
                                        self.q3_watcher_prompt_dismissed = true;
                                    }
                                });
                            });
                        });
                });
            }
        }

        // Subtle ADB helper only if ADB is actually missing
        if self.status.as_ref().is_some_and(|s| !s.adb.adb_found) {
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                if m3_tonal_pill_btn(ui, "Download ADB (platform-tools)", pal().warn_ctr, pal().on_wctr, !self.is_busy()).clicked() {
                    self.spawn_action(ctx, "Download ADB", "Downloading ADB...", |_, _| {
                        download_adb_action()
                    });
                }
            });
        }
    }

    fn paint_stepper(&self, ui: &mut egui::Ui, active_idx: usize, all_done: bool) {
        let w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 36.0), Sense::hover());
        let cx = rect.center().x;
        let cy = rect.center().y;
        let p = ui.painter();
        for i in 0..2 {
            let x0 = cx + (i as f32 - 1.0) * 124.0 + 18.0;
            let x1 = cx + (i as f32) * 124.0 - 18.0;
            let done = all_done || i < active_idx;
            p.line_segment([Pos2::new(x0, cy), Pos2::new(x1, cy)], Stroke::new(4.0_f32, if done { pal().on_tctr } else { pal().surf_max }));
        }
        for i in 0..3 {
            let px = cx + (i as f32 - 1.0) * 124.0;
            let done = all_done || i < active_idx;
            let now = !all_done && i == active_idx;
            let fill = if done {
                pal().tert_ctr
            } else if now {
                pal().primary
            } else {
                pal().surf_max
            };
            let fg = if done {
                pal().on_tctr
            } else if now {
                pal().on_prim
            } else {
                pal().text_var
            };
            p.circle_filled(Pos2::new(px, cy), 16.0, fill);
            if done {
                paint_check(p, Pos2::new(px, cy), 6.0, fg, 2.4);
            } else {
                p.text(Pos2::new(px, cy), egui::Align2::CENTER_CENTER, (i + 1).to_string(), FontId::proportional(12.5), fg);
            }
        }
    }

    fn paint_indeterminate_wave(&self, ui: &mut egui::Ui, width: f32, col: Color32, t: f32) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 16.0), Sense::hover());
        let cy = rect.center().y;
        let pts: Vec<Pos2> = (0..=48)
            .map(|i| {
                let u = i as f32 / 48.0;
                let x = rect.left() + u * width;
                let y = cy + 4.0 * (u * 14.0 - t * 7.5).sin();
                Pos2::new(x, y)
            })
            .collect();
        ui.painter().add(Shape::line(pts, Stroke::new(3.5_f32, col)));
    }

    // --- Optional In-App Quest 3 Controls (only when user turns on In-App Control UI in Options!) ---
    fn render_q3_in_app_controls(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if m3_text_btn(ui, "<  Quest 3 Setup", pal().text_var).clicked() {
                self.q3_show_in_app_panel = false;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("Target {} Hz", self.pred_active_hz))
                        .size(12.0)
                        .strong()
                        .color(if self.pred_active_hz > Q3_SAFE_HZ_CEILING {
                            pal().on_wctr
                        } else {
                            pal().primary
                        }),
                );
            });
        });
        ui.add_space(12.0);
        egui::ScrollArea::vertical().show(ui, |ui| {
            // Refresh Rate
            m3_tonal_card(pal().surf).show(ui, |ui| {
                ui.label(RichText::new("Refresh Rate").size(15.0).strong().color(pal().text));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    for hz in [120u32, 144, 165, 200, 207, 240] {
                        let sel = self.pred_active_hz == hz;
                        let bg = if sel { pal().primary } else { pal().surf_max };
                        let fg = if sel { pal().on_prim } else { pal().text };
                        if m3_tonal_pill_btn(ui, &format!("{hz} Hz"), bg, fg, !self.is_busy()).clicked() {
                            self.spawn_action(ctx, "Refresh Rate", "Applying...", move |_, adb| {
                                set_hz_action(hz, adb)
                            });
                        }
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.custom_hz_input)
                            .desired_width(68.0)
                            .hint_text("165"),
                    );
                    if m3_tonal_pill_btn(ui, "Apply Custom Hz", pal().sec_ctr, pal().on_sctr, !self.is_busy()).clicked() {
                        if let Ok(hz) = self.custom_hz_input.trim().parse::<u32>() {
                            self.spawn_action(ctx, "Custom Hz", "Applying...", move |_, adb| {
                                set_hz_action(hz, adb)
                            });
                        }
                    }
                });
            });
            ui.add_space(10.0);

            // Stream Quality
            m3_tonal_card(pal().surf).show(ui, |ui| {
                ui.label(RichText::new("Stream Quality (H.264 · 5 slices)").size(15.0).strong().color(pal().text));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Render Width:").size(12.0).color(pal().text_var));
                    for (lbl, wopt) in [("Auto", None), ("3104", Some(3104)), ("4128", Some(4128)), ("4864", Some(4864))] {
                        let sel = (self.app_width_auto && wopt.is_none()) || (!self.app_width_auto && wopt == Some(self.app_width));
                        if m3_tonal_pill_btn(
                            ui,
                            lbl,
                            if sel { pal().primary } else { pal().surf_max },
                            if sel { pal().on_prim } else { pal().text },
                            !self.is_busy(),
                        )
                        .clicked()
                        {
                            self.app_width_auto = wopt.is_none();
                            if let Some(w) = wopt {
                                self.app_width = w;
                            }
                            self.spawn_action(ctx, "Resolution", "Saving...", move |_, _| {
                                set_render_resolution_action(wopt)
                            });
                        }
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Encode Width:").size(12.0).color(pal().text_var));
                    for (lbl, wopt) in [("Auto", None), ("2784", Some(2784)), ("3104", Some(3104)), ("3664", Some(3664)), ("4096", Some(4096))] {
                        let sel = self.encode_width_opt == wopt;
                        if m3_tonal_pill_btn(
                            ui,
                            lbl,
                            if sel { pal().primary } else { pal().surf_max },
                            if sel { pal().on_prim } else { pal().text },
                            !self.is_busy(),
                        )
                        .clicked()
                        {
                            self.encode_width_opt = wopt;
                            self.spawn_action(ctx, "Encode Width", "Saving...", move |_, _| {
                                set_encode_width_action(wopt)
                            });
                        }
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Bitrate:").size(12.0).color(pal().text_var));
                    ui.add(egui::Slider::new(&mut self.bitrate_mbps, BITRATE_MIN_MBPS..=BITRATE_MAX_MBPS).suffix(" Mbps"));
                    if m3_tonal_pill_btn(ui, "Apply", pal().sec_ctr, pal().on_sctr, !self.is_busy()).clicked() {
                        let b = self.bitrate_mbps;
                        self.spawn_action(ctx, "Bitrate", "Saving...", move |_, _| {
                            set_bitrate_action(b)
                        });
                    }
                    let asw_lbl = if self.asw_enabled { "ASW: On" } else { "ASW: Off" };
                    if m3_tonal_pill_btn(
                        ui,
                        asw_lbl,
                        if self.asw_enabled { pal().warn_ctr } else { pal().tert_ctr },
                        if self.asw_enabled { pal().on_wctr } else { pal().on_tctr },
                        !self.is_busy(),
                    )
                    .clicked()
                    {
                        let next = !self.asw_enabled;
                        self.asw_enabled = next;
                        self.spawn_action(ctx, "ASW", "Updating...", move |_, _| {
                            set_asw_action(next)
                        });
                    }
                });
                let h = quest3_render_height_for_width(self.app_width);
                ui.label(RichText::new(format!("Active width preview: {}×{h}", self.app_width)).size(11.0).color(pal().text_var));
            });
            ui.add_space(10.0);

            // Controller Prediction
            m3_tonal_card(pal().surf).show(ui, |ui| {
                ui.label(RichText::new("Controller Prediction").size(15.0).strong().color(pal().text));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    for (preset, lbl) in [
                        (PredPreset::Off, "Default"),
                        (PredPreset::Match72, "72"),
                        (PredPreset::Match90, "90"),
                        (PredPreset::Match120, "120"),
                        (PredPreset::Match144, "144"),
                    ] {
                        let sel = self.pred_cfg.preset == preset;
                        if m3_tonal_pill_btn(
                            ui,
                            lbl,
                            if sel { pal().primary } else { pal().surf_max },
                            if sel { pal().on_prim } else { pal().text },
                            true,
                        )
                        .clicked()
                        {
                            self.pred_cfg.preset = preset;
                            let _ = pred::save_and_sync_pred_config(&self.pred_cfg, Some(self.pred_active_hz));
                        }
                    }
                    if m3_tonal_pill_btn(ui, "Calibrate", pal().sec_ctr, pal().on_sctr, true).clicked() {
                        match pred::calibrate_current_hz_from_telemetry() {
                            Ok((hz, lead_ms, _)) => {
                                self.pred_cfg = pred::load_pred_config();
                                self.show_toast(true, format!("Calibrated {hz} Hz ({lead_ms:.2} ms)"));
                            }
                            Err(e) => self.show_toast(false, e),
                        }
                    }
                });
                let eff = pred::compute_effective_pred(&self.pred_cfg, self.pred_active_hz);
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Offset: {:+.2} ms", eff.offset_ms)).size(11.5).color(pal().text_var));
                    let mut ov = self.pred_cfg.custom_offset_ms;
                    if ui.add(egui::Slider::new(&mut ov, MIN_OFFSET_MS..=MAX_OFFSET_MS).suffix(" ms")).changed() {
                        self.pred_cfg.preset = PredPreset::Custom;
                        self.pred_cfg.custom_offset_ms = ov;
                        let _ = pred::save_and_sync_pred_config(&self.pred_cfg, Some(self.pred_active_hz));
                    }
                });
            });
        });
    }

    // --- Screen 3: Quest 1 Strict Boot-Image Guard + Quest Pro Setup ---
    fn render_legacy_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, mode: TargetMode) {
        ui.horizontal(|ui| {
            if m3_text_btn(ui, "<  Devices", pal().text_var).clicked() {
                self.selected_mode = None;
                self.tab_switch_at = Instant::now();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if mode == TargetMode::Quest1 {
                    let (bg, fg, txt) = match self.status.as_ref().map(|s| &s.adb) {
                        None => (pal().surf_hi, pal().text_var, "Checking...".to_string()),
                        Some(a) if !a.connected || a.device_code.as_deref() != Some("monterey") => {
                            (pal().surf_hi, pal().text_var, "No Quest 1 USB".to_string())
                        }
                        Some(a) if is_q1_root_missing(a) => (pal().err_ctr, pal().on_ectr, "Not rooted".to_string()),
                        Some(a) if a.q1_boot_kind == Quest1BootKind::Hz104 => {
                            let lbl = if a.root_available { "Rooted · 104 Hz boot" } else { "104 Hz boot.img" };
                            (pal().tert_ctr, pal().on_tctr, lbl.to_string())
                        }
                        Some(a) if a.q1_boot_kind == Quest1BootKind::Hz90 => {
                            let lbl = if a.root_available { "Rooted · 90 Hz boot" } else { "90 Hz boot.img" };
                            (pal().warn_ctr, pal().on_wctr, lbl.to_string())
                        }
                        Some(a) if a.q1_boot_kind == Quest1BootKind::Stock || a.retimed_boot_detected == Some(false) => {
                            let lbl = if a.root_available { "Rooted · Stock 72 Hz" } else { "Stock 72 Hz boot" };
                            (pal().err_ctr, pal().on_ectr, lbl.to_string())
                        }
                        Some(_) => (pal().surf_hi, pal().text_var, "Unknown boot".to_string()),
                    };
                    m3_status_chip(ui, &txt, bg, fg);
                }
            });
        });

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if let Some(tex) = self.headset_tex(mode) {
                let ts = tex.size_vec2();
                let sc = (82.0 / ts.x).min(58.0 / ts.y);
                ui.add(egui::Image::new(tex).fit_to_exact_size(ts * sc));
                ui.add_space(14.0);
            }
            ui.vertical(|ui| {
                ui.label(RichText::new(mode.display_name()).size(26.0).strong().color(pal().text));
                let sub = if mode == TargetMode::Quest1 {
                    "Pick target refresh rate"
                } else {
                    "72 – 180 Hz · Requires CreoleVR OC"
                };
                ui.label(RichText::new(sub).size(12.5).color(pal().text_var));
            });
        });

        ui.add_space(22.0);

        let installed = self.status.as_ref().is_some_and(|s| s.is_mode_installed(mode));
        if installed {
            m3_tonal_card(pal().tert_ctr).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("{} patch is active", mode.display_name())).size(17.0).strong().color(pal().on_tctr));
                ui.add_space(4.0);
                ui.label(RichText::new("Manage your refresh rate inside Meta Horizon Link.").size(12.5).color(pal().on_tctr));
                ui.add_space(14.0);
                if m3_tonal_pill_btn(ui, "Remove Patch", pal().sec_ctr, pal().on_sctr, !self.is_busy()).clicked() {
                    self.spawn_action(ctx, "Uninstall Patch", "Removing...", move |asar, adb| {
                        remove_patch_for_target(asar, adb, Some(mode), true)
                    });
                }
            });
            return;
        }

        if mode == TargetMode::Quest1 {
            // Sliding M3 Segmented Button: 90 Hz | 104 Hz (pure time-based ease-out, zero overshoot/clipping!)
            let seg_w = ui.available_width();
            let (seg_rect, seg_resp) =
                ui.allocate_exact_size(Vec2::new(seg_w, 54.0), Sense::click());
            let seg_hov_t = ui.ctx().animate_bool_with_time(seg_resp.id, seg_resp.hovered(), 0.18);
            let seg_progress = clamp01(self.q1_seg_at.elapsed().as_secs_f32() / 0.26);
            let seg_u = lerp(self.q1_seg_from, self.q1_seg_to, m3_decel(seg_progress)).clamp(0.0, 1.0);

            let sp = ui.painter();
            sp.rect_filled(seg_rect, CornerRadius::same(27), lerp_color(pal().surf, pal().surf_hi, seg_hov_t * 0.55));
            let inner_pad = 3.0_f32;
            let track_w = (seg_w - inner_pad * 2.0).max(0.0);
            let half = track_w * 0.5;
            let pill_x = seg_rect.left() + inner_pad + half * seg_u;
            let active_pill = Rect::from_min_size(
                Pos2::new(pill_x, seg_rect.top() + inner_pad),
                Vec2::new(half, 54.0 - inner_pad * 2.0),
            );
            sp.rect_filled(active_pill, CornerRadius::same(24), pal().sec_ctr);
            // Subtle crisp divider stroke on top of outer edge so pill never overlaps border
            sp.rect_stroke(
                seg_rect,
                CornerRadius::same(27),
                Stroke::new(1.5_f32, lerp_color(pal().outline, pal().primary, seg_hov_t * 0.35)),
                egui::StrokeKind::Inside,
            );

            let c90 = Pos2::new(seg_rect.left() + inner_pad + half * 0.5, seg_rect.center().y);
            let c104 = Pos2::new(seg_rect.left() + inner_pad + half * 1.5, seg_rect.center().y);
            let w90 = 1.0 - seg_u;
            let w104 = seg_u;

            let col90 = lerp_color(pal().text_var, pal().on_sctr, w90);
            let col104 = lerp_color(pal().text_var, pal().on_sctr, w104);
            let g90 = sp.layout_no_wrap("90 Hz".to_string(), FontId::proportional(15.5), col90);
            let g104 = sp.layout_no_wrap("104 Hz".to_string(), FontId::proportional(15.5), col104);
            let shift90 = 9.0 * w90;
            let shift104 = 9.0 * w104;
            if w90 > 0.05 {
                paint_check(
                    sp,
                    Pos2::new(c90.x - g90.size().x * 0.5 - 3.0, c90.y),
                    5.5 * (0.65 + 0.35 * w90),
                    with_alpha(pal().on_sctr, w90),
                    2.2,
                );
            }
            if w104 > 0.05 {
                paint_check(
                    sp,
                    Pos2::new(c104.x - g104.size().x * 0.5 - 3.0, c104.y),
                    5.5 * (0.65 + 0.35 * w104),
                    with_alpha(pal().on_sctr, w104),
                    2.2,
                );
            }
            sp.galley(
                Pos2::new(c90.x - g90.size().x * 0.5 + shift90, c90.y - g90.size().y * 0.5),
                g90,
                col90,
            );
            sp.galley(
                Pos2::new(c104.x - g104.size().x * 0.5 + shift104, c104.y - g104.size().y * 0.5),
                g104,
                col104,
            );

            if seg_resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if seg_resp.clicked() {
                if let Some(p) = seg_resp.interact_pointer_pos() {
                    let next_hz = if p.x >= seg_rect.center().x { 104 } else { 90 };
                    if next_hz != self.q1_selected_hz {
                        self.q1_selected_hz = next_hz;
                        self.q1_seg_from = seg_u;
                        self.q1_seg_to = if next_hz == 104 { 1.0 } else { 0.0 };
                        self.q1_seg_at = Instant::now();
                        ui.ctx().request_repaint();
                    }
                }
            }

            ui.add_space(18.0);

            let adb_opt = self.status.as_ref().map(|s| &s.adb);
            let desired = self.q1_selected_hz;
            match adb_opt {
                None => {
                    m3_tonal_card(pal().surf).show(ui, |ui| {
                        ui.label(RichText::new("Checking USB connection...").size(14.0).color(pal().text_var));
                    });
                }
                Some(a) if !a.adb_found => {
                    m3_tonal_card(pal().warn_ctr).show(ui, |ui| {
                        ui.label(RichText::new("ADB missing").size(15.0).strong().color(pal().on_wctr));
                        ui.label(RichText::new("Download official Android platform-tools to check your Quest 1 boot.img.").size(12.0).color(pal().on_wctr));
                        ui.add_space(10.0);
                        if m3_filled_pill_btn(ui, "Download ADB", 160.0, !self.is_busy()).clicked() {
                            self.spawn_action(ctx, "Download ADB", "Downloading...", |_, _| {
                                download_adb_action()
                            });
                        }
                    });
                }
                Some(a) if !a.connected => {
                    m3_tonal_card(pal().warn_ctr).show(ui, |ui| {
                        ui.label(RichText::new("Connect Quest 1 via USB").size(15.0).strong().color(pal().on_wctr));
                        ui.label(RichText::new("USB Debugging must be on so UnLinked can verify root and your boot.img before touching Magisk.").size(12.0).color(pal().on_wctr));
                        ui.add_space(10.0);
                        if m3_tonal_pill_btn(ui, "Re-check USB", pal().sec_ctr, pal().on_sctr, !self.is_busy()).clicked() {
                            self.spawn_refresh_status(ctx);
                        }
                    });
                }
                Some(a) if a.device_code.as_deref() != Some("monterey") => {
                    let other_name = a
                        .device_name
                        .as_deref()
                        .unwrap_or("Another headset")
                        .to_string();
                    let mut do_refresh = false;
                    m3_tonal_card(pal().warn_ctr).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new("Connect Quest 1 via USB").size(15.0).strong().color(pal().on_wctr));
                        ui.label(RichText::new(format!("{other_name} is connected. Plug in your Quest 1 to verify root and boot.img.")).size(12.0).color(pal().on_wctr));
                        ui.add_space(10.0);
                        if m3_tonal_pill_btn(ui, "Re-check USB", pal().sec_ctr, pal().on_sctr, !self.is_busy()).clicked() {
                            do_refresh = true;
                        }
                    });
                    if do_refresh {
                        self.spawn_refresh_status(ctx);
                    }
                }
                Some(a) if is_q1_root_missing(a) => {
                    m3_tonal_card(pal().err_ctr).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new("Step 1 of 2 — Quest 1 is not rooted").size(16.0).strong().color(pal().on_ectr));
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Root your Quest 1 first with QuestStack (GPL-3.0). UnLinked can download the official release and open its app for you."
                            )
                            .size(12.0)
                            .color(pal().on_ectr),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Warning: unlocking the bootloader resets headset data. Follow QuestStack's prompts.")
                                .size(11.5)
                                .color(with_alpha(pal().on_ectr, 0.85)),
                        );
                    });
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        let w = ui.available_width();
                        if m3_filled_pill_btn(ui, "Install & Open QuestStack", (w - 208.0).max(180.0), !self.is_busy()).clicked() {
                            self.spawn_action(ctx, "QuestStack", "Downloading QuestStack...", |_, _| {
                                download_and_launch_queststack_action()
                            });
                        }
                        ui.add_space(8.0);
                        if m3_tonal_pill_btn(ui, "GitHub", pal().sec_ctr, pal().on_sctr, true).clicked() {
                            open_url_in_browser(QUESTSTACK_REPO_URL);
                        }
                        ui.add_space(8.0);
                        if m3_tonal_pill_btn(ui, "Re-check", pal().sec_ctr, pal().on_sctr, !self.is_busy()).clicked() {
                            self.spawn_refresh_status(ctx);
                        }
                    });
                }
                Some(a) => match validate_q1_boot_for_target_hz(a, Some(desired)) {
                    Ok(()) => {
                        m3_tonal_card(pal().tert_ctr).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(format!("Matches your {desired} Hz boot.img")).size(16.0).strong().color(pal().on_tctr));
                            ui.label(RichText::new("Safe to install the Meta Link patch and timing module.").size(12.0).color(pal().on_tctr));
                        });
                        ui.add_space(18.0);
                        if m3_filled_pill_btn(ui, &format!("Install Quest 1 Patch ({desired} Hz)"), ui.available_width(), !self.is_busy()).clicked() {
                            self.spawn_action(ctx, "Install Patch", "Installing...", move |asar, adb| {
                                install_patch_for_target_with_q1_hz(asar, adb, Some(TargetMode::Quest1), Some(desired), false, true)
                            });
                        }
                    }
                    Err(msg) => {
                        m3_tonal_card(pal().err_ctr).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("Step 2 of 2 — boot.img mismatch").size(16.0).strong().color(pal().on_ectr));
                            ui.add_space(4.0);
                            ui.label(RichText::new(msg).size(12.0).color(pal().on_ectr));
                        });
                        ui.add_space(16.0);
                        ui.horizontal(|ui| {
                            let w = ui.available_width();
                            if m3_filled_pill_btn(ui, &format!("Open {MONTEREY_CLUB_NAME} Discord"), w - 148.0, true).clicked() {
                                open_url_in_browser(Q1_DISCORD_URL);
                            }
                            ui.add_space(8.0);
                            if m3_tonal_pill_btn(ui, "Re-check", pal().sec_ctr, pal().on_sctr, !self.is_busy()).clicked() {
                                self.spawn_refresh_status(ctx);
                            }
                        });
                    }
                },
            }
        } else {
            // Quest Pro
            let gate = evaluate_install_gate_for_mode(self.status.as_ref().map(|s| &s.adb), Some(mode));
            if gate.allowed {
                if m3_filled_pill_btn(ui, "Install Meta Quest Pro Patch", ui.available_width(), !self.is_busy()).clicked() {
                    self.spawn_action(ctx, "Install Patch", "Installing...", move |asar, adb| {
                        install_patch_for_target(asar, adb, Some(TargetMode::QuestPro), false, true)
                    });
                }
            } else {
                m3_tonal_card(pal().err_ctr).show(ui, |ui| {
                    ui.label(RichText::new("Stock 90 Hz Quest Pro detected").size(16.0).strong().color(pal().on_ectr));
                    ui.add_space(4.0);
                    ui.label(RichText::new(&gate.reason).size(12.0).color(pal().on_ectr));
                });
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if m3_filled_pill_btn(ui, "Open CreoleVR OC Repo", 230.0, true).clicked() {
                        open_url_in_browser(QPRO_OC_URL);
                    }
                    ui.add_space(10.0);
                    if m3_tonal_pill_btn(ui, "Re-check", pal().sec_ctr, pal().on_sctr, !self.is_busy()).clicked() {
                        self.spawn_refresh_status(ctx);
                    }
                });
            }
            if self.status.as_ref().is_some_and(|s| s.adb.timing_module_installed == Some(false) && gate.allowed) {
                ui.add_space(12.0);
                if m3_tonal_pill_btn(ui, "Install Timing Module", pal().sec_ctr, pal().on_sctr, !self.is_busy()).clicked() {
                    self.spawn_action(ctx, "Timing Module", "Installing...", |_, adb| {
                        install_headset_timing_module(adb)
                    });
                }
            }
        }
    }

    // --- Screen 4: OTA Updates (M3 Expressive Wavy Progress!) ---
    fn render_updates_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Updates").size(28.0).strong().color(pal().text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let lbl = if matches!(self.busy, BusyKind::CheckingUpdate) {
                    "Checking..."
                } else {
                    "Check again"
                };
                if m3_tonal_pill_btn(ui, lbl, pal().sec_ctr, pal().on_sctr, !matches!(self.busy, BusyKind::CheckingUpdate | BusyKind::DownloadingUpdate)).clicked() {
                    self.spawn_check_update(ctx, false);
                }
            });
        });

        ui.add_space(20.0);

        let downloading = matches!(self.busy, BusyKind::DownloadingUpdate);
        let ready = self.update_ready_path.is_some();

        if let Some(ref info) = self.update_info.clone() {
            let bg = if ready || !info.update_available {
                pal().tert_ctr
            } else {
                pal().surf_hi
            };
            m3_tonal_card(bg).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if ready {
                    ui.label(RichText::new(format!("{} ready to install", info.remote_name)).size(20.0).strong().color(pal().on_tctr));
                    ui.add_space(4.0);
                    ui.label(RichText::new("SHA-256 verified · swaps UnLinked.exe and relaunches").size(12.5).color(pal().on_tctr));
                    ui.add_space(16.0);
                    self.paint_wavy_progress(ui, ui.available_width(), 1.0, true, 0.0);
                    ui.add_space(18.0);
                    if m3_filled_pill_btn(ui, "Restart & Install", 180.0, true).clicked() {
                        if let Some(ref p) = self.update_ready_path {
                            match updater::spawn_self_replace_and_relaunch(p, &info.expected_sha256) {
                                Ok(()) => std::process::exit(0),
                                Err(e) => self.update_error = Some(e),
                            }
                        }
                    }
                } else if downloading {
                    let frac = self
                        .update_progress
                        .as_ref()
                        .map(|p| p.fraction())
                        .unwrap_or(0.05);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Downloading {}...", info.remote_name)).size(20.0).strong().color(pal().text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(format!("{}%", (frac * 100.0).round() as u32)).size(14.0).strong().color(pal().primary));
                        });
                    });
                    ui.add_space(6.0);
                    ui.label(RichText::new("GitHub Releases · SHA-256 check runs automatically").size(12.0).color(pal().text_var));
                    ui.add_space(16.0);
                    let phase = self.app_start_at.elapsed().as_secs_f32() * 7.5;
                    self.paint_wavy_progress(ui, ui.available_width(), frac, false, phase);
                } else if info.update_available {
                    ui.label(RichText::new(format!("{} available", info.remote_name)).size(20.0).strong().color(pal().text));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "v{} -> {}  ·  {:.2} MB  ·  Verified HTTPS",
                            info.current_version,
                            info.remote_tag,
                            info.asset_size as f64 / (1024.0 * 1024.0)
                        ))
                        .size(12.5)
                        .color(pal().text_var),
                    );
                    if !info.changelog.is_empty() {
                        ui.add_space(12.0);
                        egui::Frame::new()
                            .fill(pal().surf)
                            .corner_radius(CornerRadius::same(14))
                            .inner_margin(egui::Margin::symmetric(14, 10))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                egui::ScrollArea::vertical()
                                    .max_height(150.0)
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(&info.changelog)
                                                .size(12.0)
                                                .color(pal().text),
                                        );
                                    });
                            });
                    }
                    let sha = &info.expected_sha256;
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!("sha256: {}...{}", &sha[..10], &sha[sha.len() - 8..]))
                            .font(FontId::monospace(10.5))
                            .color(pal().text_var),
                    );
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if m3_filled_pill_btn(ui, "Download & Update", 190.0, true).clicked() {
                            self.spawn_download_update(ctx);
                        }
                        ui.add_space(8.0);
                        if m3_tonal_pill_btn(ui, "Release Page", pal().sec_ctr, pal().on_sctr, true).clicked() {
                            open_url_in_browser(&info.release_url);
                        }
                    });
                } else {
                    ui.label(RichText::new("You're up to date").size(20.0).strong().color(pal().on_tctr));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "Running UnLinked v{} (matches {} · checked {}).",
                            info.current_version,
                            info.remote_tag,
                            info.checked_at
                        ))
                        .size(12.5)
                        .color(pal().on_tctr),
                    );
                }
            });
        } else {
            m3_tonal_card(pal().surf).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Checking GitHub Releases...").size(16.0).color(pal().text_var));
            });
        }

        if let Some(ref err) = self.update_error {
            ui.add_space(12.0);
            m3_tonal_card(pal().err_ctr).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(err).size(12.0).color(pal().on_ectr));
            });
        }
    }

    fn paint_wavy_progress(&self, ui: &mut egui::Ui, width: f32, frac: f32, done: bool, phase: f32) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 16.0), Sense::hover());
        let cy = rect.center().y;
        let x0 = rect.left();
        let x1 = rect.right();
        let x_end = x0 + width * clamp01(frac);
        let p = ui.painter();

        if x_end + 8.0 < x1 {
            p.line_segment([Pos2::new(x_end + 8.0, cy), Pos2::new(x1, cy)], Stroke::new(5.0_f32, pal().surf_max));
            p.circle_filled(Pos2::new(x1 - 2.0, cy), 3.0, pal().primary);
        }
        let amp = if done { 0.0 } else { 4.0 * (1.0 - ((frac - 0.92) / 0.08).clamp(0.0, 1.0)) };
        let steps = 64usize;
        let pts: Vec<Pos2> = (0..=steps)
            .map(|i| {
                let u = i as f32 / steps as f32;
                let x = lerp(x0, x_end, u);
                let y = cy + amp * ((x - x0) * 0.14 - phase).sin();
                Pos2::new(x, y)
            })
            .collect();
        if pts.len() >= 2 {
            p.add(Shape::line(pts, Stroke::new(5.0_f32, if done { pal().on_tctr } else { pal().primary })));
        }
    }

    // --- Screen 5: Credits (ordered by importance + Monterey Club + big Gemini Helium disclaimer!) ---
    fn render_credits_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Credits").size(28.0).strong().color(pal().text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if m3_tonal_pill_btn(ui, "GitHub Repo", pal().sec_ctr, pal().on_sctr, true).clicked() {
                    open_url_in_browser(REPO_URL);
                }
            });
        });

        ui.add_space(18.0);
        let entries: [(&str, &str, Option<&str>); 8] = [
            ("Michy234", "Creator & maintainer", Some(REPO_URL)),
            (MONTEREY_CLUB_NAME, "#community-methods · Quest 1 boot images", Some(Q1_DISCORD_URL)),
            ("CreoleVR", "Quest Pro 100–180 Hz display overclock", Some(QPRO_OC_URL)),
            ("QuestStack", "starseed12345 · Quest 1 root (GPL-3.0)", Some(QUESTSTACK_REPO_URL)),
            ("mrrrrrrrrp", "PR #2 · LinkPred, in-Link UI & V2 USB fixes", Some("https://github.com/mrrrrrrrrp")),
            ("bobbyjhonnu-afk", "PR #1 · bug fixes", None),
            ("TsudaKageyu", "MinHook v1.3.4 runtime hooking", None),
            ("GPL-3.0", "Open-source license", Some(REPO_URL)),
        ];

        let gap = 12.0;
        let col_w = ((ui.available_width() - gap) * 0.5).max(200.0);
        for row in entries.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                let item_w = if row.len() == 1 {
                    ui.available_width()
                } else {
                    col_w
                };
                for &(title, sub, url) in row {
                    let (rect, resp) = ui.allocate_exact_size(
                        Vec2::new(item_w, 64.0),
                        if url.is_some() { Sense::click() } else { Sense::hover() },
                    );
                    let hov = url.is_some() && resp.hovered();
                    if hov {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    let hov_t = ui.ctx().animate_bool_with_time(resp.id, hov, 0.18);
                    ui.painter().rect_filled(
                        rect,
                        CornerRadius::same(18),
                        lerp_color(pal().surf, pal().surf_hi, hov_t),
                    );
                    ui.painter().text(
                        Pos2::new(rect.left() + 18.0, rect.top() + 23.0),
                        egui::Align2::LEFT_CENTER,
                        title,
                        FontId::proportional(14.5),
                        pal().primary,
                    );
                    ui.painter().text(
                        Pos2::new(rect.left() + 18.0, rect.top() + 43.0),
                        egui::Align2::LEFT_CENTER,
                        sub,
                        FontId::proportional(11.5),
                        pal().text_var,
                    );
                    if let Some(u) = url {
                        if resp.clicked() {
                            open_url_in_browser(u);
                        }
                    }
                }
            });
            ui.add_space(gap);
        }

        ui.add_space(16.0);
        // Prominent bottom disclaimer
        m3_tonal_card(pal().warn_ctr).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Vibe-coded with Gemini Helium")
                        .size(20.0)
                        .strong()
                        .color(pal().on_wctr),
                );
                ui.add_space(3.0);
                ui.label(
                    RichText::new("Directed, tested, and maintained by Michy234")
                        .size(12.0)
                        .color(pal().on_wctr),
                );
                ui.add_space(6.0);
            });
        });
    }

    // --- Screen 6: Options (In-App Control UI switch + Diagnostics + Repair Link) ---
    fn render_options_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        if self.show_diagnostics_view {
            self.render_diagnostics_view(ctx, ui);
            return;
        }

        ui.label(RichText::new("Options").size(28.0).strong().color(pal().text));
        ui.add_space(20.0);

        // In-App Control UI switch
        m3_tonal_card(pal().surf_hi).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("In-App Control UI").size(16.0).strong().color(pal().text));
                    ui.label(RichText::new("Change Quest 3 Hz & stream settings inside UnLinked").size(12.0).color(pal().text_var));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if m3_switch(ui, self.in_app_switch_anim).clicked() {
                        let next = if self.ui_mode == UiControlMode::UnLinkedApp {
                            UiControlMode::MetaLink
                        } else {
                            UiControlMode::UnLinkedApp
                        };
                        self.ui_mode = next;
                        let _ = save_ui_mode_preference(next.as_str());
                        self.show_toast(
                            true,
                            if next == UiControlMode::UnLinkedApp {
                                "In-App Control UI enabled"
                            } else {
                                "Using Meta Horizon Link UI"
                            },
                        );
                    }
                });
            });
        });

        ui.add_space(14.0);
        m3_tonal_card(pal().surf).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Diagnostics & Export Log").size(16.0).strong().color(pal().text));
                    ui.label(RichText::new("Check OVRService bottlenecks or save a support log").size(12.0).color(pal().text_var));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if m3_tonal_pill_btn(ui, "Open", pal().sec_ctr, pal().on_sctr, true).clicked() {
                        self.show_diagnostics_view = true;
                    }
                });
            });
        });

        ui.add_space(14.0);
        m3_tonal_card(pal().surf).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Repair Link").size(16.0).strong().color(pal().text));
                    ui.label(RichText::new("Reset RefreshRate override & restart OVRService").size(12.0).color(pal().text_var));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if m3_tonal_pill_btn(ui, "Repair", pal().warn_ctr, pal().on_wctr, !self.is_busy()).clicked() {
                        self.spawn_action(ctx, "Repair Link", "Repairing...", |_, _| {
                            fix_link_wont_launch(true)
                        });
                    }
                });
            });
        });

        ui.add_space(14.0);
        let watcher_on = self.status.as_ref().is_some_and(|s| s.hook.watcher_running);
        m3_tonal_card(pal().surf).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Auto-Enable Watcher").size(16.0).strong().color(pal().text));
                    ui.label(RichText::new("Keeps Quest 3 timing hook active when Link restarts").size(12.0).color(pal().text_var));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if watcher_on {
                        if m3_tonal_pill_btn(ui, "Stop", pal().err_ctr, pal().on_ectr, !self.is_busy()).clicked() {
                            self.spawn_action(ctx, "Auto-Enable", "Stopping...", |_, _| stop_watcher_action());
                        }
                    } else if m3_tonal_pill_btn(ui, "Start", pal().sec_ctr, pal().on_sctr, !self.is_busy()).clicked() {
                        self.spawn_action(ctx, "Auto-Enable", "Starting...", |_, _| start_watcher_action());
                    }
                });
            });
        });
    }

    fn render_diagnostics_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if m3_text_btn(ui, "<  Options", pal().text_var).clicked() {
                self.show_diagnostics_view = false;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if m3_tonal_pill_btn(ui, "Save Log", pal().primary, pal().on_prim, !self.is_busy()).clicked() {
                    self.spawn_export_log(ctx);
                }
                ui.add_space(8.0);
                if m3_tonal_pill_btn(ui, "Analyze OVRService", pal().sec_ctr, pal().on_sctr, !self.is_busy()).clicked() {
                    self.spawn_diagnose(ctx);
                }
            });
        });
        ui.add_space(12.0);
        if let Some(ref d) = self.diag {
            m3_tonal_card(pal().surf_hi).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let txt = if d.found {
                    d.findings.join(" ")
                } else {
                    d.error.clone().unwrap_or_else(|| "No log found.".to_string())
                };
                ui.label(RichText::new(txt).size(12.0).color(pal().text));
            });
            ui.add_space(10.0);
        }
        egui::Frame::new()
            .fill(pal().surf_low)
            .corner_radius(CornerRadius::same(18))
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(370.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.tech_log)
                                .font(FontId::monospace(11.0))
                                .text_color(pal().text_var)
                                .desired_width(f32::INFINITY)
                                .frame(false)
                                .interactive(false),
                        );
                    });
            });
    }
}

impl eframe::App for UnLinkedApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.last_theme_poll.elapsed() >= Duration::from_secs(2) {
            self.last_theme_poll = Instant::now();
            let now_light = is_windows_light_theme();
            if now_light != self.is_light {
                self.is_light = now_light;
                set_palette_light(now_light);
                apply_material_you_style(ctx, now_light);
                if let Ok((rgba, width, height)) = decode_png_rgba(icon_bytes_for_theme(now_light)) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(Arc::new(
                        egui::IconData { rgba, width, height },
                    ))));
                }
            }
        }
        self.poll_events(ctx);
        self.update_animations(ctx);

        egui::SidePanel::left("m3_nav_rail")
            .exact_width(RAIL_W)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(pal().surf_low))
            .show(ctx, |ui| {
                self.render_rail(ui);
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(pal().bg)
                    .inner_margin(egui::Margin::symmetric(28, 22)),
            )
            .show(ctx, |ui| {
                match self.active_tab {
                    NavTab::Devices => match self.selected_mode {
                        None => self.render_devices_home(ctx, ui),
                        Some(TargetMode::Quest3) => self.render_quest3_view(ctx, ui),
                        Some(m) => self.render_legacy_view(ctx, ui, m),
                    },
                    NavTab::Updates => self.render_updates_tab(ctx, ui),
                    NavTab::Credits => self.render_credits_tab(ui),
                    NavTab::Options => self.render_options_tab(ctx, ui),
                }
            });

        // Floating M3 snackbar/toast (auto-dismisses after 4s)
        if let Some(ref toast) = self.toast.clone() {
            let age = toast.created.elapsed().as_secs_f32();
            let a = m3_decel(age / 0.22);
            egui::Area::new(egui::Id::new("m3_toast"))
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::CENTER_BOTTOM, Vec2::new(RAIL_W * 0.5, -20.0 + (1.0 - a) * 18.0))
                .show(ctx, |ui| {
                    let bg = if toast.ok { pal().tert_ctr } else { pal().err_ctr };
                    let fg = if toast.ok { pal().on_tctr } else { pal().on_ectr };
                    egui::Frame::new()
                        .fill(with_alpha(bg, a))
                        .corner_radius(CornerRadius::same(20))
                        .inner_margin(egui::Margin::symmetric(18, 10))
                        .show(ui, |ui| {
                            ui.label(RichText::new(&toast.text).size(12.5).strong().color(with_alpha(fg, a)));
                        });
                });
        }
    }
}

// --- Material 3 Component Helpers ---
fn m3_tonal_card(fill: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(22))
        .inner_margin(egui::Margin::symmetric(20, 16))
}

fn m3_status_chip(ui: &mut egui::Ui, label: &str, bg: Color32, fg: Color32) -> egui::Response {
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(12.0), fg);
    let w = g.size().x + 36.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 32.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let hov_t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.18);
    let draw_bg = lerp_color(bg, pal().hover_tint, 0.08 * hov_t);
    ui.painter().rect_filled(rect, CornerRadius::same(16), draw_bg);
    ui.painter()
        .circle_filled(Pos2::new(rect.left() + 14.0, rect.center().y), 3.6, fg);
    ui.painter().galley(
        Pos2::new(rect.left() + 24.0, rect.center().y - g.size().y * 0.5),
        g,
        fg,
    );
    resp
}

fn m3_filled_pill_btn(ui: &mut egui::Ui, label: &str, width: f32, enabled: bool) -> egui::Response {
    let (base_rect, resp) = ui.allocate_exact_size(
        Vec2::new(width, 40.0),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let hov = enabled && resp.hovered();
    let press = enabled && resp.is_pointer_button_down_on();
    if hov {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let hov_t = ui.ctx().animate_bool_with_time(resp.id, hov, 0.18);
    let press_t = ui.ctx().animate_bool_with_time(resp.id.with("press"), press, 0.09);
    let rect = Rect::from_center_size(
        base_rect.center(),
        base_rect.size() * (1.0 - 0.035 * press_t),
    );
    let bg = if !enabled {
        pal().surf_max
    } else {
        lerp_color(pal().primary, pal().primary_hi, hov_t)
    };
    let fg = if enabled { pal().on_prim } else { pal().text_var };
    ui.painter().rect_filled(rect, CornerRadius::same(20), bg);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.0),
        fg,
    );
    resp
}

fn m3_tonal_pill_btn_fixed(
    ui: &mut egui::Ui,
    label: &str,
    width: f32,
    bg: Color32,
    fg: Color32,
    enabled: bool,
) -> egui::Response {
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(12.0), fg);
    let (base_rect, resp) = ui.allocate_exact_size(
        Vec2::new(width, 36.0),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let hov = enabled && resp.hovered();
    let press = enabled && resp.is_pointer_button_down_on();
    if hov {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let hov_t = ui.ctx().animate_bool_with_time(resp.id, hov, 0.18);
    let press_t = ui.ctx().animate_bool_with_time(resp.id.with("press"), press, 0.09);
    let rect = Rect::from_center_size(
        base_rect.center(),
        base_rect.size() * (1.0 - 0.035 * press_t),
    );
    let draw_bg = if !enabled {
        with_alpha(bg, 0.5)
    } else {
        lerp_color(bg, pal().hover_tint, 0.10 * hov_t)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(18), draw_bg);
    ui.painter().galley(
        Pos2::new(rect.center().x - g.size().x * 0.5, rect.center().y - g.size().y * 0.5),
        g,
        if enabled { fg } else { with_alpha(fg, 0.6) },
    );
    resp
}

fn m3_tonal_pill_btn(
    ui: &mut egui::Ui,
    label: &str,
    bg: Color32,
    fg: Color32,
    enabled: bool,
) -> egui::Response {
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(12.0), fg);
    let (base_rect, resp) = ui.allocate_exact_size(
        Vec2::new((g.size().x + 28.0).max(74.0), 34.0),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let hov = enabled && resp.hovered();
    let press = enabled && resp.is_pointer_button_down_on();
    if hov {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let hov_t = ui.ctx().animate_bool_with_time(resp.id, hov, 0.18);
    let press_t = ui.ctx().animate_bool_with_time(resp.id.with("press"), press, 0.09);
    let rect = Rect::from_center_size(
        base_rect.center(),
        base_rect.size() * (1.0 - 0.035 * press_t),
    );
    let draw_bg = if !enabled {
        with_alpha(bg, 0.5)
    } else {
        lerp_color(bg, pal().hover_tint, 0.10 * hov_t)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(17), draw_bg);
    ui.painter().galley(
        Pos2::new(rect.center().x - g.size().x * 0.5, rect.center().y - g.size().y * 0.5),
        g,
        if enabled { fg } else { with_alpha(fg, 0.6) },
    );
    resp
}

fn m3_text_btn(ui: &mut egui::Ui, label: &str, col: Color32) -> egui::Response {
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(13.0), col);
    let (rect, resp) = ui.allocate_exact_size(g.size() + Vec2::new(14.0, 8.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let hov_t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.16);
    if hov_t > 0.005 {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(12),
            with_alpha(pal().text, 0.08 * hov_t),
        );
    }
    let draw_col = lerp_color(col, pal().text, hov_t);
    ui.painter().galley(
        Pos2::new(rect.left() + 7.0, rect.center().y - g.size().y * 0.5),
        g,
        draw_col,
    );
    resp
}

fn m3_switch(ui: &mut egui::Ui, t: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(56.0, 32.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let hov_t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.18);
    let p = ui.painter();
    let track = lerp_color(pal().surf_max, pal().primary, t);
    p.rect_filled(rect, CornerRadius::same(16), track);
    if t < 0.5 {
        p.rect_stroke(
            rect,
            CornerRadius::same(16),
            Stroke::new(1.5_f32, pal().outline),
            egui::StrokeKind::Inside,
        );
    }
    let kx = lerp(rect.left() + 16.0, rect.right() - 16.0, t);
    let kpos = Pos2::new(kx, rect.center().y);
    if hov_t > 0.005 {
        p.circle_filled(
            kpos,
            20.0 * (0.85 + 0.15 * hov_t),
            with_alpha(pal().primary, 0.14 * hov_t),
        );
    }
    let kr = lerp(8.5, 11.5, t) + 1.0 * hov_t;
    p.circle_filled(kpos, kr, lerp_color(pal().text_var, pal().on_prim, t));
    if t > 0.55 {
        paint_check(p, kpos, 4.5, pal().primary, 1.8);
    }
    resp
}

fn paint_check(painter: &egui::Painter, center: Pos2, r: f32, col: Color32, width: f32) {
    let p0 = Pos2::new(center.x - r * 0.72, center.y + r * 0.05);
    let p1 = Pos2::new(center.x - r * 0.16, center.y + r * 0.62);
    let p2 = Pos2::new(center.x + r * 0.78, center.y - r * 0.56);
    painter.line_segment([p0, p1], Stroke::new(width, col));
    painter.line_segment([p1, p2], Stroke::new(width, col));
}

fn apply_material_you_style(ctx: &egui::Context, light: bool) {
    let p = if light { M3_LIGHT } else { M3_DARK };
    let mut v = if light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    v.panel_fill = p.bg;
    v.window_fill = p.surf;
    v.override_text_color = Some(p.text);
    v.selection.bg_fill = p.prim_ctr;
    v.selection.stroke = Stroke::new(1.0_f32, p.primary);
    v.widgets.noninteractive.bg_fill = p.surf;
    v.widgets.noninteractive.bg_stroke = Stroke::NONE;
    v.widgets.inactive.bg_fill = p.surf_hi;
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.inactive.corner_radius = CornerRadius::same(14);
    v.widgets.hovered.bg_fill = p.surf_max;
    v.widgets.hovered.corner_radius = CornerRadius::same(14);
    v.widgets.active.bg_fill = p.prim_ctr;
    v.widgets.active.corner_radius = CornerRadius::same(14);
    v.handle_shape = egui::style::HandleShape::Circle;
    ctx.set_visuals(v);
}

pub fn launch_native_gui(
    asar_path: &Path,
    adb_path: Option<&str>,
    initial_mode: Option<TargetMode>,
    initial_advanced: bool,
    initial_ui_mode: Option<&str>,
) -> i32 {
    let mut vp = egui::ViewportBuilder::default()
        .with_inner_size([WIN_W, WIN_H])
        .with_min_inner_size([MIN_W, MIN_H])
        .with_title(APP_TITLE);

    let start_light = is_windows_light_theme();
    if let Ok((rgba, width, height)) = decode_png_rgba(icon_bytes_for_theme(start_light)) {
        vp = vp.with_icon(Arc::new(egui::IconData {
            rgba,
            width,
            height,
        }));
    }

    let options = eframe::NativeOptions {
        viewport: vp,
        centered: true,
        ..Default::default()
    };

    let asar = asar_path.to_path_buf();
    let adb = adb_path.map(|s| s.to_string());
    let ui_mode_owned = initial_ui_mode.map(|s| s.to_string());

    match eframe::run_native(
        APP_TITLE,
        options,
        Box::new(move |cc| {
            Ok(Box::new(UnLinkedApp::new(
                cc,
                asar,
                adb,
                initial_mode,
                initial_advanced,
                ui_mode_owned.as_deref(),
            )))
        }),
    ) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("Failed to open native GUI: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_headset_install_gates() {
        assert!(!evaluate_install_gate(None).allowed);

        let disconnected = AdbStatus::default();
        assert!(evaluate_install_gate(Some(&disconnected)).allowed);

        let unsupported = AdbStatus {
            connected: true,
            supported: false,
            unsupported_reason: Some("Quest 2 unsupported".to_string()),
            ..Default::default()
        };
        assert!(!evaluate_install_gate(Some(&unsupported)).allowed);

        let q3 = AdbStatus {
            connected: true,
            supported: true,
            device_code: Some("eureka".to_string()),
            device_name: Some("Meta Quest 3".to_string()),
            ..Default::default()
        };
        assert!(evaluate_install_gate(Some(&q3)).allowed);
        assert!(evaluate_install_gate_for_mode(Some(&q3), Some(TargetMode::Quest3)).allowed);
        assert!(!evaluate_install_gate_for_mode(Some(&q3), Some(TargetMode::Quest1)).allowed);

        let q1_stock = AdbStatus {
            connected: true,
            supported: true,
            device_code: Some("monterey".to_string()),
            retimed_boot_detected: Some(false),
            ..Default::default()
        };
        let q1_stock_gate = evaluate_install_gate(Some(&q1_stock));
        assert!(!q1_stock_gate.allowed);
        assert!(q1_stock_gate.reason.contains(Q1_DISCORD_CHANNEL));
        assert!(q1_stock_gate.reason.contains(Q1_DISCORD_URL));

        let q1_retimed = AdbStatus {
            connected: true,
            supported: true,
            device_code: Some("monterey".to_string()),
            retimed_boot_detected: Some(true),
            timing_module_installed: Some(false),
            ..Default::default()
        };
        assert!(evaluate_install_gate(Some(&q1_retimed)).allowed);

        let qpro_stock = AdbStatus {
            connected: true,
            supported: true,
            device_code: Some("seacliff".to_string()),
            panel_max_fps: Some(90),
            oc_module: None,
            ..Default::default()
        };
        let qpro_stock_gate = evaluate_install_gate(Some(&qpro_stock));
        assert!(!qpro_stock_gate.allowed);
        assert!(qpro_stock_gate.reason.contains("CreoleVR"));

        let qpro_120 = AdbStatus {
            connected: true,
            supported: true,
            device_code: Some("seacliff".to_string()),
            panel_max_fps: Some(120),
            oc_module: Some("qp_refresh120".to_string()),
            ..Default::default()
        };
        assert!(evaluate_install_gate(Some(&qpro_120)).allowed);

        let qpro_165 = AdbStatus {
            connected: true,
            supported: true,
            device_code: Some("seacliff".to_string()),
            panel_max_fps: Some(180),
            oc_module: Some("qp_refresh165".to_string()),
            ..Default::default()
        };
        assert!(evaluate_install_gate(Some(&qpro_165)).allowed);
    }

    #[test]
    fn defaults_to_meta_link_mode() {
        assert_eq!(
            resolve_initial_ui_mode(None, None, false),
            Some(UiControlMode::MetaLink)
        );
        assert_eq!(
            resolve_initial_ui_mode(Some("app"), None, false),
            Some(UiControlMode::UnLinkedApp)
        );
    }

    #[test]
    fn theme_palette_and_split_visor_icons_are_valid() {
        assert!(!M3_DARK.is_light);
        assert!(M3_LIGHT.is_light);
        assert_ne!(M3_DARK.bg, M3_LIGHT.bg);
        assert_ne!(icon_bytes_for_theme(false), icon_bytes_for_theme(true));
        assert!(decode_png_rgba(icon_bytes_for_theme(false)).is_ok());
        assert!(decode_png_rgba(icon_bytes_for_theme(true)).is_ok());
    }
}
