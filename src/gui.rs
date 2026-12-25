use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontId, Layout, Pos2, Rect, RichText, Sense,
    Stroke, StrokeKind, TextureHandle, Vec2,
};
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
    TargetMode, APP_TITLE, APP_VERSION, ICON_PNG, Q1_DISCORD_CHANNEL, Q1_DISCORD_URL, QPRO_OC_URL,
    QUEST1_PNG, QUEST3_PNG, QUESTPRO_PNG,
};
use crate::diagnostics::{diagnose_latest_log, DiagnoseReport};
use crate::hook::is_watcher_running;
use crate::logger::export_support_log;
use crate::ops::{
    download_adb_action, ensure_forced_five_slices, fix_link_wont_launch, get_full_status,
    inject_hook_action, install_headset_timing_module, install_patch_for_target,
    install_patch_for_target_with_q1_hz, query_asw_enabled, quest3_render_height_for_width,
    remove_patch_for_target, restart_link_service_action, set_asw_action, set_bitrate_action,
    set_encode_width_action, set_hz_action, set_render_resolution_action, start_watcher_action,
    stop_watcher_action, validate_q1_boot_for_target_hz, FullStatus,
    BITRATE_DEFAULT_MBPS, BITRATE_MAX_MBPS, BITRATE_MIN_MBPS, Q3_ENCODE_WIDTH_DEFAULT,
    Q3_MAX_GHOST_FREE_HZ, Q3_RENDER_WIDTH_MAX, Q3_RENDER_WIDTH_MIN, Q3_RENDER_WIDTH_NATIVE,
    Q3_SAFE_HZ_CEILING,
};
use crate::pred::{
    self, ClientTelemetry, PredConfig, PredPreset, MAX_FINE_TUNE_MS, MAX_OFFSET_MS,
    MIN_FINE_TUNE_MS, MIN_OFFSET_MS,
};
use crate::win32::{open_url_in_browser, read_hkcu_remote_headset, reveal_file_in_explorer};

// --- Matte Carbon Studio Palette with Purposeful Hardware Channel Accents ---
const BG_CANVAS: Color32 = Color32::from_rgb(0x0c, 0x0d, 0x10);
const BG_DECK: Color32 = Color32::from_rgb(0x13, 0x15, 0x1b);
const BG_DECK_HOVER: Color32 = Color32::from_rgb(0x18, 0x1b, 0x23);
const BG_TRACK: Color32 = Color32::from_rgb(0x1a, 0x1e, 0x26);
const BG_CONSOLE: Color32 = Color32::from_rgb(0x09, 0x0a, 0x0c);

const HAIRLINE: Color32 = Color32::from_rgb(0x23, 0x28, 0x33);
const HAIRLINE_STRONG: Color32 = Color32::from_rgb(0x34, 0x3b, 0x4b);

const TEXT_HI: Color32 = Color32::from_rgb(0xf0, 0xf2, 0xf6);
const TEXT_MID: Color32 = Color32::from_rgb(0xa2, 0xaa, 0xb8);
const TEXT_LO: Color32 = Color32::from_rgb(0x6c, 0x74, 0x84);

// Channel accents (flat, tactile — zero gradients / zero neon card soup)
const CH_HZ: Color32 = Color32::from_rgb(0x58, 0xb2, 0xf0); // Cerulean sky: Refresh Rate
const CH_HZ_INK: Color32 = Color32::from_rgb(0x08, 0x13, 0x1c);
const CH_STREAM: Color32 = Color32::from_rgb(0x3c, 0xc4, 0x9b); // Emerald-teal: Stream & ASW
const CH_STREAM_INK: Color32 = Color32::from_rgb(0x06, 0x17, 0x12);
const CH_PRED: Color32 = Color32::from_rgb(0x9a, 0x8c, 0xfa); // Periwinkle: Controller Prediction
const CH_PRED_INK: Color32 = Color32::from_rgb(0x10, 0x0c, 0x1f);

const ACCENT_AMBER: Color32 = Color32::from_rgb(0xdf, 0xa2, 0x59);
const ACCENT_AMBER_BG: Color32 = Color32::from_rgb(0x1e, 0x19, 0x12);
const DOT_OK: Color32 = Color32::from_rgb(0x3d, 0xd6, 0x8c);
const DOT_WARN: Color32 = Color32::from_rgb(0xe5, 0xb5, 0x67);
const DOT_ERR: Color32 = Color32::from_rgb(0xe2, 0x6d, 0x76);
const DOT_IDLE: Color32 = Color32::from_rgb(0x4f, 0x56, 0x63);

const MODE_PICKER_W: f32 = 700.0;
const MODE_PICKER_H: f32 = 340.0;
const PICKER_W: f32 = 800.0;
const PICKER_H: f32 = 440.0;
const LEGACY_W: f32 = 500.0;
const LEGACY_H: f32 = 565.0;
const Q3_MINIMAL_W: f32 = 500.0;
const Q3_MINIMAL_H: f32 = 620.0;
const Q3_MAIN_W: f32 = 860.0;
const Q3_MAIN_H: f32 = 532.0;
const Q3_MAIN_WARN_EXTRA_H: f32 = 84.0;
const Q3_ADV_W: f32 = 740.0;
const Q3_ADV_H: f32 = 660.0;

// Prominent Install / Uninstall hero button palettes
const BTN_INSTALL_BG: Color32 = Color32::from_rgb(0x1f, 0x6f, 0xeb);
const BTN_INSTALL_HOVER: Color32 = Color32::from_rgb(0x2f, 0x7f, 0xf9);
const BTN_INSTALL_BORDER: Color32 = Color32::from_rgb(0x3d, 0x8b, 0xfd);
const BTN_INSTALL_INK: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);

const BTN_UNINSTALL_BG: Color32 = Color32::from_rgb(0x35, 0x19, 0x1d);
const BTN_UNINSTALL_HOVER: Color32 = Color32::from_rgb(0x46, 0x20, 0x26);
const BTN_UNINSTALL_BORDER: Color32 = Color32::from_rgb(0x8f, 0x35, 0x3d);
const BTN_UNINSTALL_INK: Color32 = Color32::from_rgb(0xff, 0x85, 0x89);
const MIN_W: f32 = 460.0;
const MIN_H: f32 = 420.0;
const DIAG_EXTRA_H: f32 = 220.0;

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
    initial_mode: Option<TargetMode>,
    initial_advanced: bool,
) -> Option<UiControlMode> {
    if let Some(m) = cli_ui_mode {
        if m.eq_ignore_ascii_case("choose") {
            return None;
        }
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
    if saved.is_some() {
        return saved;
    }
    let _ = initial_mode;
    Some(UiControlMode::MetaLink)
}

struct ResolutionPreset {
    label: &'static str,
    width: Option<u32>, // None = Automatic
}

const Q3_RES_PRESETS: &[ResolutionPreset] = &[
    ResolutionPreset { label: "Auto", width: None },
    ResolutionPreset { label: "Scaled 3104", width: Some(3104) },
    ResolutionPreset { label: "Native 4128", width: Some(Q3_RENDER_WIDTH_NATIVE) },
    ResolutionPreset { label: "High 4864", width: Some(4864) },
    ResolutionPreset { label: "Max 5408", width: Some(Q3_RENDER_WIDTH_MAX) },
];

const Q3_ENCODE_PRESETS: &[(&str, Option<u32>)] = &[
    ("Auto", None),
    ("2784", Some(2784)),
    ("3104", Some(3104)),
    ("3664", Some(3664)),
    ("4096", Some(4096)),
];

struct BitratePreset {
    label: &'static str,
    mbps: u32,
}

const BITRATE_PRESETS: &[BitratePreset] = &[
    BitratePreset { label: "Low", mbps: 150 },
    BitratePreset { label: "Balanced", mbps: 200 },
    BitratePreset { label: "Sharp", mbps: 250 },
    BitratePreset { label: "Max", mbps: 300 },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallGate {
    pub allowed: bool,
    pub reason: String,
}

#[cfg(test)]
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
            reason: "Checking status...".to_string(),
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
                    "Connected headset is {} ({dev_code}), not {}. Switch mode first.",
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
        .map_err(|e| format!("Failed to decode PNG header: {e}"))?;
    let mut raw = vec![0u8; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut raw)
        .map_err(|e| format!("Failed to decode PNG frame: {e}"))?;
    let pixels = (info.width as usize) * (info.height as usize);
    let data = &raw[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity(pixels * 4);
            for c in data.chunks_exact(3) {
                out.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity(pixels * 4);
            for c in data.chunks_exact(2) {
                out.extend_from_slice(&[c[0], c[0], c[0], c[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity(pixels * 4);
            for &g in data {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        other => return Err(format!("Unsupported PNG color type: {other:?}")),
    };
    Ok((rgba, info.width, info.height))
}

fn load_tex(ctx: &egui::Context, name: &str, bytes: &[u8]) -> Option<TextureHandle> {
    decode_png_rgba(bytes).ok().map(|(rgba, w, h)| {
        let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
        ctx.load_texture(name, img, egui::TextureOptions::LINEAR)
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BusyKind {
    Idle,
    InitialCheck,
    Refreshing,
    Action { label: String },
    Diagnosing,
    ExportingLog,
}

enum BgEvent {
    StatusReady(FullStatus),
    ActionFinished {
        title: String,
        ok: bool,
        logs: Vec<String>,
        status: FullStatus,
    },
    DiagnoseReady(DiagnoseReport),
    ExportFinished(Result<PathBuf, String>),
}

struct ToastNotice {
    ok: bool,
    title: String,
    detail: String,
}

pub struct UnLinkedApp {
    asar_path: PathBuf,
    adb_path: Option<String>,
    adb_auto_download_tried: bool,
    show_q1_stock_prompt: bool,
    q1_prompt_error: Option<(u32, String)>,
    ui_mode: Option<UiControlMode>,
    selected_mode: Option<TargetMode>,
    q3_advanced_open: bool,
    tx: Sender<BgEvent>,
    rx: Receiver<BgEvent>,
    busy: BusyKind,
    status: Option<FullStatus>,
    diag: Option<DiagnoseReport>,
    icon_tex: Option<TextureHandle>,
    q1_tex: Option<TextureHandle>,
    qpro_tex: Option<TextureHandle>,
    q3_tex: Option<TextureHandle>,
    toast: Option<ToastNotice>,
    show_diagnostics: bool,
    tech_log: String,
    // Refresh rate + Rendering Resolution + Stream Quality (Bitrate / H.264 / Encode / ASW)
    custom_hz_input: String,
    app_width_auto: bool,
    app_width: u32,
    encode_width_opt: Option<u32>,
    pending_service_restart: bool,
    forced_slices_upgraded: bool,
    bitrate_was_over_cap: bool,
    bitrate_mbps: u32,
    bitrate_note: Option<String>,
    res_note: Option<String>,
    hevc_was_on: bool,
    asw_enabled: bool,
    asw_note: Option<String>,
    // Controller Prediction
    pred_cfg: PredConfig,
    pred_active_hz: u32,
    pred_telemetry: Vec<ClientTelemetry>,
    pred_last_poll: Instant,
    pred_note: Option<(bool, String)>,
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
        apply_studio_style(&cc.egui_ctx);
        sync_unlinked_exe_path_if_installed();
        let ui_mode = resolve_initial_ui_mode(initial_ui_mode, initial_mode, initial_advanced);

        let icon_tex = load_tex(&cc.egui_ctx, "ul-icon", ICON_PNG);
        let q1_tex = load_tex(&cc.egui_ctx, "ul-q1", QUEST1_PNG);
        let qpro_tex = load_tex(&cc.egui_ctx, "ul-qpro", QUESTPRO_PNG);
        let q3_tex = load_tex(&cc.egui_ctx, "ul-q3", QUEST3_PNG);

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
        let bitrate_was_over_cap = reg.bitrate_mbps.is_some_and(|b| b > BITRATE_MAX_MBPS);
        let bitrate_mbps = reg
            .bitrate_mbps
            .filter(|&b| b > 0)
            .unwrap_or(BITRATE_DEFAULT_MBPS)
            .clamp(BITRATE_MIN_MBPS, BITRATE_MAX_MBPS);
        let hevc_was_on = reg.hevc == Some(1);
        let forced_slices_upgraded = if initial_mode == Some(TargetMode::Quest3) {
            matches!(ensure_forced_five_slices(), Ok(true))
        } else {
            false
        };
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
        let mut app = Self {
            asar_path,
            adb_path,
            adb_auto_download_tried: false,
            show_q1_stock_prompt: false,
            q1_prompt_error: None,
            ui_mode,
            selected_mode: initial_mode,
            q3_advanced_open: initial_mode == Some(TargetMode::Quest3)
                && initial_advanced
                && ui_mode == Some(UiControlMode::UnLinkedApp),
            tx,
            rx,
            busy: BusyKind::Idle,
            status: None,
            diag: None,
            icon_tex,
            q1_tex,
            qpro_tex,
            q3_tex,
            toast: None,
            show_diagnostics: false,
            tech_log: "Ready.".to_string(),
            custom_hz_input: pred_active_hz.to_string(),
            app_width_auto,
            app_width,
            encode_width_opt,
            pending_service_restart: forced_slices_upgraded,
            forced_slices_upgraded,
            bitrate_was_over_cap,
            bitrate_mbps,
            bitrate_note: None,
            res_note: None,
            hevc_was_on,
            asw_enabled,
            asw_note: None,
            pred_cfg,
            pred_active_hz,
            pred_telemetry: Vec::new(),
            pred_last_poll: Instant::now() - Duration::from_secs(10),
            pred_note: None,
            pred_gui_stop,
            pred_gui_thread,
        };
        app.spawn_refresh_status(&cc.egui_ctx);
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
        self.busy != BusyKind::Idle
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
        while let Ok(ev) = self.rx.try_recv() {
            self.busy = BusyKind::Idle;
            match ev {
                BgEvent::StatusReady(status) => {
                    if let Some(b) = status.registry.bitrate_mbps {
                        self.bitrate_was_over_cap = b > BITRATE_MAX_MBPS;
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
                    self.hevc_was_on = status.registry.hevc == Some(1);
                    if !status.adb.adb_found
                        && self.adb_path.is_none()
                        && !self.adb_auto_download_tried
                    {
                        self.adb_auto_download_tried = true;
                        start_adb_download = true;
                    }
                    if let Some((wanted_hz, _)) = self.q1_prompt_error {
                        if status.adb.connected
                            && status.adb.device_code.as_deref() == Some("monterey")
                            && validate_q1_boot_for_target_hz(&status.adb, Some(wanted_hz)).is_ok()
                        {
                            self.q1_prompt_error = None;
                        }
                    }
                    self.status = Some(status);
                }
                BgEvent::ActionFinished {
                    title,
                    ok,
                    logs,
                    status,
                } => {
                    self.append_log(&logs);
                    let detail = if ok {
                        logs.iter()
                            .rev()
                            .find(|l| !l.trim().is_empty() && !l.starts_with("IMPORTANT:"))
                            .cloned()
                            .unwrap_or_else(|| "Done.".to_string())
                    } else {
                        logs.first()
                            .cloned()
                            .unwrap_or_else(|| "Action failed. Open Diagnostics.".to_string())
                    };
                    self.pred_active_hz = pred::active_link_hz();
                    self.custom_hz_input = self.pred_active_hz.to_string();
                    if ok && title == "Restart Link Service" {
                        self.pending_service_restart = false;
                        self.forced_slices_upgraded = false;
                        self.res_note = Some("Active!".to_string());
                    }
                    // Only show the bottom toast bar on failures — successful actions already update
                    // status cards live and keep full output inside Diagnostics.
                    if ok {
                        self.toast = None;
                    } else {
                        self.toast = Some(ToastNotice { ok, title, detail });
                    }
                    if let Some((wanted_hz, _)) = self.q1_prompt_error {
                        if status.adb.connected
                            && status.adb.device_code.as_deref() == Some("monterey")
                            && validate_q1_boot_for_target_hz(&status.adb, Some(wanted_hz)).is_ok()
                        {
                            self.q1_prompt_error = None;
                        }
                    }
                    self.status = Some(status);
                }
                BgEvent::DiagnoseReady(rep) => {
                    self.diag = Some(rep);
                }
                BgEvent::ExportFinished(res) => match res {
                    Ok(path) => {
                        let msg = format!("Saved to {}", path.display());
                        self.append_log(std::slice::from_ref(&msg));
                        self.toast = Some(ToastNotice {
                            ok: true,
                            title: "Support Log Saved".to_string(),
                            detail: msg,
                        });
                        reveal_file_in_explorer(&path);
                    }
                    Err(e) => {
                        self.append_log(std::slice::from_ref(&e));
                        self.toast = Some(ToastNotice {
                            ok: false,
                            title: "Export Failed".to_string(),
                            detail: e,
                        });
                    }
                },
            }
        }
        if start_adb_download && !self.is_busy() {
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

    fn resize_for_view(&self, ctx: &egui::Context, mode: Option<TargetMode>, diag: bool) {
        let extra = if diag { DIAG_EXTRA_H } else { 0.0 };
        let (w, h) = match (self.ui_mode, mode) {
            (None, None) => (MODE_PICKER_W, MODE_PICKER_H + extra),
            (_, None) => (PICKER_W, PICKER_H + extra),
            (Some(UiControlMode::MetaLink), Some(TargetMode::Quest3)) => {
                (Q3_MINIMAL_W, Q3_MINIMAL_H + extra)
            }
            (_, Some(TargetMode::Quest3)) if self.q3_advanced_open => (Q3_ADV_W, Q3_ADV_H + extra),
            (_, Some(TargetMode::Quest3)) => {
                let warn_extra = if self.pred_active_hz > Q3_SAFE_HZ_CEILING {
                    Q3_MAIN_WARN_EXTRA_H
                } else {
                    0.0
                };
                (Q3_MAIN_W, Q3_MAIN_H + warn_extra + extra)
            }
            (_, Some(TargetMode::Quest1 | TargetMode::QuestPro)) => (LEGACY_W, LEGACY_H + extra),
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(w, h)));
    }

    fn switch_ui_mode(&mut self, ctx: &egui::Context, new_mode: UiControlMode) {
        self.ui_mode = Some(new_mode);
        if new_mode == UiControlMode::MetaLink {
            self.q3_advanced_open = false;
        }
        let _ = save_ui_mode_preference(new_mode.as_str());
        self.toast = None;
        self.resize_for_view(ctx, self.selected_mode, self.show_diagnostics);
    }

    // --- VIEW 0: First-Launch Control Mode Choice ---
    fn render_mode_choice(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(ref tex) = self.icon_tex {
                ui.add(egui::Image::new(tex).fit_to_exact_size(Vec2::splat(22.0)));
                ui.add_space(6.0);
            }
            ui.label(
                RichText::new(APP_TITLE)
                    .size(16.0)
                    .strong()
                    .color(TEXT_HI),
            );
            ui.add_space(6.0);
            ui.label(RichText::new(APP_VERSION).size(10.5).color(TEXT_LO));
        });

        ui.add_space(18.0);
        ui.label(
            RichText::new("Choose how you want to control UnLinked")
                .size(20.0)
                .strong()
                .color(TEXT_HI),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new("You can switch anytime from the top bar.")
                .size(11.5)
                .color(TEXT_MID),
        );
        ui.add_space(18.0);

        let gap = 14.0;
        let col_w = ((ui.available_width() - gap) / 2.0).max(260.0);
        let card_h = 152.0;
        let mut picked: Option<UiControlMode> = None;

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;

            // Card 1: Control inside Meta Horizon Link (Recommended)
            ui.allocate_ui_with_layout(
                Vec2::new(col_w, card_h),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.set_width(col_w);
                    egui::Frame::new()
                        .fill(BG_DECK)
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x2c, 0x45, 0x5c)))
                        .corner_radius(CornerRadius::same(11))
                        .inner_margin(egui::Margin::symmetric(18, 16))
                        .show(ui, |ui| {
                            let inner_w = (col_w - 36.0).max(200.0);
                            ui.set_width(inner_w);
                            ui.set_min_height(card_h - 32.0);

                            ui.horizontal(|ui| {
                                paint_accent_bar(ui, CH_HZ);
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("Meta Horizon Link")
                                        .size(14.5)
                                        .strong()
                                        .color(TEXT_HI),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    paint_pill_tag(ui, "RECOMMENDED", CH_HZ);
                                });
                            });
                            ui.add_space(24.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("Minimal app. Settings live inside Link.")
                                        .size(12.0)
                                        .color(TEXT_MID),
                                );
                            });
                            ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                                if accent_btn(
                                    ui,
                                    "Use Meta Horizon Link",
                                    inner_w,
                                    true,
                                    CH_HZ,
                                    CH_HZ_INK,
                                )
                                .clicked()
                                {
                                    picked = Some(UiControlMode::MetaLink);
                                }
                            });
                        });
                },
            );

            ui.add_space(gap);

            // Card 2: Control inside UnLinked App
            ui.allocate_ui_with_layout(
                Vec2::new(col_w, card_h),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.set_width(col_w);
                    egui::Frame::new()
                        .fill(BG_DECK)
                        .stroke(Stroke::new(1.0_f32, HAIRLINE))
                        .corner_radius(CornerRadius::same(11))
                        .inner_margin(egui::Margin::symmetric(18, 16))
                        .show(ui, |ui| {
                            let inner_w = (col_w - 36.0).max(200.0);
                            ui.set_width(inner_w);
                            ui.set_min_height(card_h - 32.0);

                            ui.horizontal(|ui| {
                                paint_accent_bar(ui, CH_STREAM);
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("UnLinked App")
                                        .size(14.5)
                                        .strong()
                                        .color(TEXT_HI),
                                );
                            });
                            ui.add_space(24.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("All controls live inside this app.")
                                        .size(12.0)
                                        .color(TEXT_MID),
                                );
                            });
                            ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                                if secondary_btn(ui, "Use UnLinked App", inner_w, true, false)
                                    .clicked()
                                {
                                    picked = Some(UiControlMode::UnLinkedApp);
                                }
                            });
                        });
                },
            );
        });

        if let Some(choice) = picked {
            self.switch_ui_mode(ctx, choice);
        }
    }

    // --- VIEW 1: 3-Column Headset Showcase Picker ---
    fn render_picker(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(ref tex) = self.icon_tex {
                ui.add(egui::Image::new(tex).fit_to_exact_size(Vec2::splat(22.0)));
                ui.add_space(6.0);
            }
            ui.label(
                RichText::new(APP_TITLE)
                    .size(16.0)
                    .strong()
                    .color(TEXT_HI),
            );
            ui.add_space(6.0);
            ui.label(RichText::new(APP_VERSION).size(10.5).color(TEXT_LO));

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let lbl = if self.busy == BusyKind::Refreshing {
                    "Checking..."
                } else {
                    "Refresh"
                };
                if ghost_btn(ui, lbl, !self.is_busy()).clicked() {
                    self.spawn_refresh_status(ctx);
                }
                ui.add_space(8.0);
                self.render_control_mode_menu(ctx, ui);
                ui.add_space(10.0);
                let (dot, txt) = match self.status.as_ref().map(|s| &s.adb) {
                    None => (DOT_IDLE, "Checking USB"),
                    Some(a) if a.connected && a.supported => (DOT_OK, "Headset connected"),
                    Some(a) if a.connected => (DOT_ERR, "Unsupported device"),
                    Some(_) => (DOT_IDLE, "No USB headset"),
                };
                ui.label(RichText::new(txt).size(11.0).color(TEXT_LO));
                ui.add_space(4.0);
                paint_dot(ui, dot);
            });
        });

        ui.add_space(20.0);
        ui.label(
            RichText::new("Select your headset")
                .size(20.0)
                .strong()
                .color(TEXT_HI),
        );
        ui.add_space(3.0);
        ui.label(
            RichText::new("Unlock refresh rates, tune Link bitrate & ASW, and adjust controller prediction.")
                .size(12.0)
                .color(TEXT_MID),
        );
        ui.add_space(18.0);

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

        let gap = 14.0;
        let col_w = ((ui.available_width() - gap * 2.0) / 3.0).max(170.0);
        let tile_h = 256.0;

        let items: [(TargetMode, &str, &str, &str, Color32); 3] = [
            (TargetMode::Quest1, "Quest 1", "90 - 104 Hz", "Needs root + boot patch", CH_PRED),
            (TargetMode::QuestPro, "Quest Pro", "100 - 180 Hz", "Needs root + OC module", CH_STREAM),
            (TargetMode::Quest3, "Quest 3", "144 - 240 Hz", "No root required", CH_HZ),
        ];

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (mode, title, hz_label, note, tint) in items {
                let installed = self
                    .status
                    .as_ref()
                    .is_some_and(|st| st.is_mode_installed(mode));
                let detected = detected_mode == Some(mode);
                let tex = self.headset_tex(mode);
                if headset_showcase_tile(
                    ui,
                    Vec2::new(col_w, tile_h),
                    tex,
                    title,
                    hz_label,
                    note,
                    tint,
                    installed,
                    detected,
                ) {
                    self.selected_mode = Some(mode);
                    self.q3_advanced_open = false;
                    self.toast = None;
                    if mode == TargetMode::Quest3 && matches!(ensure_forced_five_slices(), Ok(true)) {
                        self.forced_slices_upgraded = true;
                        self.pending_service_restart = true;
                    }
                    self.resize_for_view(ctx, Some(mode), self.show_diagnostics);
                }
            }
        });
    }

    // --- VIEW 2: Quest 3 Clean Main View / Advanced Submenu OR Original Simple Quest 1 / Quest Pro View ---
    fn render_studio(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, mode: TargetMode) {
        if mode != TargetMode::Quest3 {
            self.render_legacy_view(ctx, ui, mode);
            return;
        }
        self.poll_prediction_telemetry(ctx);

        if self.ui_mode == Some(UiControlMode::MetaLink) {
            self.render_q3_minimal_view(ctx, ui);
            return;
        }

        if self.q3_advanced_open {
            self.render_q3_advanced_view(ctx, ui);
            return;
        }

        // Top nav bar (pure ASCII '<' — zero tofu boxes)
        ui.horizontal(|ui| {
            if link_btn(ui, "< Headsets", !self.is_busy(), TEXT_MID, TEXT_HI).clicked() {
                self.selected_mode = None;
                self.q3_advanced_open = false;
                self.toast = None;
                self.resize_for_view(ctx, None, self.show_diagnostics);
            }
            ui.add_space(10.0);
            self.render_control_mode_menu(ctx, ui);

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{} Hz", self.pred_active_hz))
                        .size(11.0)
                        .strong()
                        .color(if self.pred_active_hz > Q3_SAFE_HZ_CEILING {
                            ACCENT_AMBER
                        } else {
                            CH_HZ
                        }),
                );
                ui.label(RichText::new("Target:").size(11.0).color(TEXT_LO));
                ui.add_space(12.0);

                let (svc_dot, svc_lbl) = match &self.status {
                    None => (DOT_IDLE, "OVRService"),
                    Some(s) if s.ovr_service == "RUNNING" => (DOT_OK, "OVRService"),
                    Some(_) => (DOT_ERR, "OVRService stopped"),
                };
                ui.label(RichText::new(svc_lbl).size(11.0).color(TEXT_MID));
                ui.add_space(4.0);
                paint_dot(ui, svc_dot);
                ui.add_space(12.0);

                let (usb_dot, usb_lbl) = match self.status.as_ref().map(|s| &s.adb) {
                    None => (DOT_IDLE, "USB"),
                    Some(a) if a.connected && a.supported => (DOT_OK, "USB ready"),
                    Some(a) if a.connected => (DOT_ERR, "USB mismatch"),
                    Some(_) => (DOT_IDLE, "No USB"),
                };
                ui.label(RichText::new(usb_lbl).size(11.0).color(TEXT_MID));
                ui.add_space(4.0);
                paint_dot(ui, usb_dot);
            });
        });

        ui.add_space(10.0);
        paint_hairline(ui);
        ui.add_space(14.0);

        let total_w = ui.available_width();
        let left_w = 228.0;
        let col_gap = 20.0;
        let right_w = (total_w - left_w - col_gap).max(460.0);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;

            ui.allocate_ui_with_layout(
                Vec2::new(left_w, 340.0),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.set_width(left_w);
                    self.render_q3_hero_rail(ctx, ui, left_w);
                },
            );

            ui.add_space(col_gap);

            ui.allocate_ui_with_layout(
                Vec2::new(right_w, 340.0),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.set_width(right_w);
                    self.render_q3_setup_panel(ctx, ui, right_w);
                    ui.add_space(12.0);
                    self.render_refresh_rate_panel(ctx, ui, mode, right_w);
                    ui.add_space(12.0);
                    self.render_q3_advanced_launcher(ctx, ui, right_w);
                },
            );
        });
    }

    // --- Quest 3 Minimal View (when controlling directly inside Meta Horizon Link) ---
    fn render_q3_minimal_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if link_btn(ui, "< Headsets", !self.is_busy(), TEXT_MID, TEXT_HI).clicked() {
                self.selected_mode = None;
                self.show_q1_stock_prompt = false;
                self.toast = None;
                self.resize_for_view(ctx, None, self.show_diagnostics);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.render_control_mode_menu(ctx, ui);
                ui.add_space(8.0);
                ui.label(RichText::new("Meta Quest 3").size(11.0).color(CH_HZ));
            });
        });

        ui.add_space(10.0);
        paint_hairline(ui);
        ui.add_space(12.0);

        let full_w = ui.available_width();
        let img_rect = ui.allocate_space(Vec2::new(full_w, 128.0)).1;
        paint_oval_shadow(ui, Pos2::new(img_rect.center().x, img_rect.bottom() - 8.0), 70.0, 8.0);
        if let Some(tex) = self.headset_tex(TargetMode::Quest3) {
            let max_s = Vec2::new(210.0, 118.0);
            let ts = tex.size_vec2();
            let scale = (max_s.x / ts.x).min(max_s.y / ts.y);
            let draw_size = ts * scale;
            let draw_rect =
                Rect::from_center_size(img_rect.center() - Vec2::new(0.0, 5.0), draw_size);
            ui.painter().image(
                tex.id(),
                draw_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        let installed = self
            .status
            .as_ref()
            .is_some_and(|s| s.is_mode_installed(TargetMode::Quest3));
        let svc_running = self
            .status
            .as_ref()
            .is_some_and(|s| s.ovr_service == "RUNNING");
        let gate = evaluate_install_gate_for_mode(
            self.status.as_ref().map(|s| &s.adb),
            Some(TargetMode::Quest3),
        );

        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("Meta Quest 3")
                    .size(18.0)
                    .strong()
                    .color(TEXT_HI),
            );
            ui.label(
                RichText::new("144 - 240 Hz + Custom  |  No root required")
                    .size(11.5)
                    .color(CH_HZ),
            );
            ui.add_space(4.0);
            let status_txt = format!(
                "{}  |  {}  |  Target {} Hz",
                if installed { "Patch installed" } else { "Not installed" },
                if svc_running { "OVRService running" } else { "OVRService stopped" },
                self.pred_active_hz
            );
            ui.label(
                RichText::new(status_txt)
                    .size(10.5)
                    .color(if installed && svc_running { DOT_OK } else { TEXT_MID }),
            );
        });

        ui.add_space(12.0);

        let can_act = !self.is_busy();
        if let BusyKind::Action { ref label } = self.busy {
            secondary_btn(ui, label, full_w, false, true);
        } else if installed {
            if hero_btn(
                ui,
                "Uninstall Meta Quest 3 Patch",
                full_w,
                40.0,
                can_act,
                BTN_UNINSTALL_BG,
                BTN_UNINSTALL_HOVER,
                BTN_UNINSTALL_BORDER,
                BTN_UNINSTALL_INK,
            )
            .clicked()
            {
                self.spawn_action(ctx, "Uninstall Patch", "Uninstalling...", move |asar, adb| {
                    remove_patch_for_target(asar, adb, Some(TargetMode::Quest3), true)
                });
            }
        } else {
            let btn = hero_btn(
                ui,
                "Install Meta Quest 3 Patch",
                full_w,
                40.0,
                can_act && gate.allowed,
                BTN_INSTALL_BG,
                BTN_INSTALL_HOVER,
                BTN_INSTALL_BORDER,
                BTN_INSTALL_INK,
            );
            let btn = if !gate.allowed && !gate.reason.is_empty() {
                btn.on_disabled_hover_text(&gate.reason)
            } else {
                btn
            };
            if btn.clicked() {
                self.spawn_action(ctx, "Install Patch", "Installing...", move |asar, adb| {
                    install_patch_for_target(asar, adb, Some(TargetMode::Quest3), false, true)
                });
            }
        }

        ui.add_space(10.0);

        // High-Hz Mode compact deck
        let (high_hz_on, hz_dot, hz_state_txt, hz_state_col, watcher_running) =
            match self.status.as_ref().map(|s| &s.hook) {
                None => (false, DOT_IDLE, "Checking", TEXT_LO, false),
                Some(h) if h.hook_loaded == Some(true) => {
                    (true, DOT_OK, "Active", DOT_OK, h.watcher_running)
                }
                Some(h) if !h.ovr_running => {
                    (false, DOT_IDLE, "Link closed", TEXT_LO, h.watcher_running)
                }
                Some(h) => (false, DOT_WARN, "Not enabled", ACCENT_AMBER, h.watcher_running),
            };

        let mut do_enable = false;
        let mut do_watch = false;
        let mut do_stop_watch = false;

        deck_frame().show(ui, |ui| {
            let inner_w = (full_w - 32.0).max(200.0);
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((inner_w - 178.0).max(160.0));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("High-Hz Mode").size(12.0).strong().color(TEXT_HI));
                        ui.add_space(6.0);
                        paint_dot(ui, hz_dot);
                        ui.add_space(3.0);
                        ui.label(RichText::new(hz_state_txt).size(10.5).color(hz_state_col));
                    });
                    ui.label(
                        RichText::new("Unlocks >120 Hz & keeps prediction active.")
                            .size(10.0)
                            .color(TEXT_LO),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if high_hz_on {
                        if watcher_running {
                            if secondary_btn(ui, "Stop Auto-Enable", 148.0, can_act, false).clicked() {
                                do_stop_watch = true;
                            }
                        } else if compact_btn(ui, "Keep Active", 148.0, can_act).clicked() {
                            do_watch = true;
                        }
                    } else if accent_btn(
                        ui,
                        "Enable High-Hz Mode",
                        152.0,
                        can_act,
                        ACCENT_AMBER,
                        CH_HZ_INK,
                    )
                    .clicked()
                    {
                        do_enable = true;
                    }
                });
            });
        });

        if do_enable {
            self.spawn_action(ctx, "High-Hz Mode", "Enabling...", |_, _| inject_hook_action());
        } else if do_stop_watch {
            self.spawn_action(ctx, "Auto-Enable", "Stopping...", |_, _| stop_watcher_action());
        } else if do_watch {
            self.spawn_action(ctx, "Auto-Enable", "Starting...", |_, _| start_watcher_action());
        }

        ui.add_space(10.0);

        // Pointer to Meta Horizon Link built-in controls
        deck_frame().show(ui, |ui| {
            let inner_w = (full_w - 32.0).max(200.0);
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                paint_accent_bar(ui, CH_HZ);
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Control Inside Meta Horizon Link")
                        .size(12.0)
                        .strong()
                        .color(TEXT_HI),
                );
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new("Open Devices -> Meta Quest 3 -> Graphics Preferences in Link.")
                    .size(10.5)
                    .color(TEXT_MID),
            );
        });

        ui.add_space(10.0);

        // Compact USB status row
        let adb_found = self.status.as_ref().is_none_or(|s| s.adb.adb_found);
        let usb_connected = self.status.as_ref().is_some_and(|s| s.adb.connected);
        let mut do_dl_adb_q3 = false;
        deck_frame().show(ui, |ui| {
            let inner_w = (full_w - 32.0).max(200.0);
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                paint_dot(
                    ui,
                    if usb_connected {
                        DOT_OK
                    } else if !adb_found {
                        DOT_WARN
                    } else {
                        DOT_IDLE
                    },
                );
                ui.add_space(5.0);
                ui.label(
                    RichText::new(if usb_connected {
                        "Quest 3 USB ready (auto display scaling >207 Hz)"
                    } else if !adb_found {
                        "ADB missing — click Download ADB to install official platform-tools"
                    } else {
                        "Connect Quest 3 via USB (ADB) to push >120 Hz settings"
                    })
                    .size(10.5)
                    .color(if usb_connected { TEXT_HI } else { TEXT_MID }),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !adb_found {
                        if link_btn(ui, "Download ADB", can_act, CH_HZ, TEXT_HI).clicked() {
                            do_dl_adb_q3 = true;
                        }
                    } else if link_btn(ui, "Refresh", can_act, TEXT_LO, TEXT_HI).clicked() {
                        self.spawn_refresh_status(ctx);
                    }
                });
            });
        });
        if do_dl_adb_q3 {
            self.spawn_action(ctx, "Download ADB", "Downloading ADB...", |_, _| {
                download_adb_action()
            });
        }
    }

    // --- Quest 3 Dedicated "Advanced" Submenu (Resolution, Stream Quality, ASW, Controller Prediction) ---
    fn render_q3_advanced_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if link_btn(ui, "< Meta Quest 3", !self.is_busy(), TEXT_MID, TEXT_HI).clicked() {
                self.q3_advanced_open = false;
                self.toast = None;
                self.resize_for_view(ctx, Some(TargetMode::Quest3), self.show_diagnostics);
            }

            ui.add_space(8.0);
            ui.label(
                RichText::new("Advanced Settings")
                    .size(12.0)
                    .strong()
                    .color(TEXT_HI),
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{} Hz", self.pred_active_hz))
                        .size(11.0)
                        .strong()
                        .color(if self.pred_active_hz > Q3_SAFE_HZ_CEILING {
                            ACCENT_AMBER
                        } else {
                            CH_HZ
                        }),
                );
                ui.label(RichText::new("Target:").size(11.0).color(TEXT_LO));
                ui.add_space(12.0);

                let (svc_dot, svc_lbl) = match &self.status {
                    None => (DOT_IDLE, "OVRService"),
                    Some(s) if s.ovr_service == "RUNNING" => (DOT_OK, "OVRService"),
                    Some(_) => (DOT_ERR, "OVRService stopped"),
                };
                ui.label(RichText::new(svc_lbl).size(11.0).color(TEXT_MID));
                ui.add_space(4.0);
                paint_dot(ui, svc_dot);
            });
        });

        ui.add_space(10.0);
        paint_hairline(ui);
        ui.add_space(12.0);

        let full_w = ui.available_width().max(520.0);
        self.render_stream_quality_panel(ctx, ui, full_w);
        ui.add_space(12.0);
        self.render_prediction_panel(ui, full_w);
    }

    // --- Quest 3 Clean Left Hero Rail (Cutout + USB status) ---
    fn render_q3_hero_rail(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, width: f32) {
        let img_rect = ui.allocate_space(Vec2::new(width, 154.0)).1;
        let shadow_center = Pos2::new(img_rect.center().x, img_rect.bottom() - 10.0);
        paint_oval_shadow(ui, shadow_center, 74.0, 9.0);
        if let Some(tex) = self.headset_tex(TargetMode::Quest3) {
            let max_s = Vec2::new(width - 12.0, 140.0);
            let ts = tex.size_vec2();
            let scale = (max_s.x / ts.x).min(max_s.y / ts.y);
            let draw_size = ts * scale;
            let draw_rect =
                Rect::from_center_size(img_rect.center() - Vec2::new(0.0, 6.0), draw_size);
            ui.painter().image(
                tex.id(),
                draw_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(TargetMode::Quest3.display_name())
                    .size(16.5)
                    .strong()
                    .color(TEXT_HI),
            );
            ui.label(RichText::new("144 - 240 Hz + Custom").size(11.5).color(CH_HZ));
        });

        ui.add_space(16.0);
        paint_hairline(ui);
        ui.add_space(12.0);

        let can_act = !self.is_busy();
        let usb_connected = self.status.as_ref().is_some_and(|s| s.adb.connected);
        ui.horizontal(|ui| {
            paint_dot(ui, if usb_connected { DOT_OK } else { DOT_IDLE });
            ui.add_space(5.0);
            ui.label(
                RichText::new(if usb_connected {
                    "Quest 3 USB ready"
                } else {
                    "USB not connected"
                })
                .size(11.0)
                .color(if usb_connected { TEXT_HI } else { TEXT_MID }),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if link_btn(ui, "Refresh", can_act, TEXT_LO, TEXT_HI).clicked() {
                    self.spawn_refresh_status(ctx);
                }
            });
        });
        ui.add_space(4.0);
        ui.label(
            RichText::new(if usb_connected {
                "Display scaling switches automatically above 207 Hz."
            } else {
                "Plug in via USB with Debugging enabled to push >120 Hz settings to Quest 3."
            })
            .size(10.0)
            .color(TEXT_LO),
        );
    }

    // --- Quest 3 Clean Setup Card (Link App Patch + High-Hz Mode) ---
    fn render_q3_setup_panel(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, width: f32) {
        let installed = self
            .status
            .as_ref()
            .is_some_and(|s| s.is_mode_installed(TargetMode::Quest3));
        let gate = evaluate_install_gate_for_mode(
            self.status.as_ref().map(|s| &s.adb),
            Some(TargetMode::Quest3),
        );
        let (high_hz_on, hz_dot, hz_state_txt, hz_state_col, watcher_running) =
            match self.status.as_ref().map(|s| &s.hook) {
                None => (false, DOT_IDLE, "Checking", TEXT_LO, false),
                Some(h) if h.hook_loaded == Some(true) => {
                    (true, DOT_OK, "Active", DOT_OK, h.watcher_running)
                }
                Some(h) if !h.ovr_running => {
                    (false, DOT_IDLE, "Link closed", TEXT_LO, h.watcher_running)
                }
                Some(h) => (false, DOT_WARN, "Not enabled", ACCENT_AMBER, h.watcher_running),
            };
        let can_act = !self.is_busy();

        let mut do_install = false;
        let mut do_uninstall = false;
        let mut do_enable = false;
        let mut do_watch = false;
        let mut do_stop_watch = false;

        deck_frame().show(ui, |ui| {
            let inner_w = (width - 32.0).max(200.0);
            ui.set_width(inner_w);

            // Row 1: Link App Patch
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((inner_w - 175.0).max(160.0));
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Link App Patch")
                                .size(12.5)
                                .strong()
                                .color(TEXT_HI),
                        );
                        ui.add_space(6.0);
                        paint_dot(ui, if installed { DOT_OK } else { DOT_IDLE });
                        ui.add_space(3.0);
                        ui.label(
                            RichText::new(if installed { "Installed" } else { "Not installed" })
                                .size(10.5)
                                .color(if installed { DOT_OK } else { TEXT_LO }),
                        );
                    });
                    ui.label(
                        RichText::new("Adds extra Hz options inside Link > Graphics Preferences too.")
                            .size(10.2)
                            .color(TEXT_LO),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let BusyKind::Action { ref label } = self.busy {
                        secondary_btn(ui, label, 152.0, false, true);
                    } else if installed {
                        if hero_btn(
                            ui,
                            "Uninstall Patch",
                            152.0,
                            32.0,
                            can_act,
                            BTN_UNINSTALL_BG,
                            BTN_UNINSTALL_HOVER,
                            BTN_UNINSTALL_BORDER,
                            BTN_UNINSTALL_INK,
                        )
                        .clicked()
                        {
                            do_uninstall = true;
                        }
                    } else {
                        let btn = hero_btn(
                            ui,
                            "Install Patch",
                            152.0,
                            32.0,
                            can_act && gate.allowed,
                            BTN_INSTALL_BG,
                            BTN_INSTALL_HOVER,
                            BTN_INSTALL_BORDER,
                            BTN_INSTALL_INK,
                        );
                        let btn = if !gate.allowed && !gate.reason.is_empty() {
                            btn.on_disabled_hover_text(&gate.reason)
                        } else {
                            btn
                        };
                        if btn.clicked() {
                            do_install = true;
                        }
                    }
                });
            });

            ui.add_space(9.0);
            paint_hairline(ui);
            ui.add_space(9.0);

            // Row 2: High-Hz Mode
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((inner_w - 262.0).max(160.0));
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("High-Hz Mode")
                                .size(12.5)
                                .strong()
                                .color(TEXT_HI),
                        );
                        ui.add_space(6.0);
                        paint_dot(ui, hz_dot);
                        ui.add_space(3.0);
                        ui.label(RichText::new(hz_state_txt).size(10.5).color(hz_state_col));
                    });
                    ui.label(
                        RichText::new("Unlocks >120 Hz. Use Keep Active across restarts.")
                            .size(10.2)
                            .color(TEXT_LO),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if high_hz_on {
                        if watcher_running {
                            if secondary_btn(ui, "Stop Auto-Enable", 152.0, can_act, false).clicked() {
                                do_stop_watch = true;
                            }
                        } else if compact_btn(ui, "Keep Active", 152.0, can_act).clicked() {
                            do_watch = true;
                        }
                    } else {
                        if accent_btn(
                            ui,
                            "Enable High-Hz Mode",
                            152.0,
                            can_act,
                            ACCENT_AMBER,
                            CH_HZ_INK,
                        )
                        .clicked()
                        {
                            do_enable = true;
                        }
                        ui.add_space(6.0);
                        if watcher_running {
                            if compact_btn(ui, "Stop Watch", 86.0, can_act).clicked() {
                                do_stop_watch = true;
                            }
                        } else if compact_btn(ui, "Keep Active", 86.0, can_act).clicked() {
                            do_watch = true;
                        }
                    }
                });
            });
        });

        if do_install {
            self.spawn_action(ctx, "Install Patch", "Installing...", move |asar, adb| {
                install_patch_for_target(asar, adb, Some(TargetMode::Quest3), false, true)
            });
        } else if do_uninstall {
            self.spawn_action(ctx, "Uninstall Patch", "Uninstalling...", move |asar, adb| {
                remove_patch_for_target(asar, adb, Some(TargetMode::Quest3), true)
            });
        } else if do_enable {
            self.spawn_action(ctx, "High-Hz Mode", "Enabling...", |_, _| inject_hook_action());
        } else if do_stop_watch {
            self.spawn_action(ctx, "Auto-Enable", "Stopping...", |_, _| stop_watcher_action());
        } else if do_watch {
            self.spawn_action(ctx, "Auto-Enable", "Starting...", |_, _| start_watcher_action());
        }
    }

    // --- Quest 3 Compact "Advanced Settings >" Launcher Card ---
    fn render_q3_advanced_launcher(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, width: f32) {
        let mut open_adv = false;
        let res_txt = if self.app_width_auto {
            "Res Auto".to_string()
        } else {
            format!("{}x{}", self.app_width, quest3_render_height_for_width(self.app_width))
        };
        let enc_txt = match self.encode_width_opt {
            None => "Encode Auto".to_string(),
            Some(w) => format!("Encode {w}"),
        };
        let asw_txt = if self.asw_enabled { "ASW On" } else { "ASW Off" };
        let pred_txt = match self.pred_cfg.preset {
            PredPreset::Off => "Pred native/default".to_string(),
            PredPreset::Custom => format!("Pred {:+.1}ms", self.pred_cfg.custom_offset_ms),
            p => format!("Pred {}", p.label()),
        };
        let summary = format!(
            "{res_txt}  |  {enc_txt}  |  {} Mbps H.264  |  {asw_txt}  |  {pred_txt}",
            self.bitrate_mbps
        );

        deck_frame().show(ui, |ui| {
            let inner_w = (width - 32.0).max(200.0);
            ui.set_width(inner_w);

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((inner_w - 170.0).max(160.0));
                    ui.horizontal(|ui| {
                        paint_accent_bar(ui, CH_STREAM);
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Advanced Settings")
                                .size(13.0)
                                .strong()
                                .color(TEXT_HI),
                        );
                        if self.pending_service_restart {
                            ui.add_space(6.0);
                            paint_pill_tag(ui, "RESTART TO APPLY", ACCENT_AMBER);
                        }
                    });
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(
                            "Rendering Resolution, Encode Width, Bitrate, Async Spacewarp & Controller Prediction.",
                        )
                        .size(10.5)
                        .color(TEXT_MID),
                    );
                    ui.add_space(4.0);
                    ui.label(RichText::new(summary).size(10.0).color(TEXT_LO));
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_btn(ui, "Advanced >", 136.0, !self.is_busy(), false).clicked() {
                        open_adv = true;
                    }
                });
            });
        });

        if open_adv {
            self.q3_advanced_open = true;
            self.toast = None;
            self.resize_for_view(ctx, Some(TargetMode::Quest3), self.show_diagnostics);
        }
    }

    // --- Clean Original View for Meta Quest 1 & Quest Pro (no Quest 3-specific panels) ---
    fn render_legacy_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, mode: TargetMode) {
        ui.horizontal(|ui| {
            if link_btn(ui, "< Headsets", !self.is_busy(), TEXT_MID, TEXT_HI).clicked() {
                self.selected_mode = None;
                self.show_q1_stock_prompt = false;
                self.toast = None;
                self.resize_for_view(ctx, None, self.show_diagnostics);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(mode.display_name())
                        .size(11.0)
                        .color(if mode == TargetMode::QuestPro { CH_STREAM } else { CH_PRED }),
                );
            });
        });

        ui.add_space(10.0);
        paint_hairline(ui);
        ui.add_space(14.0);

        let full_w = ui.available_width();
        let img_rect = ui.allocate_space(Vec2::new(full_w, 128.0)).1;
        paint_oval_shadow(ui, Pos2::new(img_rect.center().x, img_rect.bottom() - 8.0), 70.0, 8.0);
        if let Some(tex) = self.headset_tex(mode) {
            let max_s = Vec2::new(220.0, 120.0);
            let ts = tex.size_vec2();
            let scale = (max_s.x / ts.x).min(max_s.y / ts.y);
            let draw_rect = Rect::from_center_size(img_rect.center() - Vec2::new(0.0, 6.0), ts * scale);
            ui.painter().image(
                tex.id(),
                draw_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        let (patch_dot, patch_text) = match &self.status {
            None => (DOT_IDLE, "Checking..."),
            Some(st) if st.is_mode_installed(mode) => (DOT_OK, "Patch installed"),
            Some(_) => (DOT_IDLE, "Patch not installed"),
        };
        let (svc_dot, svc_text) = match &self.status {
            None => (DOT_IDLE, "OVRService..."),
            Some(st) if st.ovr_service == "RUNNING" => (DOT_OK, "OVRService running"),
            Some(_) => (DOT_ERR, "OVRService stopped"),
        };

        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(mode.display_name())
                    .size(18.0)
                    .strong()
                    .color(TEXT_HI),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let lead = ((full_w - 230.0) * 0.5).max(0.0);
                ui.add_space(lead);
                paint_dot(ui, patch_dot);
                ui.label(RichText::new(patch_text).size(11.0).color(TEXT_MID));
                ui.add_space(10.0);
                paint_dot(ui, svc_dot);
                ui.label(RichText::new(svc_text).size(11.0).color(TEXT_MID));
            });
        });

        ui.add_space(16.0);

        let installed = self.status.as_ref().is_some_and(|s| s.is_mode_installed(mode));
        let gate = evaluate_install_gate_for_mode(self.status.as_ref().map(|s| &s.adb), Some(mode));
        let can_act = !self.is_busy();

        if let BusyKind::Action { ref label } = self.busy {
            secondary_btn(ui, label, full_w, false, true);
        } else if installed {
            if hero_btn(
                ui,
                &format!("Uninstall {} Patch", mode.display_name()),
                full_w,
                40.0,
                can_act,
                BTN_UNINSTALL_BG,
                BTN_UNINSTALL_HOVER,
                BTN_UNINSTALL_BORDER,
                BTN_UNINSTALL_INK,
            )
            .clicked()
            {
                self.spawn_action(ctx, "Uninstall Patch", "Uninstalling...", move |asar, adb| {
                    remove_patch_for_target(asar, adb, Some(mode), true)
                });
            }
        } else if mode == TargetMode::Quest1 {
            let is_stock = self.status.as_ref().is_some_and(|s| {
                s.adb.connected
                    && (s.adb.q1_boot_kind == Quest1BootKind::Stock
                        || s.adb.retimed_boot_detected == Some(false))
            });
            let (bg, hover, border) = if is_stock {
                (ACCENT_AMBER_BG, Color32::from_rgb(0x2b, 0x22, 0x15), ACCENT_AMBER)
            } else {
                (BTN_INSTALL_BG, BTN_INSTALL_HOVER, BTN_INSTALL_BORDER)
            };
            if hero_btn(
                ui,
                "Install Meta Quest 1 Patch",
                full_w,
                40.0,
                can_act,
                bg,
                hover,
                border,
                if is_stock { TEXT_HI } else { BTN_INSTALL_INK },
            )
            .clicked()
            {
                self.q1_prompt_error = None;
                self.show_q1_stock_prompt = true;
            }
        } else {
            let btn = hero_btn(
                ui,
                &format!("Install {} Patch", mode.display_name()),
                full_w,
                40.0,
                can_act && gate.allowed,
                BTN_INSTALL_BG,
                BTN_INSTALL_HOVER,
                BTN_INSTALL_BORDER,
                BTN_INSTALL_INK,
            );
            let btn = if !gate.allowed && !gate.reason.is_empty() {
                btn.on_disabled_hover_text(&gate.reason)
            } else {
                btn
            };
            if btn.clicked() {
                self.spawn_action(ctx, "Install Patch", "Installing...", move |asar, adb| {
                    install_patch_for_target(asar, adb, Some(mode), false, true)
                });
            }
        }

        ui.add_space(6.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("Select your refresh rate inside Meta Horizon Link > Devices > Graphics Preferences")
                    .size(11.0)
                    .color(TEXT_LO),
            );
        });

        ui.add_space(14.0);
        deck_frame().show(ui, |ui| {
            let inner_w = (full_w - 32.0).max(200.0);
            ui.set_width(inner_w);
            self.render_legacy_usb_status(ctx, ui, mode, inner_w);
        });

        if self.status.as_ref().is_some_and(|s| s.hook.watcher_running) {
            ui.add_space(10.0);
            let mut stop_now = false;
            deck_frame().show(ui, |ui| {
                ui.set_width((full_w - 32.0).max(200.0));
                ui.horizontal(|ui| {
                    paint_dot(ui, DOT_OK);
                    ui.label(RichText::new("Auto-enable watcher is running").size(11.0).color(TEXT_MID));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if compact_btn(ui, "Stop", 64.0, can_act).clicked() {
                            stop_now = true;
                        }
                    });
                });
            });
            if stop_now {
                self.spawn_action(ctx, "Auto-Enable", "Stopping...", |_, _| stop_watcher_action());
            }
        }
    }

    fn render_legacy_usb_status(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        mode: TargetMode,
        width: f32,
    ) {
        let can_act = !self.is_busy();
        let mut do_refresh = false;
        let mut do_install_mod = false;
        let mut do_dl_adb = false;

        let (dot, state_txt, desc, show_mod_btn, ext_url, show_dl_adb): (Color32, &str, String, bool, Option<(&str, &str)>, bool) =
            match self.status.as_ref().map(|s| &s.adb) {
                None => (DOT_IDLE, "Checking", "Looking for USB headset...".to_string(), false, None, false),
                Some(a) if !a.adb_found => (
                    DOT_WARN,
                    "ADB missing",
                    "Official Android platform-tools (adb.exe) not found.".to_string(),
                    false,
                    None,
                    true,
                ),
                Some(a) if !a.connected => (
                    DOT_WARN,
                    "No USB",
                    "Plug in via USB with Debugging enabled to verify timing module.".to_string(),
                    false,
                    None,
                    false,
                ),
                Some(a) if !a.supported => (
                    DOT_ERR,
                    "Unsupported",
                    "Only Quest 1, Quest Pro, and Quest 3 are supported.".to_string(),
                    false,
                    None,
                    false,
                ),
                Some(a)
                    if mode == TargetMode::Quest1
                        && (a.q1_boot_kind == Quest1BootKind::Stock
                            || a.retimed_boot_detected == Some(false)) =>
                {
                    (
                        DOT_WARN,
                        "Stock (72 Hz)",
                        format!(
                            "Stock boot image detected. Follow the guide in {Q1_DISCORD_CHANNEL} on Discord to flash the 90/104 Hz boot image."
                        ),
                        false,
                        Some(("Open Discord", Q1_DISCORD_URL)),
                        false,
                    )
                }
                Some(a)
                    if mode == TargetMode::QuestPro
                        && a.oc_module.is_none()
                        && a.panel_max_fps.unwrap_or(90) <= 90 =>
                {
                    (
                        DOT_WARN,
                        "Stock 90 Hz",
                        "Requires CreoleVR display overclock in Magisk first.".to_string(),
                        false,
                        Some(("Open OC Repo", QPRO_OC_URL)),
                        false,
                    )
                }
                Some(a) if a.timing_module_pending_reboot => (
                    DOT_WARN,
                    "Reboot needed",
                    if mode == TargetMode::Quest1
                        && matches!(a.q1_boot_kind, Quest1BootKind::Hz90 | Quest1BootKind::Hz104)
                    {
                        format!(
                            "Boot: {}. Reboot your headset to activate the timing module.",
                            a.q1_boot_kind.label()
                        )
                    } else {
                        "Reboot your headset to activate the timing module.".to_string()
                    },
                    false,
                    None,
                    false,
                ),
                Some(a) if a.timing_module_installed == Some(false) => (
                    DOT_WARN,
                    "Module missing",
                    if mode == TargetMode::Quest1
                        && matches!(a.q1_boot_kind, Quest1BootKind::Hz90 | Quest1BootKind::Hz104)
                    {
                        format!(
                            "Boot: {}. Install the headset timing module before using higher Hz.",
                            a.q1_boot_kind.label()
                        )
                    } else {
                        "Install the headset timing module before using higher Hz.".to_string()
                    },
                    true,
                    None,
                    false,
                ),
                Some(a) if mode == TargetMode::Quest1 && a.q1_boot_kind == Quest1BootKind::Hz104 => (
                    DOT_OK,
                    "104 Hz boot",
                    "104 Hz retimed boot image detected over USB.".to_string(),
                    false,
                    None,
                    false,
                ),
                Some(a) if mode == TargetMode::Quest1 && a.q1_boot_kind == Quest1BootKind::Hz90 => (
                    DOT_OK,
                    "90 Hz boot",
                    "90 Hz retimed boot image detected over USB.".to_string(),
                    false,
                    None,
                    false,
                ),
                Some(_) => (
                    DOT_OK,
                    "Ready",
                    "Headset connected and ready over USB.".to_string(),
                    false,
                    None,
                    false,
                ),
            };

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Headset Setup")
                    .size(12.0)
                    .strong()
                    .color(TEXT_HI),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(state_txt).size(10.5).color(TEXT_MID));
                ui.add_space(4.0);
                paint_dot(ui, dot);
            });
        });
        ui.add_space(3.0);
        ui.label(RichText::new(desc).size(10.5).color(TEXT_LO));
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if show_dl_adb {
                if compact_btn(ui, "Download ADB", (width - 8.0) * 0.6, can_act).clicked() {
                    do_dl_adb = true;
                }
                if compact_btn(ui, "Refresh", (width - 8.0) * 0.4, can_act).clicked() {
                    do_refresh = true;
                }
            } else if show_mod_btn {
                if compact_btn(ui, "Install Module", (width - 8.0) * 0.6, can_act).clicked() {
                    do_install_mod = true;
                }
                if compact_btn(ui, "Refresh", (width - 8.0) * 0.4, can_act).clicked() {
                    do_refresh = true;
                }
            } else if let Some((btn_txt, url)) = ext_url {
                if compact_btn(ui, btn_txt, (width - 8.0) * 0.6, true).clicked() {
                    open_url_in_browser(url);
                }
                if compact_btn(ui, "Refresh", (width - 8.0) * 0.4, can_act).clicked() {
                    do_refresh = true;
                }
            } else if compact_btn(ui, "Refresh USB", width, can_act).clicked() {
                do_refresh = true;
            }
        });

        if do_dl_adb {
            self.spawn_action(ctx, "Download ADB", "Downloading ADB...", |_, _| {
                download_adb_action()
            });
        } else if do_refresh {
            self.spawn_refresh_status(ctx);
        } else if do_install_mod {
            self.spawn_action(ctx, "Timing Module", "Installing...", |_, adb| {
                install_headset_timing_module(adb)
            });
        }
    }

    // --- RIGHT PANEL 1 (TOP): Headset Refresh Rate ---
    fn render_refresh_rate_panel(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        mode: TargetMode,
        width: f32,
    ) {
        let high_hz_unlocked = mode != TargetMode::Quest3
            || self
                .status
                .as_ref()
                .is_some_and(|s| s.hook.hook_loaded == Some(true));
        let can_act = !self.is_busy();

        let rates: &[u32] = match mode {
            TargetMode::Quest1 => &[72, 90, 104],
            TargetMode::QuestPro => &[72, 90, 100, 110, 120, 144, 165, 180],
            TargetMode::Quest3 => &[72, 90, 120, 144, 165, 170, 200, 240],
        };

        let mut selected_hz: Option<u32> = None;

        deck_frame().show(ui, |ui| {
            let inner_w = (width - 32.0).max(200.0);
            ui.set_width(inner_w);

            section_header(
                ui,
                CH_HZ,
                "Headset Refresh Rate",
                &format!("{} Hz", self.pred_active_hz),
                if mode == TargetMode::Quest3 && self.pred_active_hz > Q3_SAFE_HZ_CEILING {
                    ACCENT_AMBER
                } else {
                    CH_HZ
                },
            );
            ui.add_space(2.0);
            ui.label(
                RichText::new(if mode == TargetMode::Quest3 {
                    "Target Link display refresh rate (reconnects Link briefly). Recommended ceiling on Quest 3's XR2 Gen 2 decoder: 144-165 Hz (~170 Hz max before ghosting)."
                } else {
                    "Target display refresh rate for Meta Horizon Link. Switching Hz reconnects Link briefly."
                })
                .size(10.8)
                .color(TEXT_MID),
            );

            if mode == TargetMode::Quest3 && !high_hz_unlocked {
                ui.add_space(8.0);
                egui::Frame::new()
                    .fill(ACCENT_AMBER_BG)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x4a, 0x37, 0x20)))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_width(inner_w - 22.0);
                        ui.horizontal(|ui| {
                            paint_dot(ui, ACCENT_AMBER);
                            ui.label(
                                RichText::new("Enable High-Hz Mode on the left first to unlock rates above 120 Hz.")
                                    .size(11.0)
                                    .color(ACCENT_AMBER),
                            );
                        });
                    });
            }

            ui.add_space(10.0);

            // Segmented Hz bar + compact custom Hz input (Quest 3)
            let show_custom = mode == TargetMode::Quest3;
            let custom_area_w = if show_custom { 112.0 } else { 0.0 };
            let bar_w = (inner_w - custom_area_w - if show_custom { 8.0 } else { 0.0 }).max(200.0);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                egui::Frame::new()
                    .fill(BG_TRACK)
                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(3))
                    .show(ui, |ui| {
                        let avail = bar_w - 6.0;
                        ui.set_width(avail);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let seg_w = (avail - (rates.len() as f32 - 1.0) * 2.0) / rates.len() as f32;
                            for &hz in rates {
                                let enabled = can_act && (hz <= 120 || high_hz_unlocked);
                                let is_sel = self.pred_active_hz == hz;
                                let chip_fill = if mode == TargetMode::Quest3 && hz > Q3_SAFE_HZ_CEILING {
                                    ACCENT_AMBER
                                } else {
                                    CH_HZ
                                };
                                let label = format!("{hz}");
                                let resp = segmented_chip(ui, &label, seg_w, is_sel, enabled, chip_fill, CH_HZ_INK);
                                let resp = if !enabled && hz > 120 && !high_hz_unlocked {
                                    resp.on_disabled_hover_text("Enable High-Hz Mode on the left first.")
                                } else if mode == TargetMode::Quest3 && hz > Q3_MAX_GHOST_FREE_HZ {
                                    resp.on_hover_text("Above ~170 Hz: Quest 3's XR2 Gen 2 decoder might not keep up, which may cause stuttering or ghosting. 165 Hz is generally smoother.")
                                } else if mode == TargetMode::Quest3 && hz > Q3_SAFE_HZ_CEILING {
                                    resp.on_hover_text("Near Quest 3's ~170 Hz decoder limit: may stutter or ghost. Pair with 3104 Encode Width, or use 165 Hz for smoothest results.")
                                } else {
                                    resp
                                };
                                if resp.clicked() && enabled {
                                    selected_hz = Some(hz);
                                }
                            }
                        });
                    });

                if show_custom {
                    let custom_enabled = can_act && high_hz_unlocked;
                    ui.add_enabled_ui(custom_enabled, |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.add(
                            egui::TextEdit::singleline(&mut self.custom_hz_input)
                                .desired_width(48.0)
                                .hint_text("Hz"),
                        );
                        if compact_btn(ui, "Set", 48.0, custom_enabled).clicked() {
                            if let Ok(parsed) = self.custom_hz_input.trim().parse::<u32>() {
                                if (60..=240).contains(&parsed) {
                                    selected_hz = Some(parsed);
                                } else {
                                    self.toast = Some(ToastNotice {
                                        ok: false,
                                        title: "Invalid Hz".to_string(),
                                        detail: "Enter a refresh rate between 60 and 240 Hz.".to_string(),
                                    });
                                }
                            }
                        }
                    });
                }
            });

            // Quest 3 >165 Hz decoder ceiling warning (explains stuttering/ghosting & offers 1-click return to 165 Hz)
            if mode == TargetMode::Quest3 && self.pred_active_hz > Q3_SAFE_HZ_CEILING {
                ui.add_space(8.0);
                let budget_ms = 1000.0 / (self.pred_active_hz as f64);
                let is_severe = self.pred_active_hz > Q3_MAX_GHOST_FREE_HZ;
                let warn_msg = if is_severe {
                    format!(
                        "{} Hz ({:.2} ms/frame): decoder may stutter or ghost above ~170 Hz.",
                        self.pred_active_hz, budget_ms
                    )
                } else {
                    format!(
                        "{} Hz ({:.2} ms/frame): near Quest 3 decoder limit.",
                        self.pred_active_hz, budget_ms
                    )
                };
                egui::Frame::new()
                    .fill(ACCENT_AMBER_BG)
                    .stroke(Stroke::new(
                        1.0_f32,
                        if is_severe { DOT_ERR } else { Color32::from_rgb(0x5c, 0x43, 0x24) },
                    ))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(egui::Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.set_width(inner_w - 22.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(warn_msg)
                                    .size(10.5)
                                    .color(if is_severe { Color32::from_rgb(0xf2, 0xb8, 0x80) } else { ACCENT_AMBER }),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if accent_btn(
                                    ui,
                                    "Switch to 165 Hz",
                                    126.0,
                                    can_act && high_hz_unlocked,
                                    CH_HZ,
                                    CH_HZ_INK,
                                )
                                .clicked()
                                {
                                    selected_hz = Some(Q3_SAFE_HZ_CEILING);
                                }
                            });
                        });
                    });
            }
        });

        if let Some(hz) = selected_hz {
            let prev_warn = self.pred_active_hz > Q3_SAFE_HZ_CEILING;
            let next_warn = hz > Q3_SAFE_HZ_CEILING;
            self.pred_active_hz = hz;
            self.custom_hz_input = hz.to_string();
            let _ = pred::sync_for_hz(Some(hz));
            if mode == TargetMode::Quest3 && !self.q3_advanced_open && prev_warn != next_warn {
                self.resize_for_view(ctx, Some(mode), self.show_diagnostics);
            }
            self.spawn_action(
                ctx,
                &format!("Set {hz} Hz"),
                &format!("Setting {hz} Hz..."),
                move |_, adb| set_hz_action(hz, adb),
            );
        }
    }

    // --- RIGHT PANEL 2 (MIDDLE): Resolution, Stream Quality & Spacewarp ---
    fn render_stream_quality_panel(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, width: f32) {
        let mut apply_res: Option<Option<u32>> = None;
        let mut apply_encode: Option<Option<u32>> = None;
        let mut apply_bitrate = false;
        let mut toggle_asw: Option<bool> = None;
        let mut do_restart_link = false;
        let can_act = !self.is_busy();

        deck_frame().show(ui, |ui| {
            let inner_w = (width - 32.0).max(200.0);
            ui.set_width(inner_w);

            // Header with locked H.264 + 5-Slice pill and 1-click Restart Link Service button
            ui.horizontal(|ui| {
                paint_accent_bar(ui, CH_STREAM);
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Resolution, Stream Quality & Spacewarp")
                        .size(13.5)
                        .strong()
                        .color(TEXT_HI),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.pending_service_restart {
                        if accent_btn(ui, "Restart Link to Apply *", 148.0, can_act, ACCENT_AMBER, CH_HZ_INK).clicked() {
                            do_restart_link = true;
                        }
                    } else if compact_btn(ui, "Restart Link Service", 132.0, can_act).clicked() {
                        do_restart_link = true;
                    }
                    ui.add_space(6.0);
                    paint_pill_tag(ui, "H.264 | 5 SLICES", CH_STREAM);
                });
            });

            if self.pending_service_restart {
                ui.add_space(4.0);
                let pending_txt = if self.forced_slices_upgraded {
                    "5-slice H.264 enabled. Restart Link to apply."
                } else {
                    "Restart Link to apply changes."
                };
                ui.label(RichText::new(pending_txt).size(10.5).color(ACCENT_AMBER));
            }

            ui.add_space(6.0);

            // --- Rendering Resolution (matches Meta Link slider + Auto + Quest 3 Native 4128x2208) ---
            let res_badge = if self.app_width_auto {
                "Auto (Meta default)".to_string()
            } else {
                let h = quest3_render_height_for_width(self.app_width);
                let mult = (self.app_width as f64) / (Q3_RENDER_WIDTH_NATIVE as f64);
                format!("{}x{}  ({mult:.1}x)", self.app_width, h)
            };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Rendering Resolution")
                        .size(11.5)
                        .strong()
                        .color(TEXT_HI),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(res_badge).size(11.0).color(CH_STREAM));
                });
            });
            ui.add_space(4.0);

            egui::Frame::new()
                .fill(BG_TRACK)
                .stroke(Stroke::new(1.0_f32, HAIRLINE))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::same(3))
                .show(ui, |ui| {
                    let avail = inner_w - 6.0;
                    ui.set_width(avail);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let seg_w = (avail - (Q3_RES_PRESETS.len() as f32 - 1.0) * 2.0)
                            / Q3_RES_PRESETS.len() as f32;
                        for p in Q3_RES_PRESETS {
                            let is_sel = match p.width {
                                None => self.app_width_auto,
                                Some(w) => !self.app_width_auto && self.app_width == w,
                            };
                            if segmented_chip(ui, p.label, seg_w, is_sel, true, CH_STREAM, CH_STREAM_INK)
                                .clicked()
                            {
                                match p.width {
                                    None => {
                                        self.app_width_auto = true;
                                        apply_res = Some(None);
                                    }
                                    Some(w) => {
                                        self.app_width_auto = false;
                                        self.app_width = w;
                                        apply_res = Some(Some(w));
                                    }
                                }
                            }
                        }
                    });
                });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Res slider").size(11.0).color(TEXT_MID));
                ui.spacing_mut().slider_width = (inner_w - 275.0).max(180.0);
                let mut w_val = self.app_width as f32;
                let resp = ui.add(
                    egui::Slider::new(
                        &mut w_val,
                        Q3_RENDER_WIDTH_MIN as f32..=Q3_RENDER_WIDTH_MAX as f32,
                    )
                    .step_by(32.0)
                    .suffix(" px")
                    .fixed_decimals(0),
                );
                if resp.changed() {
                    self.app_width_auto = false;
                    self.app_width = ((w_val.round() as u32 + 16) / 32 * 32)
                        .clamp(Q3_RENDER_WIDTH_MIN, Q3_RENDER_WIDTH_MAX);
                }
                if resp.drag_stopped() || (resp.changed() && !resp.dragged()) {
                    apply_res = Some(Some(self.app_width));
                }
                ui.add_space(6.0);
                if let Some(ref note) = self.res_note {
                    ui.label(RichText::new(note).size(10.0).color(DOT_OK));
                } else {
                    ui.label(
                        RichText::new("1.0x = 4128x2208")
                            .size(10.0)
                            .color(TEXT_LO),
                    );
                }
            });

            ui.add_space(8.0);
            // Encode Width row
            let (enc_tag, enc_col) = match self.encode_width_opt {
                None => ("Default", TEXT_LO),
                Some(w) if w <= 2800 => ("Fastest", TEXT_LO),
                Some(w) if w <= 3200 => ("Recommended >144 Hz", CH_STREAM),
                Some(w) if w <= 3700 => ("Balanced", TEXT_LO),
                Some(_) => ("Heavy >120 Hz", ACCENT_AMBER),
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new("Encode Width").size(11.2).strong().color(TEXT_HI));
                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(BG_TRACK)
                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(egui::Margin::same(2))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for &(lbl, opt_w) in Q3_ENCODE_PRESETS {
                                let is_sel = self.encode_width_opt == opt_w;
                                if segmented_chip(ui, lbl, 58.0, is_sel, true, CH_STREAM, CH_STREAM_INK)
                                    .clicked()
                                {
                                    self.encode_width_opt = opt_w;
                                    apply_encode = Some(opt_w);
                                }
                            }
                        });
                    });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(enc_tag).size(10.0).color(enc_col));
                });
            });

            ui.add_space(10.0);
            paint_hairline(ui);
            ui.add_space(9.0);

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Bitrate")
                        .size(11.5)
                        .strong()
                        .color(TEXT_HI),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{} Mbps (max 300)", self.bitrate_mbps))
                            .size(11.0)
                            .strong()
                            .color(CH_STREAM),
                    );
                });
            });

            if self.hevc_was_on || self.bitrate_was_over_cap {
                ui.add_space(3.0);
                let warn = if self.bitrate_was_over_cap {
                    "Bitrate was above 300 Mbps. Pick a preset below."
                } else {
                    "HEVC switched back to H.264. Restart Link to apply."
                };
                ui.label(RichText::new(warn).size(10.0).color(ACCENT_AMBER));
            }

            ui.add_space(6.0);

            // Bitrate Presets (150 / 200 / 250 / 300 Mbps)
            egui::Frame::new()
                .fill(BG_TRACK)
                .stroke(Stroke::new(1.0_f32, HAIRLINE))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::same(3))
                .show(ui, |ui| {
                    let avail = inner_w - 6.0;
                    ui.set_width(avail);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let seg_w = (avail - (BITRATE_PRESETS.len() as f32 - 1.0) * 2.0)
                            / BITRATE_PRESETS.len() as f32;
                        for p in BITRATE_PRESETS {
                            let is_sel = self.bitrate_mbps == p.mbps;
                            let label = format!("{} - {} Mbps", p.label, p.mbps);
                            if segmented_chip(ui, &label, seg_w, is_sel, true, CH_STREAM, CH_STREAM_INK).clicked() {
                                self.bitrate_mbps = p.mbps;
                                apply_bitrate = true;
                            }
                        }
                    });
                });

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Bitrate").size(11.2).color(TEXT_MID));
                ui.spacing_mut().slider_width = (inner_w - 235.0).max(180.0);
                let mut val = self.bitrate_mbps as f32;
                let resp = ui.add(
                    egui::Slider::new(&mut val, BITRATE_MIN_MBPS as f32..=BITRATE_MAX_MBPS as f32)
                        .step_by(10.0)
                        .suffix(" Mbps")
                        .fixed_decimals(0),
                );
                if resp.changed() {
                    self.bitrate_mbps = val.round() as u32;
                }
                if resp.drag_stopped() || (resp.changed() && !resp.dragged()) {
                    apply_bitrate = true;
                }
                if let Some(ref note) = self.bitrate_note {
                    ui.label(RichText::new(note).size(10.0).color(DOT_OK));
                }
            });

            ui.add_space(10.0);
            paint_hairline(ui);
            ui.add_space(9.0);

            // Async Spacewarp (ASW) On / Off
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Async Spacewarp (ASW)")
                        .size(12.0)
                        .strong()
                        .color(TEXT_HI),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    egui::Frame::new()
                        .fill(BG_TRACK)
                        .stroke(Stroke::new(1.0_f32, HAIRLINE))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(egui::Margin::same(3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                if segmented_chip(
                                    ui,
                                    "Off",
                                    62.0,
                                    !self.asw_enabled,
                                    true,
                                    CH_STREAM,
                                    CH_STREAM_INK,
                                )
                                .clicked()
                                {
                                    toggle_asw = Some(false);
                                }
                                if segmented_chip(
                                    ui,
                                    "On (Auto)",
                                    78.0,
                                    self.asw_enabled,
                                    true,
                                    CH_STREAM,
                                    CH_STREAM_INK,
                                )
                                .clicked()
                                {
                                    toggle_asw = Some(true);
                                }
                            });
                        });
                });
            });

            if let Some(ref note) = self.asw_note {
                ui.add_space(3.0);
                ui.label(RichText::new(note).size(10.0).color(TEXT_LO));
            }
        });

        if let Some(res_w) = apply_res {
            let (ok, msgs) = set_render_resolution_action(res_w);
            if ok {
                self.pending_service_restart = true;
            }
            self.res_note = Some(if ok { "Restart Link to apply" } else { "Save failed" }.to_string());
            self.append_log(&msgs);
        }

        if let Some(enc_w) = apply_encode {
            let (ok, msgs) = set_encode_width_action(enc_w);
            if ok {
                self.pending_service_restart = true;
            }
            self.res_note = Some(if ok { "Restart Link to apply" } else { "Save failed" }.to_string());
            self.append_log(&msgs);
        }

        if do_restart_link {
            self.spawn_action(
                ctx,
                "Restart Link Service",
                "Restarting Link...",
                |_, _| restart_link_service_action(),
            );
        }

        if apply_bitrate {
            let (ok, msgs) = set_bitrate_action(self.bitrate_mbps);
            if ok {
                self.hevc_was_on = false;
                self.bitrate_was_over_cap = false;
                self.bitrate_note = Some("Saved (reconnect Link)".to_string());
                self.append_log(&msgs);
            } else if let Some(err) = msgs.first() {
                self.bitrate_note = Some(err.clone());
            }
        }

        if let Some(en) = toggle_asw {
            self.asw_enabled = en;
            let (_ok, msgs) = set_asw_action(en);
            self.asw_note = msgs.first().cloned();
            self.append_log(&msgs);
        }
    }

    // --- RIGHT PANEL 3 (BOTTOM): Controller Prediction ---
    fn render_prediction_panel(&mut self, ui: &mut egui::Ui, width: f32) {
        let eff = pred::compute_effective_pred(&self.pred_cfg, self.pred_active_hz);
        let any_active = self.pred_telemetry.iter().any(|c| c.hooks_active);

        let mut dirty = false;
        let mut do_calibrate = false;

        deck_frame().show(ui, |ui| {
            let inner_w = (width - 32.0).max(200.0);
            ui.set_width(inner_w);

            let (badge_txt, badge_col) = if !eff.enabled {
                ("native/default".to_string(), TEXT_MID)
            } else if any_active {
                (format!("Live  {:+.2} ms", eff.offset_ms), CH_PRED)
            } else {
                (format!("Ready  {:+.2} ms", eff.offset_ms), TEXT_MID)
            };
            section_header(ui, CH_PRED, "Controller Prediction", &badge_txt, badge_col);

            ui.add_space(8.0);

            let presets = [
                PredPreset::Off,
                PredPreset::Match72,
                PredPreset::Match90,
                PredPreset::Match120,
                PredPreset::Match144,
                PredPreset::Custom,
            ];

            egui::Frame::new()
                .fill(BG_TRACK)
                .stroke(Stroke::new(1.0_f32, HAIRLINE))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::same(3))
                .show(ui, |ui| {
                    let avail = inner_w - 6.0;
                    ui.set_width(avail);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let weights = [1.62_f32, 0.9, 0.9, 0.98, 0.98, 1.0];
                        let wsum: f32 = weights.iter().sum();
                        let usable = avail - (presets.len() as f32 - 1.0) * 2.0;
                        for (preset, wt) in presets.iter().zip(weights.iter()) {
                            let seg_w = usable * (wt / wsum);
                            let selected = self.pred_cfg.preset == *preset;
                            if segmented_chip(
                                ui,
                                preset.label(),
                                seg_w,
                                selected,
                                true,
                                CH_PRED,
                                CH_PRED_INK,
                            )
                            .clicked()
                                && !selected
                            {
                                self.pred_cfg.preset = *preset;
                                self.pred_note = None;
                                dirty = true;
                            }
                        }
                    });
                });

            if self.pred_cfg.preset != PredPreset::Off && self.pred_cfg.preset != PredPreset::Custom {
                ui.add_space(5.0);
                let cal_note = if eff.calibrated_pair {
                    "Calibrated"
                } else {
                    "Estimated - calibrate in Link Home"
                };
                ui.label(RichText::new(cal_note).size(10.0).color(TEXT_LO));
            }

            ui.add_space(8.0);
            if self.pred_cfg.preset == PredPreset::Custom {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Manual offset").size(11.5).color(TEXT_MID));
                    ui.spacing_mut().slider_width = (inner_w - 205.0).max(160.0);
                    let resp = ui.add(
                        egui::Slider::new(
                            &mut self.pred_cfg.custom_offset_ms,
                            MIN_OFFSET_MS..=MAX_OFFSET_MS,
                        )
                        .step_by(0.1)
                        .suffix(" ms")
                        .fixed_decimals(2),
                    );
                    if resp.changed() {
                        dirty = true;
                    }
                    if self.pred_cfg.custom_offset_ms.abs() > 0.01
                        && link_btn(ui, "Reset", true, TEXT_MID, TEXT_HI).clicked()
                    {
                        self.pred_cfg.custom_offset_ms = 0.0;
                        dirty = true;
                    }
                });
            } else if self.pred_cfg.preset != PredPreset::Off {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Fine-tune").size(11.5).color(TEXT_MID));
                    ui.spacing_mut().slider_width = (inner_w - 285.0).max(140.0);
                    let resp = ui.add(
                        egui::Slider::new(
                            &mut self.pred_cfg.fine_tune_ms,
                            MIN_FINE_TUNE_MS..=MAX_FINE_TUNE_MS,
                        )
                        .step_by(0.1)
                        .suffix(" ms")
                        .fixed_decimals(1),
                    );
                    if resp.changed() {
                        dirty = true;
                    }
                    if self.pred_cfg.fine_tune_ms.abs() > 0.01
                        && link_btn(ui, "0", true, TEXT_MID, TEXT_HI).clicked()
                    {
                        self.pred_cfg.fine_tune_ms = 0.0;
                        dirty = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let cal_label = format!("Calibrate {} Hz", self.pred_active_hz);
                        if compact_btn(ui, &cal_label, 118.0, true)
                            .on_hover_text("Open Link Home and click to measure exact lead time for this Hz.")
                            .clicked()
                        {
                            do_calibrate = true;
                        }
                    });
                });
            }

            if let Some((ok, ref msg)) = self.pred_note {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(msg)
                        .size(10.0)
                        .color(if ok { DOT_OK } else { ACCENT_AMBER }),
                );
            }

            ui.add_space(8.0);
            paint_hairline(ui);
            ui.add_space(6.0);

            let visible: Vec<&ClientTelemetry> = self
                .pred_telemetry
                .iter()
                .filter(|c| {
                    !(c.process_name.eq_ignore_ascii_case("oculus-platform-runtime.exe")
                        && c.tracking_calls == 0
                        && c.xr_locate_calls == 0)
                })
                .take(3)
                .collect();

            if visible.is_empty() {
                ui.horizontal(|ui| {
                    paint_dot(ui, DOT_IDLE);
                    ui.label(
                        RichText::new("Waiting for Link Home or a VR game to open...")
                            .size(10.5)
                            .color(TEXT_LO),
                    );
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    for c in visible {
                        let short = c
                            .process_name
                            .strip_suffix(".exe")
                            .unwrap_or(&c.process_name);
                        let detail = if c.xr_locate_calls > 0 {
                            format!("{} (OpenXR {} shifted)", short, format_count(c.xr_locate_calls))
                        } else if c.tracking_calls > 0 {
                            format!("{} ({:.1} ms lead)", short, c.rolling_lead_ms)
                        } else {
                            format!("{short} (standby)")
                        };
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            paint_dot(ui, if c.hooks_active { DOT_OK } else { DOT_IDLE });
                            ui.label(RichText::new(detail).size(10.5).color(TEXT_MID));
                        });
                    }
                });
            }
        });

        if do_calibrate {
            match pred::calibrate_current_hz_from_telemetry() {
                Ok((hz, lead, new_eff)) => {
                    self.pred_cfg = pred::load_pred_config();
                    self.pred_note = Some((
                        true,
                        format!("Saved {hz} Hz lead ({lead:.2} ms) - {}", new_eff.summary),
                    ));
                }
                Err(e) => {
                    self.pred_note = Some((false, e));
                }
            }
        } else if dirty {
            if let Err(e) = pred::save_and_sync_pred_config(&self.pred_cfg, Some(self.pred_active_hz))
            {
                self.pred_note = Some((false, e));
            }
        }
    }

    fn render_toast(&mut self, ui: &mut egui::Ui) {
        let mut dismiss = false;
        let Some(ref t) = self.toast else {
            return;
        };
        ui.add_space(10.0);
        egui::Frame::new()
            .fill(BG_DECK)
            .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::symmetric(14, 8))
            .show(ui, |ui| {
                let avail_w = ui.available_width();
                ui.set_width(avail_w);
                ui.horizontal(|ui| {
                    paint_dot(ui, if t.ok { DOT_OK } else { DOT_ERR });
                    ui.label(
                        RichText::new(&t.title)
                            .size(11.5)
                            .strong()
                            .color(TEXT_HI),
                    );
                    ui.add_space(6.0);
                    let dismiss_reserve = 58.0;
                    let detail_w = (ui.available_width() - dismiss_reserve).max(60.0);
                    ui.add_sized(
                        [detail_w, 16.0],
                        egui::Label::new(
                            RichText::new(&t.detail).size(11.0).color(TEXT_MID),
                        )
                        .truncate(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if link_btn(ui, "Dismiss", true, TEXT_LO, TEXT_HI).clicked() {
                            dismiss = true;
                        }
                    });
                });
            });
        if dismiss {
            self.toast = None;
        }
    }

    fn render_diagnostics_drawer(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        if !self.show_diagnostics {
            return;
        }
        ui.add_space(10.0);
        egui::Frame::new()
            .fill(BG_DECK)
            .stroke(Stroke::new(1.0_f32, HAIRLINE))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("DIAGNOSTICS")
                            .size(10.0)
                            .strong()
                            .color(TEXT_LO),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let exp = if self.busy == BusyKind::ExportingLog {
                            "Saving..."
                        } else {
                            "Save Log"
                        };
                        if ghost_btn(ui, exp, !self.is_busy()).clicked() {
                            self.spawn_export_log(ctx);
                        }
                        ui.add_space(6.0);
                        let ana = if self.busy == BusyKind::Diagnosing {
                            "Analyzing..."
                        } else {
                            "Analyze OVRService"
                        };
                        if ghost_btn(ui, ana, !self.is_busy()).clicked() {
                            self.spawn_diagnose(ctx);
                        }
                    });
                });

                if !self.pred_telemetry.is_empty() {
                    ui.add_space(6.0);
                    for c in &self.pred_telemetry {
                        ui.label(
                            RichText::new(format!(
                                "{} (pid {})  active={} ovr={} xr={} offset={:+.2}ms lead={:.2}ms trk={} dev={} xr_sp={} xr_all={} xr_loc={}",
                                c.process_name,
                                c.pid,
                                u8::from(c.hooks_active),
                                u8::from(c.ovr_hooked),
                                u8::from(c.xr_hooked),
                                c.offset_ms,
                                c.rolling_lead_ms,
                                c.tracking_calls,
                                c.device_pose_calls,
                                c.xr_action_spaces,
                                c.xr_locate_total,
                                c.xr_locate_calls
                            ))
                            .font(FontId::monospace(10.0))
                            .color(TEXT_LO),
                        );
                    }
                }

                if let Some(ref d) = self.diag {
                    ui.add_space(6.0);
                    let summary = if !d.found {
                        d.error.as_deref().unwrap_or("No log found.").to_string()
                    } else {
                        d.findings.join(" ")
                    };
                    ui.label(RichText::new(summary).size(10.5).color(TEXT_MID));
                }

                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(BG_CONSOLE)
                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(100.0)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(&mut self.tech_log)
                                        .font(FontId::monospace(10.5))
                                        .text_color(TEXT_MID)
                                        .desired_width(f32::INFINITY)
                                        .frame(false)
                                        .interactive(false),
                                );
                            });
                    });
            });
    }

    fn render_footer(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if diag_toggle_btn(ui, "Diagnostics", self.show_diagnostics).clicked() {
                self.show_diagnostics = !self.show_diagnostics;
                self.resize_for_view(ctx, self.selected_mode, self.show_diagnostics);
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if link_btn(ui, "Repair Link", !self.is_busy(), ACCENT_AMBER, TEXT_HI)
                    .on_hover_text("Clears RefreshRate override and restarts OVRService if Link fails to launch.")
                    .clicked()
                {
                    self.spawn_action(ctx, "Repair Link", "Repairing...", |_, _| {
                        fix_link_wont_launch(true)
                    });
                }
            });
        });
    }
}

impl eframe::App for UnLinkedApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events(ctx);

        egui::TopBottomPanel::bottom("ul_footer")
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(BG_CANVAS)
                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                    .inner_margin(egui::Margin::symmetric(22, 9)),
            )
            .show(ctx, |ui| {
                self.render_toast(ui);
                if self.toast.is_some() {
                    ui.add_space(6.0);
                }
                self.render_footer(ctx, ui);
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_CANVAS)
                    .inner_margin(egui::Margin::symmetric(22, 16)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if let Some(mode) = self.selected_mode {
                            self.render_studio(ctx, ui, mode);
                        } else if self.ui_mode.is_none() {
                            self.render_mode_choice(ctx, ui);
                        } else {
                            self.render_picker(ctx, ui);
                        }
                        self.render_diagnostics_drawer(ctx, ui);
                    });
            });

        self.render_q1_stock_prompt_modal(ctx);
    }
}

impl UnLinkedApp {
    fn render_control_mode_menu(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let mut switch_to: Option<UiControlMode> = None;
        let current = self.ui_mode.unwrap_or(UiControlMode::MetaLink);
        ui.menu_button(
            RichText::new("Options").size(11.0).color(TEXT_MID),
            |ui| {
                ui.set_min_width(210.0);
                ui.label(
                    RichText::new("CONTROL MODE")
                        .size(9.5)
                        .strong()
                        .color(TEXT_LO),
                );
                ui.add_space(2.0);
                if ui
                    .radio(
                        current == UiControlMode::MetaLink,
                        "Meta Horizon Link (Default)",
                    )
                    .clicked()
                {
                    switch_to = Some(UiControlMode::MetaLink);
                    ui.close_menu();
                }
                if ui
                    .radio(
                        current == UiControlMode::UnLinkedApp,
                        "UnLinked App UI (In-App)",
                    )
                    .clicked()
                {
                    switch_to = Some(UiControlMode::UnLinkedApp);
                    ui.close_menu();
                }
            },
        );
        if let Some(target) = switch_to {
            if self.ui_mode != Some(target) {
                self.switch_ui_mode(ctx, target);
            }
        }
    }

    fn render_q1_stock_prompt_modal(&mut self, ctx: &egui::Context) {
        if !self.show_q1_stock_prompt {
            return;
        }
        let mut close_now = false;
        let mut refresh_now = false;
        let mut open_discord = false;
        let mut start_hz: Option<u32> = None;
        let mut picked_hz: Option<u32> = None;

        let adb_opt = self.status.as_ref().map(|s| s.adb.clone());
        let (boot_dot, boot_label) = match adb_opt.as_ref() {
            None => (DOT_IDLE, "Checking USB...".to_string()),
            Some(a) if !a.connected => (DOT_WARN, "USB not connected".to_string()),
            Some(a) if a.q1_boot_kind == Quest1BootKind::Hz104 => (DOT_OK, "Detected: 104 Hz boot image".to_string()),
            Some(a) if a.q1_boot_kind == Quest1BootKind::Hz90 => (DOT_OK, "Detected: 90 Hz boot image".to_string()),
            Some(a) if a.q1_boot_kind == Quest1BootKind::Stock || a.retimed_boot_detected == Some(false) => {
                (DOT_WARN, "Detected: Stock boot image (72 Hz max)".to_string())
            }
            Some(_) => (DOT_IDLE, "Detected: Unknown boot image".to_string()),
        };

        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("q1_stock_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let resp = ui.allocate_response(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    screen,
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(0x05, 0x06, 0x08, 195),
                );
                if resp.clicked() {
                    close_now = true;
                }
            });

        egui::Window::new("q1_stock_boot_modal")
            .order(egui::Order::Tooltip)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .auto_sized()
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(
                egui::Frame::new()
                    .fill(BG_DECK)
                    .stroke(Stroke::new(
                        1.0_f32,
                        if self.q1_prompt_error.is_some() {
                            ACCENT_AMBER
                        } else {
                            HAIRLINE_STRONG
                        },
                    ))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(egui::Margin::same(18)),
            )
            .show(ctx, |ui| {
                ui.set_width(390.0);
                ui.label(
                    RichText::new("Choose Quest 1 Refresh Rate")
                        .size(15.0)
                        .strong()
                        .color(TEXT_HI),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Pick the refresh rate you want to use so UnLinked can verify that your flashed boot.img matches before installing the Magisk module.")
                        .size(11.0)
                        .color(TEXT_MID),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    paint_dot(ui, boot_dot);
                    ui.add_space(4.0);
                    ui.label(RichText::new(boot_label).size(11.0).strong().color(TEXT_HI));
                });
                ui.add_space(12.0);

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    if hero_btn(
                        ui,
                        "90 Hz",
                        190.0,
                        36.0,
                        !self.is_busy(),
                        BTN_INSTALL_BG,
                        BTN_INSTALL_HOVER,
                        BTN_INSTALL_BORDER,
                        BTN_INSTALL_INK,
                    )
                    .clicked()
                    {
                        picked_hz = Some(90);
                    }
                    if hero_btn(
                        ui,
                        "104 Hz",
                        190.0,
                        36.0,
                        !self.is_busy(),
                        BTN_INSTALL_BG,
                        BTN_INSTALL_HOVER,
                        BTN_INSTALL_BORDER,
                        BTN_INSTALL_INK,
                    )
                    .clicked()
                    {
                        picked_hz = Some(104);
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.allocate_ui(Vec2::new(190.0, 14.0), |ui| {
                        ui.label(RichText::new("Requires 90 Hz boot.img").size(10.0).color(TEXT_LO));
                    });
                    ui.add_space(10.0);
                    ui.allocate_ui(Vec2::new(190.0, 14.0), |ui| {
                        ui.label(RichText::new("Requires 104 Hz boot.img").size(10.0).color(TEXT_LO));
                    });
                });

                if let Some((wanted_hz, ref err_msg)) = self.q1_prompt_error {
                    ui.add_space(12.0);
                    egui::Frame::new()
                        .fill(ACCENT_AMBER_BG)
                        .stroke(Stroke::new(1.0_f32, ACCENT_AMBER))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!("Cannot install for {wanted_hz} Hz yet"))
                                    .size(11.5)
                                    .strong()
                                    .color(ACCENT_AMBER),
                            );
                            ui.add_space(4.0);
                            ui.label(RichText::new(err_msg).size(10.5).color(TEXT_HI));
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(format!("{Q1_DISCORD_CHANNEL}: {Q1_DISCORD_URL}"))
                                    .size(10.0)
                                    .color(CH_HZ),
                            );
                        });
                }

                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if compact_btn(ui, "Open Discord", 122.0, true).clicked() {
                        open_discord = true;
                    }
                    if compact_btn(ui, "Refresh USB", 108.0, !self.is_busy()).clicked() {
                        refresh_now = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if link_btn(ui, "Close", true, TEXT_MID, TEXT_HI).clicked() {
                            close_now = true;
                        }
                    });
                });
            });

        if let Some(hz) = picked_hz {
            match adb_opt.as_ref() {
                None => {
                    self.q1_prompt_error = Some((
                        hz,
                        "Still checking USB. Wait a moment and click Refresh USB.".to_string(),
                    ));
                }
                Some(adb) if !adb.connected => {
                    self.q1_prompt_error = Some((
                        hz,
                        format!(
                            "Connect your Meta Quest 1 over USB first so UnLinked can verify that the {hz} Hz boot.img is flashed before installing the Magisk module."
                        ),
                    ));
                }
                Some(adb) => match validate_q1_boot_for_target_hz(adb, Some(hz)) {
                    Ok(()) => {
                        start_hz = Some(hz);
                    }
                    Err(msg) => {
                        self.q1_prompt_error = Some((hz, msg));
                    }
                },
            }
        }

        if let Some(hz) = start_hz {
            self.show_q1_stock_prompt = false;
            self.q1_prompt_error = None;
            self.spawn_action(ctx, "Install Patch", "Installing...", move |asar, adb| {
                install_patch_for_target_with_q1_hz(
                    asar,
                    adb,
                    Some(TargetMode::Quest1),
                    Some(hz),
                    false,
                    true,
                )
            });
        }
        if open_discord {
            open_url_in_browser(Q1_DISCORD_URL);
        }
        if refresh_now {
            self.spawn_refresh_status(ctx);
        }
        if close_now {
            self.show_q1_stock_prompt = false;
            self.q1_prompt_error = None;
        }
    }
}

// --- Custom Minimalist Hardware Widgets ---

fn format_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn deck_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_DECK)
        .stroke(Stroke::new(1.0_f32, HAIRLINE))
        .corner_radius(CornerRadius::same(11))
        .inner_margin(egui::Margin::symmetric(16, 13))
}

fn paint_accent_bar(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(3.5, 14.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(2), color);
}

fn section_header(ui: &mut egui::Ui, bar_color: Color32, title: &str, badge: &str, badge_col: Color32) {
    ui.horizontal(|ui| {
        paint_accent_bar(ui, bar_color);
        ui.add_space(6.0);
        ui.label(RichText::new(title).size(13.5).strong().color(TEXT_HI));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(badge).size(11.5).strong().color(badge_col));
        });
    });
}

fn paint_pill_tag(ui: &mut egui::Ui, text: &str, color: Color32) {
    let g = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(9.5), color);
    let pad = Vec2::new(7.0, 2.5);
    let (rect, _) = ui.allocate_exact_size(g.size() + pad * 2.0, Sense::hover());
    ui.painter().rect(
        rect,
        CornerRadius::same(4),
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 26),
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 90)),
        StrokeKind::Inside,
    );
    ui.painter().galley(rect.min + pad, g, color);
}

fn paint_hairline(ui: &mut egui::Ui) {
    let rect = ui.allocate_space(Vec2::new(ui.available_width(), 1.0)).1;
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        Stroke::new(1.0_f32, HAIRLINE),
    );
}

fn paint_dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.2, color);
}

fn paint_oval_shadow(ui: &mut egui::Ui, center: Pos2, rx: f32, ry: f32) {
    // Smooth dark contact shadow beneath floating headset (no hard-edged disc)
    let mut pts = Vec::with_capacity(28);
    for i in 0..28 {
        let a = (i as f32 / 28.0) * std::f32::consts::TAU;
        pts.push(Pos2::new(center.x + a.cos() * rx, center.y + a.sin() * ry));
    }
    ui.painter().add(egui::Shape::convex_polygon(
        pts,
        Color32::from_rgba_unmultiplied(0, 0, 0, 110),
        Stroke::NONE,
    ));
}

fn diag_toggle_btn(ui: &mut egui::Ui, text: &str, expanded: bool) -> egui::Response {
    let g = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(11.5), TEXT_LO);
    let desired = Vec2::new(14.0 + g.size().x + 4.0, g.size().y + 2.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let col = if hovered { TEXT_HI } else { TEXT_LO };
    let cx = rect.left() + 5.0;
    let cy = rect.center().y;
    let tri = if expanded {
        vec![
            Pos2::new(cx - 3.5, cy - 2.0),
            Pos2::new(cx + 3.5, cy - 2.0),
            Pos2::new(cx, cy + 2.8),
        ]
    } else {
        vec![
            Pos2::new(cx - 2.0, cy - 3.5),
            Pos2::new(cx + 2.8, cy),
            Pos2::new(cx - 2.0, cy + 3.5),
        ]
    };
    ui.painter()
        .add(egui::Shape::convex_polygon(tri, col, Stroke::NONE));
    ui.painter().galley(
        Pos2::new(rect.left() + 14.0, rect.center().y - g.size().y * 0.5),
        g,
        col,
    );
    resp
}

#[allow(clippy::too_many_arguments)]
fn headset_showcase_tile(
    ui: &mut egui::Ui,
    size: Vec2,
    tex: Option<&TextureHandle>,
    title: &str,
    hz_label: &str,
    note: &str,
    tint: Color32,
    installed: bool,
    detected: bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let bg = if hovered { BG_DECK_HOVER } else { BG_DECK };
    let border = if hovered {
        tint
    } else if detected {
        DOT_OK
    } else {
        HAIRLINE
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(12),
        bg,
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );

    // Subtle colored top bar tick
    let bar = Rect::from_min_size(
        Pos2::new(rect.left() + 18.0, rect.top() + 0.5),
        Vec2::new(28.0, 2.5),
    );
    ui.painter().rect_filled(bar, CornerRadius::same(1), tint);

    let img_center = Pos2::new(rect.center().x, rect.top() + 94.0);
    paint_oval_shadow(ui, Pos2::new(rect.center().x, rect.top() + 158.0), 68.0, 8.0);

    if let Some(t) = tex {
        let max_s = Vec2::new(rect.width() - 32.0, 128.0);
        let ts = t.size_vec2();
        let scale = (max_s.x / ts.x).min(max_s.y / ts.y);
        let draw_size = ts * scale;
        let draw_rect = Rect::from_center_size(img_center, draw_size);
        ui.painter().image(
            t.id(),
            draw_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }

    if detected || installed {
        let (badge_txt, badge_col) = if detected {
            ("CONNECTED", DOT_OK)
        } else {
            ("INSTALLED", tint)
        };
        let bgal = ui
            .painter()
            .layout_no_wrap(badge_txt.to_string(), FontId::proportional(9.0), badge_col);
        let pos = Pos2::new(rect.right() - bgal.size().x - 16.0, rect.top() + 12.0);
        ui.painter().circle_filled(
            Pos2::new(pos.x - 6.0, pos.y + bgal.size().y * 0.5),
            2.5,
            badge_col,
        );
        ui.painter().galley(pos, bgal, badge_col);
    }

    let title_g = ui
        .painter()
        .layout_no_wrap(title.to_string(), FontId::proportional(15.5), TEXT_HI);
    let hz_g = ui
        .painter()
        .layout_no_wrap(hz_label.to_string(), FontId::proportional(12.0), tint);
    let note_g = ui
        .painter()
        .layout_no_wrap(note.to_string(), FontId::proportional(10.5), TEXT_LO);

    ui.painter().galley(
        Pos2::new(rect.center().x - title_g.size().x * 0.5, rect.top() + 178.0),
        title_g,
        TEXT_HI,
    );
    ui.painter().galley(
        Pos2::new(rect.center().x - hz_g.size().x * 0.5, rect.top() + 202.0),
        hz_g,
        tint,
    );
    ui.painter().galley(
        Pos2::new(rect.center().x - note_g.size().x * 0.5, rect.top() + 224.0),
        note_g,
        TEXT_LO,
    );

    resp.clicked()
}

fn segmented_chip(
    ui: &mut egui::Ui,
    label: &str,
    width: f32,
    selected: bool,
    enabled: bool,
    active_fill: Color32,
    active_ink: Color32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(width, 27.0),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    if selected && enabled {
        ui.painter()
            .rect(rect, CornerRadius::same(6), active_fill, Stroke::NONE, StrokeKind::Inside);
    } else if selected && !enabled {
        ui.painter().rect(
            rect,
            CornerRadius::same(6),
            Color32::from_rgb(0x28, 0x2c, 0x36),
            Stroke::NONE,
            StrokeKind::Inside,
        );
    } else if hovered {
        ui.painter().rect(
            rect,
            CornerRadius::same(6),
            BG_DECK_HOVER,
            Stroke::NONE,
            StrokeKind::Inside,
        );
    }

    let ink = if !enabled {
        Color32::from_rgb(0x47, 0x4e, 0x5c)
    } else if selected {
        active_ink
    } else if hovered {
        TEXT_HI
    } else {
        TEXT_MID
    };

    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(11.0), ink);
    ui.painter().galley(
        Pos2::new(rect.center().x - g.size().x * 0.5, rect.center().y - g.size().y * 0.5),
        g,
        ink,
    );
    resp
}

#[allow(clippy::too_many_arguments)]
fn hero_btn(
    ui: &mut egui::Ui,
    label: &str,
    width: f32,
    height: f32,
    enabled: bool,
    fill_col: Color32,
    hover_col: Color32,
    border_col: Color32,
    ink_col: Color32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(width, height),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let fill = if !enabled {
        BG_TRACK
    } else if hovered {
        hover_col
    } else {
        fill_col
    };
    let border = if !enabled { HAIRLINE } else { border_col };
    let ink = if enabled { ink_col } else { TEXT_LO };
    ui.painter().rect(
        rect,
        CornerRadius::same(8),
        fill,
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
    let font_size = if height >= 38.0 { 13.0 } else { 12.0 };
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(font_size), ink);
    ui.painter().galley(
        Pos2::new(rect.center().x - g.size().x * 0.5, rect.center().y - g.size().y * 0.5),
        g,
        ink,
    );
    resp
}

fn accent_btn(
    ui: &mut egui::Ui,
    label: &str,
    width: f32,
    enabled: bool,
    fill_col: Color32,
    ink_col: Color32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(width, 32.0),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let fill = if !enabled {
        BG_TRACK
    } else if hovered {
        Color32::from_rgb(
            fill_col.r().saturating_add(16),
            fill_col.g().saturating_add(16),
            fill_col.b().saturating_add(16),
        )
    } else {
        fill_col
    };
    let ink = if enabled { ink_col } else { TEXT_LO };
    ui.painter()
        .rect(rect, CornerRadius::same(7), fill, Stroke::NONE, StrokeKind::Inside);
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(12.0), ink);
    ui.painter().galley(
        Pos2::new(rect.center().x - g.size().x * 0.5, rect.center().y - g.size().y * 0.5),
        g,
        ink,
    );
    resp
}

fn secondary_btn(
    ui: &mut egui::Ui,
    label: &str,
    width: f32,
    enabled: bool,
    spinner: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(width, 32.0),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let fill = if hovered { BG_DECK_HOVER } else { BG_TRACK };
    let border = if hovered { HAIRLINE_STRONG } else { HAIRLINE };
    let ink = if enabled { TEXT_HI } else { TEXT_LO };
    ui.painter().rect(
        rect,
        CornerRadius::same(7),
        fill,
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(11.5), ink);
    let total_w = if spinner { g.size().x + 20.0 } else { g.size().x };
    let start_x = rect.center().x - total_w * 0.5;
    let text_x = if spinner {
        let sr = Rect::from_center_size(Pos2::new(start_x + 6.0, rect.center().y), Vec2::splat(12.0));
        egui::Spinner::new().size(12.0).color(ink).paint_at(ui, sr);
        start_x + 20.0
    } else {
        start_x
    };
    ui.painter().galley(
        Pos2::new(text_x, rect.center().y - g.size().y * 0.5),
        g,
        ink,
    );
    resp
}

fn compact_btn(ui: &mut egui::Ui, label: &str, width: f32, enabled: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(width, 27.0),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let fill = if hovered { BG_DECK_HOVER } else { BG_TRACK };
    let border = if hovered { HAIRLINE_STRONG } else { HAIRLINE };
    let ink = if enabled { TEXT_HI } else { TEXT_LO };
    ui.painter().rect(
        rect,
        CornerRadius::same(6),
        fill,
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(11.0), ink);
    ui.painter().galley(
        Pos2::new(rect.center().x - g.size().x * 0.5, rect.center().y - g.size().y * 0.5),
        g,
        ink,
    );
    resp
}

fn ghost_btn(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    let ink = if enabled { TEXT_MID } else { TEXT_LO };
    let g = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(11.0), ink);
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(g.size().x + 18.0, 24.0),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let fill = if hovered { BG_DECK_HOVER } else { BG_DECK };
    let border = if hovered { HAIRLINE_STRONG } else { HAIRLINE };
    ui.painter().rect(
        rect,
        CornerRadius::same(6),
        fill,
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
    ui.painter().galley(
        Pos2::new(rect.center().x - g.size().x * 0.5, rect.center().y - g.size().y * 0.5),
        g,
        if hovered { TEXT_HI } else { ink },
    );
    resp
}

fn link_btn(
    ui: &mut egui::Ui,
    text: &str,
    enabled: bool,
    color: Color32,
    hover_color: Color32,
) -> egui::Response {
    let g = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(11.5), color);
    let (rect, resp) = ui.allocate_exact_size(
        g.size() + Vec2::new(4.0, 2.0),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let col = if !enabled {
        TEXT_LO
    } else if hovered {
        hover_color
    } else {
        color
    };
    ui.painter().galley(
        Pos2::new(rect.left() + 2.0, rect.center().y - g.size().y * 0.5),
        g,
        col,
    );
    resp
}

fn apply_studio_style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.window_fill = BG_CANVAS;
    v.panel_fill = BG_CANVAS;
    v.extreme_bg_color = BG_CONSOLE;
    v.window_stroke = Stroke::new(1.0_f32, HAIRLINE);
    v.window_corner_radius = CornerRadius::same(10);
    v.selection.bg_fill = Color32::from_rgb(0x23, 0x35, 0x48);
    v.selection.stroke = Stroke::new(1.0_f32, CH_HZ);
    v.widgets.noninteractive.bg_fill = BG_DECK;
    v.widgets.noninteractive.weak_bg_fill = BG_DECK;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, HAIRLINE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_HI);
    v.widgets.inactive.bg_fill = BG_TRACK;
    v.widgets.inactive.weak_bg_fill = BG_TRACK;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, HAIRLINE_STRONG);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_HI);
    v.widgets.inactive.corner_radius = CornerRadius::same(6);
    v.widgets.hovered.bg_fill = BG_DECK_HOVER;
    v.widgets.hovered.weak_bg_fill = BG_DECK_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, HAIRLINE_STRONG);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT_HI);
    v.widgets.hovered.corner_radius = CornerRadius::same(6);
    v.widgets.active.bg_fill = CH_HZ;
    v.widgets.active.weak_bg_fill = CH_HZ;
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, CH_HZ_INK);
    v.widgets.active.corner_radius = CornerRadius::same(6);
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
    let initial_hz = pred::active_link_hz();
    let resolved_ui = resolve_initial_ui_mode(initial_ui_mode, initial_mode, initial_advanced);
    let (init_w, init_h) = match (resolved_ui, initial_mode) {
        (None, None) => (MODE_PICKER_W, MODE_PICKER_H),
        (_, None) => (PICKER_W, PICKER_H),
        (Some(UiControlMode::MetaLink), Some(TargetMode::Quest3)) => (Q3_MINIMAL_W, Q3_MINIMAL_H),
        (_, Some(TargetMode::Quest3)) if initial_advanced => (Q3_ADV_W, Q3_ADV_H),
        (_, Some(TargetMode::Quest3)) => {
            let warn_extra = if initial_hz > Q3_SAFE_HZ_CEILING {
                Q3_MAIN_WARN_EXTRA_H
            } else {
                0.0
            };
            (Q3_MAIN_W, Q3_MAIN_H + warn_extra)
        }
        (_, Some(TargetMode::Quest1 | TargetMode::QuestPro)) => (LEGACY_W, LEGACY_H),
    };
    let mut vp = egui::ViewportBuilder::default()
        .with_inner_size([init_w, init_h])
        .with_min_inner_size([MIN_W, MIN_H])
        .with_title(APP_TITLE);

    if let Ok((rgba, width, height)) = decode_png_rgba(ICON_PNG) {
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
    fn embedded_png_decodes_to_rgba() {
        for bytes in [ICON_PNG, QUEST1_PNG, QUESTPRO_PNG, QUEST3_PNG] {
            let (rgba, w, h) = decode_png_rgba(bytes).expect("PNG must decode");
            assert!(w > 0 && h > 0);
            assert_eq!(rgba.len(), (w as usize) * (h as usize) * 4);
        }
    }

    #[test]
    fn install_gate_checks_adb_q1_and_qpro() {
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
}
