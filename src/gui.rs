use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, RichText, Sense, Stroke, TextureHandle,
    Vec2,
};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;

use crate::adb::{
    deploy_q1_timing_module, deploy_qpro_timing_module, extract_q1_module_and_open_folder,
    AdbStatus,
};
use crate::asar::{check_asar_status, remove_ui_hook_files, write_ui_hook_files};
use crate::config::{APP_TITLE, APP_VERSION, ICON_PNG};
use crate::diagnostics::{diagnose_latest_log, DiagnoseReport};
use crate::ops::{
    apply_configuration, fix_link_wont_launch, get_full_status, reset_to_stock, ApplyRequest,
    FullStatus,
};
use crate::win32::{read_hkcu_remote_headset, run_elevated_ops, ElevatedOps};

const BG_DARK: Color32 = Color32::from_rgb(0x11, 0x12, 0x14);
const PANEL_BG: Color32 = Color32::from_rgb(0x18, 0x19, 0x1c);
const CTRL_BG: Color32 = Color32::from_rgb(0x22, 0x24, 0x28);
const CTRL_HOVER: Color32 = Color32::from_rgb(0x2a, 0x2d, 0x33);
const BORDER: Color32 = Color32::from_rgb(0x2b, 0x2d, 0x33);
const BORDER_STRONG: Color32 = Color32::from_rgb(0x3a, 0x3d, 0x45);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xe5, 0xe7, 0xeb);
const TEXT_MUTED: Color32 = Color32::from_rgb(0x9c, 0xa3, 0xaf);
const ACCENT: Color32 = Color32::from_rgb(0x2f, 0x6f, 0xeb);
const OK_GREEN: Color32 = Color32::from_rgb(0x2e, 0xa0, 0x43);
const WARN_AMBER: Color32 = Color32::from_rgb(0xd2, 0x99, 0x22);
const WARN_TEXT: Color32 = Color32::from_rgb(0xe3, 0xb3, 0x41);
const ERR_RED: Color32 = Color32::from_rgb(0xda, 0x36, 0x33);
const TRANSFER_BLUE: Color32 = Color32::from_rgb(0x38, 0xbd, 0xf8);
const SELECTED_CARD_BG: Color32 = Color32::from_rgb(0x1c, 0x26, 0x38);
const CONSOLE_BG: Color32 = Color32::from_rgb(0x0d, 0x0e, 0x10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    General,
    Diagnostics,
    Tools,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeadsetFamily {
    Quest1,
    QuestPro,
}

impl HeadsetFamily {
    fn as_str(self) -> &'static str {
        match self {
            HeadsetFamily::Quest1 => "quest1",
            HeadsetFamily::QuestPro => "questpro",
        }
    }

    fn from_str(s: &str) -> Self {
        if s.eq_ignore_ascii_case("questpro") {
            HeadsetFamily::QuestPro
        } else {
            HeadsetFamily::Quest1
        }
    }

    fn hz_list(self) -> &'static [u32] {
        match self {
            HeadsetFamily::Quest1 => &[72, 90, 104],
            HeadsetFamily::QuestPro => &[72, 90, 100, 110, 120, 144, 165, 180],
        }
    }

    fn max_hz(self) -> u32 {
        match self {
            HeadsetFamily::Quest1 => 104,
            HeadsetFamily::QuestPro => 180,
        }
    }

    fn default_ui_rates(self) -> &'static str {
        match self {
            HeadsetFamily::Quest1 => "90, 104",
            HeadsetFamily::QuestPro => "72, 90, 120, 144, 165, 180",
        }
    }

    fn recommended_for_hz(self, hz: u32) -> (u32, u32) {
        match (self, hz) {
            (HeadsetFamily::Quest1, 72) => (150, 2880),
            (HeadsetFamily::Quest1, 90) => (150, 2880),
            (HeadsetFamily::Quest1, 104) => (110, 2352),
            (HeadsetFamily::Quest1, h) if h > 95 => (110, 2352),
            (HeadsetFamily::Quest1, _) => (150, 2880),
            (HeadsetFamily::QuestPro, 72) => (350, 3968),
            (HeadsetFamily::QuestPro, h) if h <= 120 => (300, 3664),
            (HeadsetFamily::QuestPro, h) if h <= 144 => (280, 3456),
            (HeadsetFamily::QuestPro, h) if h <= 165 => (260, 3200),
            (HeadsetFamily::QuestPro, _) => (240, 2944),
        }
    }

    fn preset_params(self, mode: QualityMode) -> (u32, u32, u32) {
        match (self, mode) {
            (HeadsetFamily::Quest1, QualityMode::LowLatency) => (104, 110, 2352),
            (HeadsetFamily::Quest1, QualityMode::HighQuality) => (104, 130, 2560),
            (HeadsetFamily::QuestPro, QualityMode::LowLatency) => (90, 300, 3664),
            (HeadsetFamily::QuestPro, QualityMode::HighQuality) => (90, 450, 3968),
            (_, QualityMode::Custom) => (72, 150, 2880),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QualityMode {
    LowLatency,
    HighQuality,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyGate {
    pub allowed: bool,
    pub reason: String,
}

pub fn evaluate_apply_gate(adb: Option<&AdbStatus>, target_hz: u32) -> ApplyGate {
    let Some(adb) = adb else {
        return ApplyGate {
            allowed: false,
            reason: "Checking ADB headset status...".to_string(),
        };
    };
    if !adb.connected {
        return ApplyGate {
            allowed: false,
            reason: "Connect a Quest 1 or Quest Pro over ADB first.".to_string(),
        };
    }
    if !adb.supported {
        return ApplyGate {
            allowed: false,
            reason: adb
                .unsupported_reason
                .clone()
                .unwrap_or_else(|| "Unsupported headset connected.".to_string()),
        };
    }
    if adb.device_code.as_deref() == Some("monterey") && target_hz > 72 {
        if adb.retimed_boot_detected == Some(false) {
            return ApplyGate {
                allowed: false,
                reason: "Install a 90/104 Hz retimed boot image on Quest 1 first.".to_string(),
            };
        }
        if adb.timing_module_installed == Some(false) {
            return ApplyGate {
                allowed: false,
                reason: "Install q1_link_104hz timing module first.".to_string(),
            };
        }
    }
    if adb.device_code.as_deref() == Some("seacliff") && target_hz > 90 {
        let panel_max = adb.panel_max_fps.unwrap_or(90);
        if adb.oc_module.is_none() && panel_max < target_hz {
            return ApplyGate {
                allowed: false,
                reason: "Install CreoleVR/quest-pro-display-overclock (qp_refresh120/165) on Quest Pro first."
                    .to_string(),
            };
        }
        if adb.oc_module.as_deref() == Some("qp_refresh120") && target_hz > 120 {
            return ApplyGate {
                allowed: false,
                reason: "qp_refresh120 is capped at 120 Hz; install qp_refresh165 for 144-180 Hz."
                    .to_string(),
            };
        }
        if panel_max < target_hz {
            return ApplyGate {
                allowed: false,
                reason: format!(
                    "Connected Quest Pro reports max {panel_max} Hz, below {target_hz} Hz."
                ),
            };
        }
        if adb.timing_module_installed == Some(false) {
            return ApplyGate {
                allowed: false,
                reason: "Install qpro_link_oc timing module first.".to_string(),
            };
        }
    }
    ApplyGate {
        allowed: true,
        reason: String::new(),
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

enum BgEvent {
    StatusReady {
        status: FullStatus,
        sync_fields: bool,
    },
    ActionFinished {
        title: String,
        ok: bool,
        logs: Vec<String>,
        status: FullStatus,
    },
    DiagnoseReady(DiagnoseReport),
}

struct ToastBanner {
    ok: bool,
    title: String,
    logs: Vec<String>,
}

pub struct UnLinkedApp {
    asar_path: PathBuf,
    adb_path: Option<String>,
    tx: Sender<BgEvent>,
    rx: Receiver<BgEvent>,
    busy: bool,
    status: Option<FullStatus>,
    diag: Option<DiagnoseReport>,
    icon_tex: Option<TextureHandle>,
    active_tab: Tab,

    family: HeadsetFamily,
    quality: QualityMode,
    hz: u32,
    bitrate: u32,
    encode_width: u32,
    hevc: u32,
    num_slices: u32,
    ui_rates_text: String,
    patch_ui: bool,
    apply_adb: bool,
    asw_disabled: bool,
    restart_service: bool,

    toast: Option<ToastBanner>,
    tech_log: String,
}

impl UnLinkedApp {
    fn new(cc: &eframe::CreationContext<'_>, asar_path: PathBuf, adb_path: Option<String>) -> Self {
        apply_flat_dark_style(&cc.egui_ctx);

        let icon_tex = decode_png_rgba(ICON_PNG).ok().map(|(rgba, w, h)| {
            let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
            cc.egui_ctx
                .load_texture("unlinked-icon", img, egui::TextureOptions::LINEAR)
        });

        let (tx, rx) = mpsc::channel();
        let mut app = Self {
            asar_path,
            adb_path,
            tx,
            rx,
            busy: false,
            status: None,
            diag: None,
            icon_tex,
            active_tab: Tab::General,
            family: HeadsetFamily::Quest1,
            quality: QualityMode::LowLatency,
            hz: 104,
            bitrate: 110,
            encode_width: 2352,
            hevc: 0,
            num_slices: 5,
            ui_rates_text: "90, 104".to_string(),
            patch_ui: true,
            apply_adb: true,
            asw_disabled: true,
            restart_service: true,
            toast: None,
            tech_log: "Ready.".to_string(),
        };
        app.spawn_refresh_status(&cc.egui_ctx, true);
        app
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

    fn select_family(&mut self, fam: HeadsetFamily, apply_preset: bool) {
        self.family = fam;
        self.ui_rates_text = fam.default_ui_rates().to_string();
        if apply_preset {
            let mode = if self.quality == QualityMode::Custom {
                QualityMode::LowLatency
            } else {
                self.quality
            };
            self.select_quality(mode);
        } else {
            self.hz = self.hz.clamp(60, self.family.max_hz());
        }
    }

    fn select_quality(&mut self, mode: QualityMode) {
        self.quality = mode;
        if mode == QualityMode::Custom {
            return;
        }
        let (hz, bitrate, width) = self.family.preset_params(mode);
        self.hz = hz;
        self.bitrate = bitrate;
        self.encode_width = width;
    }

    fn select_hz(&mut self, hz: u32, apply_recommended: bool) {
        self.hz = hz.clamp(60, self.family.max_hz());
        if apply_recommended {
            let (bitrate, width) = self.family.recommended_for_hz(self.hz);
            self.bitrate = bitrate;
            self.encode_width = width;
        }
    }

    fn parse_ui_rates(&self) -> Vec<u32> {
        self.ui_rates_text
            .split(',')
            .filter_map(|s| s.trim().parse::<u32>().ok())
            .filter(|&n| (60..=180).contains(&n))
            .collect()
    }

    fn sync_from_status(&mut self, st: &FullStatus) {
        if st.adb.connected && st.adb.supported {
            if let Some(ref fam) = st.adb.headset_family {
                self.select_family(HeadsetFamily::from_str(fam), false);
            }
        }
        if let Some(hz) = st.registry.refresh_rate {
            self.select_hz(hz, false);
        }
        if let Some(b) = st.registry.bitrate_mbps {
            self.bitrate = b.clamp(20, 960);
        }
        if let Some(w) = st.registry.encode_width {
            self.encode_width = w.min(4096);
        }
        if let Some(c) = st.registry.hevc {
            self.hevc = if c != 0 { 1 } else { 0 };
        }
        if let Some(s) = st.registry.num_slices {
            self.num_slices = s.clamp(1, 5);
        }
        self.asw_disabled = st.asw_disabled == Some(1);
        if !st.ui_hook.extra_rates.is_empty() {
            self.ui_rates_text = st
                .ui_hook
                .extra_rates
                .iter()
                .map(|x| x.to_string())
                .collect::<Vec<_>>()
                .join(", ");
        }
    }

    fn spawn_refresh_status(&mut self, ctx: &egui::Context, sync_fields: bool) {
        self.busy = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let asar_path = self.asar_path.clone();
        let adb_path = self.adb_path.clone();
        thread::spawn(move || {
            let status = get_full_status(&asar_path, adb_path.as_deref());
            let _ = tx.send(BgEvent::StatusReady {
                status,
                sync_fields,
            });
            ctx.request_repaint();
        });
    }

    fn spawn_diagnose(&mut self, ctx: &egui::Context) {
        self.busy = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let rep = diagnose_latest_log();
            let _ = tx.send(BgEvent::DiagnoseReady(rep));
            ctx.request_repaint();
        });
    }

    fn spawn_action<F>(&mut self, ctx: &egui::Context, title: &str, f: F)
    where
        F: FnOnce(&Path, Option<&str>) -> (bool, Vec<String>) + Send + 'static,
    {
        self.busy = true;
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

    fn poll_events(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            self.busy = false;
            match ev {
                BgEvent::StatusReady {
                    status,
                    sync_fields,
                } => {
                    if sync_fields {
                        self.sync_from_status(&status);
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
                    self.toast = Some(ToastBanner { ok, title, logs });
                    self.status = Some(status);
                }
                BgEvent::DiagnoseReady(rep) => {
                    self.diag = Some(rep);
                }
            }
        }
    }

    fn render_header(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(ref tex) = self.icon_tex {
                ui.add(egui::Image::new(tex).fit_to_exact_size(Vec2::splat(22.0)));
            }
            ui.label(
                RichText::new(APP_TITLE)
                    .size(16.0)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.label(
                RichText::new(format!("v{APP_VERSION}"))
                    .size(11.0)
                    .monospace()
                    .color(TEXT_MUTED),
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (ui_color, ui_text) = match &self.status {
                    None => (TEXT_MUTED, "UI: ...".to_string()),
                    Some(st) if st.asar.version == "v2" && st.ui_hook.hook_exists => {
                        (OK_GREEN, "UI: V2".to_string())
                    }
                    Some(st) if st.asar.version == "v1-upgrade-available" => {
                        (WARN_AMBER, "UI: V1 (upgrade available)".to_string())
                    }
                    Some(st) => (WARN_AMBER, format!("UI: {}", st.asar.version)),
                };
                status_pill(ui, ui_color, &ui_text);
                ui.add_space(10.0);

                let (svc_color, svc_text) = match &self.status {
                    None => (TEXT_MUTED, "OVRService: ...".to_string()),
                    Some(st) => (
                        if st.ovr_service == "RUNNING" {
                            OK_GREEN
                        } else {
                            ERR_RED
                        },
                        format!("OVRService: {}", st.ovr_service),
                    ),
                };
                status_pill(ui, svc_color, &svc_text);
                ui.add_space(10.0);

                let (adb_color, adb_text) = match &self.status {
                    None => (TEXT_MUTED, "ADB: checking".to_string()),
                    Some(st) if st.adb.connected && st.adb.supported => (
                        OK_GREEN,
                        format!(
                            "ADB: {} ({} Hz)",
                            st.adb.device_name.as_deref().unwrap_or("Quest"),
                            if st.adb.refresh_rate.is_empty() {
                                "?"
                            } else {
                                &st.adb.refresh_rate
                            }
                        ),
                    ),
                    Some(st) if st.adb.connected && !st.adb.supported => (
                        ERR_RED,
                        format!(
                            "ADB: unsupported ({})",
                            st.adb.device_name.as_deref().unwrap_or("?")
                        ),
                    ),
                    Some(_) => (WARN_AMBER, "ADB: disconnected".to_string()),
                };
                status_pill(ui, adb_color, &adb_text);
            });
        });

        ui.add_space(8.0);
        ui.separator();
    }

    fn render_tabs(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (tab, label) in [
                (Tab::General, "General"),
                (Tab::Diagnostics, "Diagnostics"),
                (Tab::Tools, "Tools"),
            ] {
                let selected = self.active_tab == tab;
                let text = RichText::new(label)
                    .size(13.0)
                    .strong()
                    .color(if selected { TEXT_PRIMARY } else { TEXT_MUTED });
                let btn = egui::Button::new(text)
                    .fill(if selected { CTRL_BG } else { Color32::TRANSPARENT })
                    .stroke(if selected {
                        Stroke::new(1.0_f32, ACCENT)
                    } else {
                        Stroke::NONE
                    })
                    .corner_radius(CornerRadius::same(4));
                if ui.add_sized([105.0, 28.0], btn).clicked() {
                    self.active_tab = tab;
                    if tab == Tab::Diagnostics && self.diag.is_none() && !self.busy {
                        self.spawn_diagnose(ctx);
                    }
                }
            }
        });
        ui.add_space(10.0);
    }

    fn render_banners(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let Some(st) = self.status.clone() else {
            return;
        };
        let adb = &st.adb;

        if !adb.connected {
            let msg = format!(
                "{} Connect your Meta Quest 1 or Meta Quest Pro over USB with ADB enabled before applying.",
                adb.error
                    .as_deref()
                    .unwrap_or("No headset connected over ADB.")
            );
            banner_frame(WARN_AMBER).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(msg).color(WARN_TEXT).size(12.5));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(!self.busy, egui::Button::new("Re-check ADB"))
                            .clicked()
                        {
                            self.spawn_refresh_status(ctx, true);
                        }
                    });
                });
            });
            ui.add_space(8.0);
        } else if !adb.supported {
            let msg = adb.unsupported_reason.clone().unwrap_or_else(|| {
                "Unsupported headset connected. Only Meta Quest 1 and Meta Quest Pro are supported."
                    .to_string()
            });
            banner_frame(ERR_RED).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(msg)
                            .color(Color32::from_rgb(0xf8, 0x71, 0x71))
                            .size(12.5),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(!self.busy, egui::Button::new("Re-check ADB"))
                            .clicked()
                        {
                            self.spawn_refresh_status(ctx, true);
                        }
                    });
                });
            });
            ui.add_space(8.0);
        }

        let is_q1 = adb.connected && adb.device_code.as_deref() == Some("monterey");
        if is_q1 && adb.retimed_boot_detected == Some(false) {
            let msg = format!(
                "Stock Quest 1 boot image detected (display max: {} Hz). You must flash a 90 Hz / 104 Hz retimed boot image on this Quest 1 before using rates above 72 Hz.",
                adb.panel_max_fps.unwrap_or(72)
            );
            banner_frame(WARN_AMBER).show(ui, |ui| {
                ui.label(RichText::new(msg).color(WARN_TEXT).size(12.5));
            });
            ui.add_space(8.0);
        }

        if is_q1 && adb.retimed_boot_detected != Some(false) && adb.timing_module_installed == Some(false)
        {
            banner_frame(WARN_AMBER).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(
                            "Quest 1 timing module (q1_link_104hz) is not installed on the headset. Install it and reboot before applying 90/104 Hz.",
                        )
                        .color(WARN_TEXT)
                        .size(12.5),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                !self.busy,
                                egui::Button::new("Install Timing Module").fill(ACCENT),
                            )
                            .clicked()
                        {
                            self.spawn_action(ctx, "Timing module deployment", |_, adb_override| {
                                match deploy_q1_timing_module(adb_override) {
                                    Ok(m) => (true, vec![m]),
                                    Err(e) => (false, vec![e]),
                                }
                            });
                        }
                    });
                });
            });
            ui.add_space(8.0);
        }

        let is_qpro = adb.connected && adb.device_code.as_deref() == Some("seacliff");
        if is_qpro && self.hz > 90 {
            let panel_max = adb.panel_max_fps.unwrap_or(90);
            if (adb.oc_module.is_none() && panel_max < self.hz)
                || (adb.oc_module.as_deref() == Some("qp_refresh120") && self.hz > 120)
                || panel_max < self.hz
            {
                let msg = if adb.oc_module.as_deref() == Some("qp_refresh120") && self.hz > 120 {
                    format!(
                        "Quest Pro module qp_refresh120 supports up to 120 Hz ({} Hz selected). Install qp_refresh165 from CreoleVR/quest-pro-display-overclock in Magisk and reboot.",
                        self.hz
                    )
                } else {
                    format!(
                        "Stock Meta Quest Pro detected ({panel_max} Hz max). Rates above 90 Hz require CreoleVR/quest-pro-display-overclock (qp_refresh120 up to 120 Hz or qp_refresh165 up to 180 Hz) installed in Magisk."
                    )
                };
                banner_frame(WARN_AMBER).show(ui, |ui| {
                    ui.label(RichText::new(msg).color(WARN_TEXT).size(12.5));
                });
                ui.add_space(8.0);
            } else if adb.timing_module_installed == Some(false) {
                banner_frame(WARN_AMBER).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(
                                "Quest Pro Link timing module (qpro_link_oc) is not installed on the headset. Install it and reboot before applying >90 Hz in Meta Horizon Link.",
                            )
                            .color(WARN_TEXT)
                            .size(12.5),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    !self.busy,
                                    egui::Button::new("Install Quest Pro Timing Module").fill(ACCENT),
                                )
                                .clicked()
                            {
                                self.spawn_action(
                                    ctx,
                                    "Quest Pro timing module deployment",
                                    |_, adb_override| match deploy_qpro_timing_module(adb_override) {
                                        Ok(m) => (true, vec![m]),
                                        Err(e) => (false, vec![e]),
                                    },
                                );
                            }
                        });
                    });
                });
                ui.add_space(8.0);
            }
        }
    }

    fn render_general(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        self.render_banners(ctx, ui);

        // Headset panel
        card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("HEADSET")
                        .size(11.5)
                        .strong()
                        .color(TEXT_MUTED),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(!self.busy, egui::Button::new("Detect ADB"))
                        .clicked()
                    {
                        self.spawn_refresh_status(ctx, true);
                    }
                });
            });
            ui.add_space(8.0);

            ui.columns(2, |cols| {
                if headset_card(
                    &mut cols[0],
                    "Quest 1",
                    "72 / 90 / 104 Hz (retimed boot + module)",
                    self.family == HeadsetFamily::Quest1,
                ) {
                    self.select_family(HeadsetFamily::Quest1, true);
                }
                if headset_card(
                    &mut cols[1],
                    "Quest Pro",
                    "72 / 90 Hz stock | 100 - 180 Hz (CreoleVR OC)",
                    self.family == HeadsetFamily::QuestPro,
                ) {
                    self.select_family(HeadsetFamily::QuestPro, true);
                }
            });
        });

        ui.add_space(10.0);

        // Refresh rate & profile panel
        card_frame().show(ui, |ui| {
            ui.label(
                RichText::new("REFRESH RATE & PROFILE")
                    .size(11.5)
                    .strong()
                    .color(TEXT_MUTED),
            );
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                for &rate in self.family.hz_list() {
                    let active = self.hz == rate;
                    let btn = egui::Button::new(
                        RichText::new(format!("{rate} Hz"))
                            .strong()
                            .color(if active { Color32::WHITE } else { TEXT_PRIMARY }),
                    )
                    .fill(if active { ACCENT } else { CTRL_BG })
                    .stroke(Stroke::new(1.0_f32, if active { ACCENT } else { BORDER }))
                    .corner_radius(CornerRadius::same(6));
                    if ui.add_sized([74.0, 28.0], btn).clicked() {
                        self.select_hz(rate, true);
                    }
                }
            });

            ui.add_space(8.0);

            ui.horizontal(|ui| {
                let max_hz = self.family.max_hz();
                let slider_w = (ui.available_width() - 96.0).max(160.0);
                let mut hz_val = self.hz;
                ui.spacing_mut().slider_width = slider_w;
                if ui
                    .add(egui::Slider::new(&mut hz_val, 60..=max_hz).show_value(false))
                    .changed()
                {
                    self.quality = QualityMode::Custom;
                    self.select_hz(hz_val, true);
                }
                let mut num_val = self.hz;
                if ui
                    .add(
                        egui::DragValue::new(&mut num_val)
                            .range(60..=max_hz)
                            .suffix(" Hz")
                            .speed(0.5),
                    )
                    .changed()
                {
                    self.quality = QualityMode::Custom;
                    self.select_hz(num_val, true);
                }
            });

            if self.family == HeadsetFamily::Quest1 && self.hz > 72 {
                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x14, 0x15, 0x18))
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "Quest 1 >72 Hz requires a 90/104 Hz retimed boot image and the q1_link_104hz Magisk timing module.",
                            )
                            .size(12.0)
                            .color(TEXT_MUTED),
                        );
                    });
            } else if self.family == HeadsetFamily::QuestPro && self.hz > 90 {
                ui.add_space(6.0);
                let note_text = if self.hz > 120 {
                    "Quest Pro 144-180 Hz requires CreoleVR qp_refresh165 + qpro_link_oc timing module. Direct mode disables color correction and may show faint LCD ghosting."
                } else {
                    "Quest Pro 100-120 Hz requires CreoleVR qp_refresh120 (or qp_refresh165) + qpro_link_oc Link timing module."
                };
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x14, 0x15, 0x18))
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.label(RichText::new(note_text).size(12.0).color(TEXT_MUTED));
                    });
            }

            ui.add_space(8.0);

            // 3-way profile bar
            egui::Frame::new()
                .fill(Color32::from_rgb(0x12, 0x13, 0x16))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(egui::Margin::same(3))
                .show(ui, |ui| {
                    ui.columns(3, |cols| {
                        for (idx, (mode, label)) in [
                            (QualityMode::LowLatency, "Low Latency"),
                            (QualityMode::HighQuality, "High Quality"),
                            (QualityMode::Custom, "Custom"),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let active = self.quality == mode;
                            let btn = egui::Button::new(
                                RichText::new(label)
                                    .size(12.0)
                                    .strong()
                                    .color(if active { TEXT_PRIMARY } else { TEXT_MUTED }),
                            )
                            .fill(if active {
                                CTRL_HOVER
                            } else {
                                Color32::TRANSPARENT
                            })
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(4));
                            if cols[idx]
                                .add_sized([cols[idx].available_width(), 26.0], btn)
                                .clicked()
                            {
                                self.select_quality(mode);
                            }
                        }
                    });
                });

            ui.add_space(8.0);

            ui.horizontal(|ui| {
                ui.checkbox(&mut self.patch_ui, "Patch Meta Horizon UI (app.asar V2)");
                ui.add_space(16.0);
                ui.checkbox(&mut self.apply_adb, "Apply via ADB");
            });
        });

        ui.add_space(10.0);

        // Collapsible Advanced section
        card_frame().show(ui, |ui| {
            let header = format!("Advanced   ({} Mbps / {}px)", self.bitrate, self.encode_width);
            egui::CollapsingHeader::new(RichText::new(header).strong().size(12.5))
                .default_open(self.quality == QualityMode::Custom)
                .show(ui, |ui| {
                    ui.add_space(6.0);
                    egui::Grid::new("adv_grid")
                        .num_columns(3)
                        .spacing([12.0, 8.0])
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new("Bitrate (Mbps)").size(11.5).color(TEXT_MUTED));
                                ui.add(
                                    egui::DragValue::new(&mut self.bitrate)
                                        .range(20..=960)
                                        .speed(2),
                                );
                            });
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("Encode Width (px, 0 = auto)")
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut self.encode_width)
                                        .range(0..=4096)
                                        .speed(16),
                                );
                            });
                            ui.vertical(|ui| {
                                ui.label(RichText::new("Codec").size(11.5).color(TEXT_MUTED));
                                egui::ComboBox::from_id_salt("codec_combo")
                                    .selected_text(if self.hevc == 1 {
                                        "HEVC (H.265)"
                                    } else {
                                        "AVC (H.264)"
                                    })
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(&mut self.hevc, 0, "AVC (H.264)");
                                        ui.selectable_value(&mut self.hevc, 1, "HEVC (H.265)");
                                    });
                            });
                            ui.end_row();

                            ui.vertical(|ui| {
                                ui.label(RichText::new("Slices").size(11.5).color(TEXT_MUTED));
                                egui::ComboBox::from_id_salt("slices_combo")
                                    .selected_text(format!("{}", self.num_slices))
                                    .show_ui(ui, |ui| {
                                        for s in 1..=5 {
                                            ui.selectable_value(
                                                &mut self.num_slices,
                                                s,
                                                format!("{s}"),
                                            );
                                        }
                                    });
                            });
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("UI Refresh List (Hz)")
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                );
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.ui_rates_text)
                                        .desired_width(140.0),
                                );
                            });
                            ui.end_row();
                        });

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut self.asw_disabled, "Disable ASW");
                        ui.add_space(14.0);
                        ui.checkbox(&mut self.restart_service, "Restart OVRService");
                    });
                });
        });

        ui.add_space(10.0);

        // Actions row
        let gate = evaluate_apply_gate(self.status.as_ref().map(|s| &s.adb), self.hz);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.busy, egui::Button::new("Reset to Stock").min_size(Vec2::new(112.0, 30.0)))
                .clicked()
            {
                let restart = self.restart_service;
                self.spawn_action(ctx, "Restore stock defaults", move |asar, _| {
                    reset_to_stock(true, restart, 0, asar)
                });
            }

            let fix_btn = egui::Button::new(
                RichText::new("Fix: Meta Horizon Link won't launch").color(WARN_TEXT),
            )
            .fill(CTRL_BG)
            .stroke(Stroke::new(1.0_f32, WARN_AMBER))
            .min_size(Vec2::new(225.0, 30.0));
            if ui
                .add_enabled(!self.busy, fix_btn)
                .on_hover_text(
                    "Clears RefreshRate from the registry, closes hung Meta Horizon Link processes, and restarts OVRService",
                )
                .clicked()
            {
                self.spawn_action(ctx, "Meta Horizon Link launch fix", |_, _| {
                    fix_link_wont_launch(true)
                });
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let apply_btn = egui::Button::new(
                    RichText::new(format!("Apply & Restart ({} Hz)", self.hz))
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(ACCENT)
                .min_size(Vec2::new(175.0, 32.0));

                let resp = ui.add_enabled(!self.busy && gate.allowed, apply_btn);
                let resp = if !gate.allowed {
                    resp.on_disabled_hover_text(&gate.reason)
                } else {
                    resp
                };
                if resp.clicked() {
                    let req = ApplyRequest {
                        hz: Some(self.hz),
                        bitrate: Some(self.bitrate),
                        dbr: Some(0),
                        dbr_max: Some(0),
                        encode_width: Some(self.encode_width),
                        hevc: Some(self.hevc),
                        num_slices: Some(self.num_slices),
                        asw_disabled: Some(if self.asw_disabled { 1 } else { 0 }),
                        patch_ui: self.patch_ui,
                        apply_adb: self.apply_adb,
                        restart_service: self.restart_service,
                        ui_rates: Some(self.parse_ui_rates()),
                        headset_family: Some(self.family.as_str().to_string()),
                        allow_offline: false,
                        force: false,
                        adb_only: false,
                    };
                    let hz = self.hz;
                    self.spawn_action(ctx, &format!("Apply {hz} Hz"), move |asar, adb| {
                        apply_configuration(req, asar, adb)
                    });
                }
            });
        });

        if let Some(ref toast) = self.toast {
            ui.add_space(10.0);
            let border = if toast.ok { OK_GREEN } else { ERR_RED };
            banner_frame(border).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(&toast.title)
                            .strong()
                            .color(if toast.ok { TEXT_PRIMARY } else { Color32::from_rgb(0xf8, 0x71, 0x71) }),
                    );
                    for item in &toast.logs {
                        ui.label(RichText::new(format!("  - {item}")).size(12.0).color(TEXT_MUTED));
                    }
                });
            });
        }
    }

    fn render_diagnostics(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("LATEST XRSTREAMING SESSION TELEMETRY")
                        .size(11.5)
                        .strong()
                        .color(TEXT_MUTED),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(!self.busy, egui::Button::new("Analyze Log"))
                        .clicked()
                    {
                        self.spawn_diagnose(ctx);
                    }
                });
            });

            ui.add_space(10.0);

            let Some(ref d) = self.diag else {
                ui.label(
                    RichText::new("Click \"Analyze Log\" to inspect the latest OVRService session.")
                        .color(TEXT_MUTED),
                );
                return;
            };

            if !d.found {
                ui.label(
                    RichText::new(d.error.as_deref().unwrap_or("No log found.")).color(WARN_TEXT),
                );
                return;
            }

            if let Some(w) = d.windows.last() {
                let budget = if w.budget_ms > 0.0 { w.budget_ms } else { 10.0 };
                ui.columns(3, |cols| {
                    kpi_box(
                        &mut cols[0],
                        "Target / Budget",
                        &format!("{} Hz ({:.2} ms)", w.fps, budget),
                    );
                    kpi_box(
                        &mut cols[1],
                        "Stream",
                        &format!("{} {} @ {:.0} Mbps", w.codec, w.encode_res, w.bitrate_mbps_p50),
                    );
                    kpi_box(
                        &mut cols[2],
                        "Glitches / Dropped",
                        &format!("{} / {}", w.glitches_high_bitrate, w.lost_pc_presented_frames),
                    );
                });

                ui.add_space(12.0);
                let max_scale = (budget * 1.45).max(w.decode_p95_ms * 1.1).max(14.0);
                latency_bar(
                    ui,
                    "Encode (NVENC)",
                    w.encode_p50_ms,
                    w.encode_p95_ms,
                    budget,
                    max_scale,
                    ACCENT,
                );
                latency_bar(
                    ui,
                    "Transfer",
                    w.transfer_p50_ms,
                    w.transfer_p95_ms,
                    budget,
                    max_scale,
                    TRANSFER_BLUE,
                );
                latency_bar(
                    ui,
                    "Decode (Headset)",
                    w.decode_p50_ms,
                    w.decode_p95_ms,
                    budget,
                    max_scale,
                    OK_GREEN,
                );
                ui.add_space(6.0);
            }

            for f in &d.findings {
                let is_warn = f.contains("BOTTLENECK") || f.contains("MISMATCH") || f.contains("GLITCHES");
                let col = if is_warn {
                    WARN_TEXT
                } else if f.starts_with("OK:") {
                    Color32::from_rgb(0x56, 0xd3, 0x64)
                } else {
                    TEXT_MUTED
                };
                ui.label(RichText::new(f).size(12.5).color(col));
            }
        });
    }

    fn render_tools(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        // Card 1: Link won't launch
        card_frame().show(ui, |ui| {
            ui.label(
                RichText::new("META HORIZON LINK WON'T LAUNCH")
                    .size(11.5)
                    .strong()
                    .color(TEXT_MUTED),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "If Meta Horizon Link hangs on startup or fails to open after changing refresh rate, clears RefreshRate from the registry, closes hung client processes, and restarts OVRService.",
                )
                .size(12.5)
                .color(TEXT_MUTED),
            );
            ui.add_space(8.0);
            let btn = egui::Button::new(
                RichText::new("Fix: Meta Horizon Link won't launch").color(WARN_TEXT),
            )
            .fill(CTRL_BG)
            .stroke(Stroke::new(1.0_f32, WARN_AMBER));
            if ui.add_enabled(!self.busy, btn).clicked() {
                self.spawn_action(ctx, "Meta Horizon Link launch fix", |_, _| {
                    fix_link_wont_launch(true)
                });
            }
        });

        ui.add_space(10.0);

        // Card 2: UI patcher
        card_frame().show(ui, |ui| {
            ui.label(
                RichText::new("META HORIZON CLIENT UI (app.asar)")
                    .size(11.5)
                    .strong()
                    .color(TEXT_MUTED),
            );
            ui.add_space(6.0);
            let detail = match &self.status {
                None => "Checking status...".to_string(),
                Some(st) if st.asar.version == "v2" && st.ui_hook.hook_exists => format!(
                    "V2 patched ({}/{}). Unlocked UI rates: {:?} Hz.",
                    st.asar.patched, st.asar.total, st.ui_hook.extra_rates
                ),
                Some(st) => format!(
                    "{} ({}/{} patched) at {}",
                    st.asar.version, st.asar.patched, st.asar.total, st.asar.path
                ),
            };
            ui.label(RichText::new(detail).size(12.5).color(TEXT_MUTED));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let extra_rates = self.parse_ui_rates();
                if ui
                    .add_enabled(
                        !self.busy,
                        egui::Button::new(RichText::new("Patch / Update UI").color(Color32::WHITE))
                            .fill(ACCENT),
                    )
                    .clicked()
                {
                    let rates = if extra_rates.is_empty() {
                        vec![90, 104]
                    } else {
                        extra_rates
                    };
                    self.spawn_action(ctx, "Patch UI V2", move |asar, _| {
                        let reg = read_hkcu_remote_headset();
                        if let Err(e) = write_ui_hook_files(&rates, reg.refresh_rate) {
                            return (false, vec![e]);
                        }
                        let st = check_asar_status(asar);
                        if st.pending == 0 && st.unknown == 0 && st.exists {
                            return (
                                true,
                                vec![format!(
                                    "Meta Horizon UI is already patched (V2 {}/{}).",
                                    st.patched, st.total
                                )],
                            );
                        }
                        let ops = ElevatedOps {
                            asar_action: Some("patch".to_string()),
                            asar_path: Some(asar.to_string_lossy().to_string()),
                            ..Default::default()
                        };
                        match run_elevated_ops(&ops) {
                            Ok(m) => (true, m),
                            Err(e) => (false, e.lines().map(|s| s.to_string()).collect()),
                        }
                    });
                }
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Restore Backup"))
                    .clicked()
                {
                    self.spawn_action(ctx, "Restore app.asar backup", |asar, _| {
                        let ops = ElevatedOps {
                            asar_action: Some("revert".to_string()),
                            asar_path: Some(asar.to_string_lossy().to_string()),
                            ..Default::default()
                        };
                        match run_elevated_ops(&ops) {
                            Ok(m) => {
                                remove_ui_hook_files();
                                (true, m)
                            }
                            Err(e) => (false, e.lines().map(|s| s.to_string()).collect()),
                        }
                    });
                }
            });
        });

        ui.add_space(10.0);

        // Card 3: Quest 1 timing module
        card_frame().show(ui, |ui| {
            ui.label(
                RichText::new("QUEST 1 TIMING MODULE (q1_link_104hz.zip)")
                    .size(11.5)
                    .strong()
                    .color(TEXT_MUTED),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Extends xrs-hmdconfig.capnp.bin to expose 90 / 104 Hz on rooted Quest 1 headsets running a retimed boot image.",
                )
                .size(12.5)
                .color(TEXT_MUTED),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Install via ADB"))
                    .clicked()
                {
                    self.spawn_action(ctx, "Timing module deployment", |_, adb| {
                        match deploy_q1_timing_module(adb) {
                            Ok(m) => (true, vec![m]),
                            Err(e) => (false, vec![e]),
                        }
                    });
                }
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Open Folder"))
                    .clicked()
                {
                    self.spawn_action(ctx, "Open module folder", |_, _| {
                        match extract_q1_module_and_open_folder() {
                            Ok(dir) => (true, vec![format!("Opened folder {}", dir.display())]),
                            Err(e) => (false, vec![e]),
                        }
                    });
                }
            });
        });

        ui.add_space(10.0);

        // Card 4: Quest Pro Link timing module
        card_frame().show(ui, |ui| {
            ui.label(
                RichText::new("QUEST PRO LINK TIMING MODULE (qpro_link_oc)")
                    .size(11.5)
                    .strong()
                    .color(TEXT_MUTED),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Pulls your Quest Pro xrs-hmdconfig.capnp.bin via root, extends it for 72..180 Hz, and installs qpro_link_oc via Magisk for use with CreoleVR/quest-pro-display-overclock.",
                )
                .size(12.5)
                .color(TEXT_MUTED),
            );
            ui.add_space(8.0);
            if ui
                .add_enabled(!self.busy, egui::Button::new("Generate & Install via ADB"))
                .clicked()
            {
                self.spawn_action(ctx, "Quest Pro timing module deployment", |_, adb| {
                    match deploy_qpro_timing_module(adb) {
                        Ok(m) => (true, vec![m]),
                        Err(e) => (false, vec![e]),
                    }
                });
            }
        });

        ui.add_space(10.0);

        // Output log box
        card_frame().show(ui, |ui| {
            ui.label(
                RichText::new("OUTPUT LOG")
                    .size(11.5)
                    .strong()
                    .color(TEXT_MUTED),
            );
            ui.add_space(6.0);
            egui::Frame::new()
                .fill(CONSOLE_BG)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(180.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut self.tech_log)
                                    .font(FontId::monospace(11.5))
                                    .text_color(Color32::from_rgb(0xc9, 0xd1, 0xd9))
                                    .desired_width(f32::INFINITY)
                                    .frame(false)
                                    .interactive(false),
                            );
                        });
                });
        });
    }
}

impl eframe::App for UnLinkedApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events();

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_DARK)
                    .inner_margin(egui::Margin::symmetric(18, 14)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    self.render_header(ui);
                    self.render_tabs(ctx, ui);
                    match self.active_tab {
                        Tab::General => self.render_general(ctx, ui),
                        Tab::Diagnostics => self.render_diagnostics(ctx, ui),
                        Tab::Tools => self.render_tools(ctx, ui),
                    }
                });
            });
    }
}

fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(PANEL_BG)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(14, 12))
}

fn banner_frame(stroke_color: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::from_rgb(0x17, 0x19, 0x1e))
        .stroke(Stroke::new(1.0_f32, stroke_color))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(14, 10))
}

fn status_pill(ui: &mut egui::Ui, dot_color: Color32, text: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 3.5, dot_color);
        ui.label(RichText::new(text).size(12.0).color(TEXT_MUTED));
    });
}

fn headset_card(ui: &mut egui::Ui, title: &str, subtitle: &str, selected: bool) -> bool {
    let fill = if selected { SELECTED_CARD_BG } else { CTRL_BG };
    let stroke = if selected { ACCENT } else { BORDER };
    let resp = egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, stroke))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(title).size(13.0).strong().color(TEXT_PRIMARY));
            ui.label(RichText::new(subtitle).size(11.5).color(TEXT_MUTED));
        });
    resp.response.interact(Sense::click()).clicked()
}

fn kpi_box(ui: &mut egui::Ui, label: &str, value: &str) {
    egui::Frame::new()
        .fill(Color32::from_rgb(0x14, 0x15, 0x18))
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(label).size(11.0).color(TEXT_MUTED));
            ui.label(
                RichText::new(value)
                    .size(14.0)
                    .strong()
                    .monospace()
                    .color(TEXT_PRIMARY),
            );
        });
}

fn latency_bar(
    ui: &mut egui::Ui,
    label: &str,
    p50_ms: f64,
    p95_ms: f64,
    budget_ms: f64,
    max_scale: f64,
    default_color: Color32,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(12.0).color(TEXT_PRIMARY));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(format!(
                    "p50 {p50_ms:.2} ms / p95 {p95_ms:.2} ms (budget {budget_ms:.2} ms)"
                ))
                .size(12.0)
                .color(TEXT_MUTED),
            );
        });
    });

    let avail_w = ui.available_width().max(100.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, 12.0), Sense::hover());
    let painter = ui.painter();

    painter.rect_filled(rect, CornerRadius::same(3), BG_DARK);
    painter.rect_stroke(
        rect,
        CornerRadius::same(3),
        Stroke::new(1.0_f32, BORDER),
        egui::StrokeKind::Inside,
    );

    let fill_frac = (p95_ms / max_scale).clamp(0.0, 1.0) as f32;
    let fill_color = if p95_ms > budget_ms {
        ERR_RED
    } else if p95_ms > budget_ms * 0.9 {
        WARN_AMBER
    } else {
        default_color
    };
    if fill_frac > 0.0 {
        let mut fill_rect = rect.shrink(1.0);
        fill_rect.max.x = fill_rect.min.x + (fill_rect.width() * fill_frac);
        painter.rect_filled(fill_rect, CornerRadius::same(2), fill_color);
    }

    let budget_frac = (budget_ms / max_scale).clamp(0.0, 0.98) as f32;
    let bx = rect.min.x + rect.width() * budget_frac;
    painter.line_segment(
        [egui::pos2(bx, rect.min.y), egui::pos2(bx, rect.max.y)],
        Stroke::new(2.0_f32, TEXT_PRIMARY),
    );
    ui.add_space(8.0);
}

fn apply_flat_dark_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = BG_DARK;
    visuals.panel_fill = BG_DARK;
    visuals.extreme_bg_color = CONSOLE_BG;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_corner_radius = CornerRadius::same(6);
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.noninteractive.bg_fill = PANEL_BG;
    visuals.widgets.noninteractive.weak_bg_fill = PANEL_BG;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.bg_fill = CTRL_BG;
    visuals.widgets.inactive.weak_bg_fill = CTRL_BG;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.bg_fill = CTRL_HOVER;
    visuals.widgets.hovered.weak_bg_fill = CTRL_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.bg_fill = ACCENT;
    visuals.widgets.active.weak_bg_fill = ACCENT;
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    ctx.set_visuals(visuals);
}

pub fn launch_native_gui(asar_path: &Path, adb_path: Option<&str>) -> i32 {
    let mut vp = egui::ViewportBuilder::default()
        .with_inner_size([900.0, 720.0])
        .with_min_inner_size([760.0, 620.0])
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
        ..Default::default()
    };

    let asar = asar_path.to_path_buf();
    let adb = adb_path.map(|s| s.to_string());

    match eframe::run_native(
        APP_TITLE,
        options,
        Box::new(move |cc| Ok(Box::new(UnLinkedApp::new(cc, asar, adb)))),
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
        let (rgba, w, h) = decode_png_rgba(ICON_PNG).expect("PNG icon must decode");
        assert!(w > 0 && h > 0);
        assert_eq!(rgba.len(), (w as usize) * (h as usize) * 4);
    }

    #[test]
    fn apply_gate_enforces_adb_and_q1_safety() {
        assert!(!evaluate_apply_gate(None, 90).allowed);

        let disconnected = AdbStatus::default();
        assert!(!evaluate_apply_gate(Some(&disconnected), 90).allowed);

        let unsupported = AdbStatus {
            connected: true,
            supported: false,
            unsupported_reason: Some("Quest 3 unsupported".to_string()),
            ..Default::default()
        };
        assert!(!evaluate_apply_gate(Some(&unsupported), 90).allowed);

        let q1_stock_boot = AdbStatus {
            connected: true,
            supported: true,
            device_code: Some("monterey".to_string()),
            retimed_boot_detected: Some(false),
            timing_module_installed: Some(true),
            ..Default::default()
        };
        assert!(!evaluate_apply_gate(Some(&q1_stock_boot), 104).allowed);
        assert!(evaluate_apply_gate(Some(&q1_stock_boot), 72).allowed);

        let q1_no_mod = AdbStatus {
            connected: true,
            supported: true,
            device_code: Some("monterey".to_string()),
            retimed_boot_detected: Some(true),
            timing_module_installed: Some(false),
            ..Default::default()
        };
        assert!(!evaluate_apply_gate(Some(&q1_no_mod), 90).allowed);

        let q1_ready = AdbStatus {
            connected: true,
            supported: true,
            device_code: Some("monterey".to_string()),
            retimed_boot_detected: Some(true),
            timing_module_installed: Some(true),
            ..Default::default()
        };
        assert!(evaluate_apply_gate(Some(&q1_ready), 104).allowed);

        let qpro_stock = AdbStatus {
            connected: true,
            supported: true,
            device_code: Some("seacliff".to_string()),
            panel_max_fps: Some(90),
            oc_module: None,
            ..Default::default()
        };
        assert!(evaluate_apply_gate(Some(&qpro_stock), 90).allowed);
        assert!(!evaluate_apply_gate(Some(&qpro_stock), 120).allowed);

        let qpro_120_no_mod = AdbStatus {
            connected: true,
            supported: true,
            device_code: Some("seacliff".to_string()),
            panel_max_fps: Some(120),
            oc_module: Some("qp_refresh120".to_string()),
            timing_module_installed: Some(false),
            ..Default::default()
        };
        assert!(!evaluate_apply_gate(Some(&qpro_120_no_mod), 120).allowed);
        assert!(!evaluate_apply_gate(Some(&qpro_120_no_mod), 165).allowed);

        let qpro_165_ready = AdbStatus {
            connected: true,
            supported: true,
            device_code: Some("seacliff".to_string()),
            panel_max_fps: Some(180),
            oc_module: Some("qp_refresh165".to_string()),
            timing_module_installed: Some(true),
            ..Default::default()
        };
        assert!(evaluate_apply_gate(Some(&qpro_165_ready), 180).allowed);
    }
}
