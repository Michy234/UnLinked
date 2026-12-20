use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontId, Layout, Pos2, Rect, RichText, Sense,
    Stroke, StrokeKind, TextStyle, TextWrapMode, TextureHandle, Vec2, WidgetText,
};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;

use crate::adb::AdbStatus;
use crate::config::{APP_TITLE, APP_VERSION, ICON_PNG, Q1_DISCORD_CHANNEL, Q1_DISCORD_URL, QPRO_OC_URL};
use crate::diagnostics::{diagnose_latest_log, DiagnoseReport};
use crate::logger::export_support_log;
use crate::ops::{
    fix_link_wont_launch, get_full_status, install_headset_timing_module, install_patch,
    remove_patch, FullStatus,
};
use crate::win32::{open_url_in_browser, reveal_file_in_explorer};

const BG_DARK: Color32 = Color32::from_rgb(0x11, 0x12, 0x14);
const PANEL_BG: Color32 = Color32::from_rgb(0x18, 0x19, 0x1c);
const FOOTER_BG: Color32 = Color32::from_rgb(0x14, 0x15, 0x18);
const CONSOLE_BG: Color32 = Color32::from_rgb(0x0d, 0x0e, 0x10);
const CTRL_BG: Color32 = Color32::from_rgb(0x1f, 0x21, 0x27);
const CTRL_HOVER: Color32 = Color32::from_rgb(0x26, 0x29, 0x30);
const BORDER: Color32 = Color32::from_rgb(0x26, 0x28, 0x2e);
const BORDER_STRONG: Color32 = Color32::from_rgb(0x36, 0x39, 0x42);
const PILL_BG: Color32 = Color32::from_rgb(0x1e, 0x20, 0x26);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xec, 0xee, 0xf2);
const TEXT_MUTED: Color32 = Color32::from_rgb(0x9c, 0xa3, 0xaf);
const TEXT_DIM: Color32 = Color32::from_rgb(0x6b, 0x72, 0x80);
const OK_GREEN: Color32 = Color32::from_rgb(0x2e, 0xa0, 0x43);
const OK_TEXT: Color32 = Color32::from_rgb(0x56, 0xd3, 0x64);
const WARN_AMBER: Color32 = Color32::from_rgb(0xd2, 0x99, 0x22);
const WARN_TEXT: Color32 = Color32::from_rgb(0xe3, 0xb3, 0x41);
const ERR_RED: Color32 = Color32::from_rgb(0xda, 0x36, 0x33);
const ERR_TEXT: Color32 = Color32::from_rgb(0xf8, 0x71, 0x71);
const LINK_REPAIR: Color32 = Color32::from_rgb(0xd4, 0xa2, 0x4c);
const LINK_REPAIR_HOVER: Color32 = Color32::from_rgb(0xf0, 0xc4, 0x6c);

const BASE_WIN_W: f32 = 460.0;
const BASE_WIN_H: f32 = 340.0;
const MIN_WIN_W: f32 = 420.0;
const MIN_WIN_H: f32 = 300.0;
const DIAG_EXTRA_H: f32 = 210.0;

#[derive(Clone, Copy)]
struct ActionPalette {
    fill: Color32,
    hover_fill: Color32,
    active_fill: Color32,
    border: Color32,
    hover_border: Color32,
    text: Color32,
    disabled_fill: Color32,
    disabled_border: Color32,
    disabled_text: Color32,
}

const INSTALL_PALETTE: ActionPalette = ActionPalette {
    fill: Color32::from_rgb(0x2f, 0x6f, 0xeb),
    hover_fill: Color32::from_rgb(0x3b, 0x7b, 0xf6),
    active_fill: Color32::from_rgb(0x25, 0x5c, 0xc7),
    border: Color32::from_rgb(0x47, 0x84, 0xf5),
    hover_border: Color32::from_rgb(0x5c, 0x94, 0xf7),
    text: Color32::WHITE,
    disabled_fill: Color32::from_rgb(0x1c, 0x21, 0x2b),
    disabled_border: Color32::from_rgb(0x2a, 0x30, 0x3e),
    disabled_text: TEXT_DIM,
};

const UNINSTALL_PALETTE: ActionPalette = ActionPalette {
    fill: Color32::from_rgb(0x29, 0x17, 0x19),
    hover_fill: Color32::from_rgb(0x37, 0x1d, 0x20),
    active_fill: Color32::from_rgb(0x43, 0x22, 0x26),
    border: Color32::from_rgb(0x7d, 0x30, 0x35),
    hover_border: Color32::from_rgb(0xa6, 0x3d, 0x44),
    text: Color32::from_rgb(0xf8, 0x71, 0x71),
    disabled_fill: Color32::from_rgb(0x1d, 0x19, 0x1a),
    disabled_border: Color32::from_rgb(0x33, 0x25, 0x27),
    disabled_text: TEXT_DIM,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallGate {
    pub allowed: bool,
    pub reason: String,
}

pub fn evaluate_install_gate(adb: Option<&AdbStatus>) -> InstallGate {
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
    match adb.device_code.as_deref() {
        Some("monterey") => {
            if adb.retimed_boot_detected == Some(false) {
                return InstallGate {
                    allowed: false,
                    reason: format!(
                        "Stock Quest 1 boot image detected (72 Hz max). Get the 90/104 Hz patch on Discord in {Q1_DISCORD_CHANNEL}: {Q1_DISCORD_URL}"
                    ),
                };
            }
            InstallGate {
                allowed: true,
                reason: String::new(),
            }
        }
        Some("seacliff") => {
            let panel_max = adb.panel_max_fps.unwrap_or(90);
            if adb.oc_module.is_none() && panel_max <= 90 {
                return InstallGate {
                    allowed: false,
                    reason: format!(
                        "Stock Quest Pro detected ({panel_max} Hz max). Install CreoleVR/quest-pro-display-overclock first: {QPRO_OC_URL}"
                    ),
                };
            }
            InstallGate {
                allowed: true,
                reason: String::new(),
            }
        }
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum BusyKind {
    Idle,
    InitialCheck,
    Refreshing,
    Action { label: String, is_uninstall: bool },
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

struct ResultBanner {
    ok: bool,
    title: String,
    logs: Vec<String>,
}

pub struct UnLinkedApp {
    asar_path: PathBuf,
    adb_path: Option<String>,
    tx: Sender<BgEvent>,
    rx: Receiver<BgEvent>,
    busy: BusyKind,
    status: Option<FullStatus>,
    diag: Option<DiagnoseReport>,
    icon_tex: Option<TextureHandle>,
    result: Option<ResultBanner>,
    show_diagnostics: bool,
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
            busy: BusyKind::Idle,
            status: None,
            diag: None,
            icon_tex,
            result: None,
            show_diagnostics: false,
            tech_log: "Ready.".to_string(),
        };
        app.spawn_refresh_status(&cc.egui_ctx);
        app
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

    fn spawn_action<F>(
        &mut self,
        ctx: &egui::Context,
        title: &str,
        busy_label: &str,
        is_uninstall: bool,
        f: F,
    ) where
        F: FnOnce(&Path, Option<&str>) -> (bool, Vec<String>) + Send + 'static,
    {
        self.busy = BusyKind::Action {
            label: busy_label.to_string(),
            is_uninstall,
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

    fn poll_events(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            self.busy = BusyKind::Idle;
            match ev {
                BgEvent::StatusReady(status) => {
                    self.status = Some(status);
                }
                BgEvent::ActionFinished {
                    title,
                    ok,
                    logs,
                    status,
                } => {
                    self.append_log(&logs);
                    self.result = Some(ResultBanner { ok, title, logs });
                    self.status = Some(status);
                }
                BgEvent::DiagnoseReady(rep) => {
                    self.diag = Some(rep);
                }
                BgEvent::ExportFinished(res) => match res {
                    Ok(path) => {
                        let msg = format!("Support log saved to {}", path.display());
                        self.append_log(std::slice::from_ref(&msg));
                        self.result = Some(ResultBanner {
                            ok: true,
                            title: "Support Log Saved".to_string(),
                            logs: vec![msg],
                        });
                        reveal_file_in_explorer(&path);
                    }
                    Err(e) => {
                        let msg = format!("Failed to export support log: {e}");
                        self.append_log(std::slice::from_ref(&msg));
                        self.result = Some(ResultBanner {
                            ok: false,
                            title: "Support Log Export Failed".to_string(),
                            logs: vec![msg],
                        });
                    }
                },
            }
        }
    }

    fn render_hero_brand(&self, ui: &mut egui::Ui) {
        let icon_w = if self.icon_tex.is_some() { 30.0 } else { 0.0 };
        let icon_gap = if self.icon_tex.is_some() { 10.0 } else { 0.0 };
        let title_galley = ui.painter().layout_no_wrap(
            APP_TITLE.to_string(),
            FontId::proportional(19.0),
            TEXT_PRIMARY,
        );
        let ver_text = format!("v{APP_VERSION}");
        let ver_galley = ui
            .painter()
            .layout_no_wrap(ver_text.clone(), FontId::monospace(10.5), TEXT_MUTED);
        let pill_pad = Vec2::new(7.0, 3.0);
        let pill_size = ver_galley.size() + pill_pad * 2.0;
        let pill_gap = 8.0;
        let total_w = icon_w + icon_gap + title_galley.size().x + pill_gap + pill_size.x;
        let lead = ((ui.available_width() - total_w) * 0.5).max(0.0);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(lead);
            if let Some(ref tex) = self.icon_tex {
                ui.add(egui::Image::new(tex).fit_to_exact_size(Vec2::splat(30.0)));
                ui.add_space(icon_gap);
            }
            ui.label(
                RichText::new(APP_TITLE)
                    .size(19.0)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(pill_gap);
            let (pill_rect, _) = ui.allocate_exact_size(pill_size, Sense::hover());
            ui.painter()
                .rect(pill_rect, CornerRadius::same(4), PILL_BG, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
            ui.painter().galley(
                Pos2::new(pill_rect.left() + pill_pad.x, pill_rect.center().y - ver_galley.size().y * 0.5),
                ver_galley,
                TEXT_MUTED,
            );
        });

        ui.add_space(8.0);

        let (patch_dot, patch_text) = match &self.status {
            None => (TEXT_DIM, "Checking..."),
            Some(st) if st.patch_installed => (OK_GREEN, "Patch installed"),
            Some(_) => (TEXT_DIM, "Patch not installed"),
        };
        let (svc_dot, svc_text) = match &self.status {
            None => (TEXT_DIM, "OVRService ...".to_string()),
            Some(st) if st.ovr_service == "RUNNING" => (OK_GREEN, "OVRService running".to_string()),
            Some(st) => (ERR_RED, format!("OVRService {}", st.ovr_service.to_ascii_lowercase())),
        };

        let dot_w = 7.0;
        let dot_gap = 6.0;
        let sep_text = "  \u{00b7}  ";
        let patch_galley = ui
            .painter()
            .layout_no_wrap(patch_text.to_string(), FontId::proportional(11.5), TEXT_MUTED);
        let sep_galley = ui
            .painter()
            .layout_no_wrap(sep_text.to_string(), FontId::proportional(11.5), TEXT_DIM);
        let svc_galley = ui
            .painter()
            .layout_no_wrap(svc_text.clone(), FontId::proportional(11.5), TEXT_MUTED);

        let status_w = dot_w + dot_gap + patch_galley.size().x + sep_galley.size().x + dot_w + dot_gap + svc_galley.size().x;
        let status_lead = ((ui.available_width() - status_w) * 0.5).max(0.0);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(status_lead);
            paint_status_dot(ui, patch_dot);
            ui.add_space(dot_gap);
            ui.label(RichText::new(patch_text).size(11.5).color(TEXT_MUTED));
            ui.label(RichText::new(sep_text).size(11.5).color(TEXT_DIM));
            paint_status_dot(ui, svc_dot);
            ui.add_space(dot_gap);
            ui.label(RichText::new(svc_text).size(11.5).color(TEXT_MUTED));
        });
    }

    fn render_primary_action(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let patch_installed = self.status.as_ref().is_some_and(|s| s.patch_installed);
        let gate = evaluate_install_gate(self.status.as_ref().map(|s| &s.adb));

        let (label, palette, enabled, show_spinner, tooltip): (
            String,
            ActionPalette,
            bool,
            bool,
            Option<&str>,
        ) = match &self.busy {
            BusyKind::InitialCheck => (
                "Checking status...".to_string(),
                INSTALL_PALETTE,
                false,
                true,
                None,
            ),
            BusyKind::Action {
                label,
                is_uninstall,
            } => (
                label.clone(),
                if *is_uninstall {
                    UNINSTALL_PALETTE
                } else {
                    INSTALL_PALETTE
                },
                false,
                true,
                None,
            ),
            BusyKind::Idle | BusyKind::Refreshing | BusyKind::Diagnosing | BusyKind::ExportingLog => {
                let can_act = !self.is_busy();
                if patch_installed {
                    (
                        "Uninstall Patch".to_string(),
                        UNINSTALL_PALETTE,
                        can_act,
                        false,
                        None,
                    )
                } else {
                    let allowed = can_act && gate.allowed;
                    let tip = if !gate.allowed && !gate.reason.is_empty() {
                        Some(gate.reason.as_str())
                    } else {
                        None
                    };
                    ("Install Patch".to_string(), INSTALL_PALETTE, allowed, false, tip)
                }
            }
        };

        let resp = hero_action_button(ui, &label, enabled, show_spinner, palette);
        let resp = if let Some(tip) = tooltip {
            resp.on_disabled_hover_text(tip)
        } else {
            resp
        };
        if resp.clicked() {
            if patch_installed {
                self.spawn_action(
                    ctx,
                    "Uninstall Patch",
                    "Uninstalling patch...",
                    true,
                    |asar, adb| remove_patch(asar, adb, true),
                );
            } else {
                self.spawn_action(
                    ctx,
                    "Install Patch",
                    "Installing patch...",
                    false,
                    |asar, adb| install_patch(asar, adb, false, true),
                );
            }
        }

        ui.add_space(8.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(
                    "Select your refresh rate inside Meta Horizon Link\nDevices -> Graphics Preferences",
                )
                .size(11.5)
                .color(TEXT_DIM),
            );
        });
    }

    fn render_headset_strip(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let border_col = match self.status.as_ref().map(|s| &s.adb) {
            Some(adb) if !adb.connected => WARN_AMBER,
            Some(adb) if adb.connected && !adb.supported => ERR_RED,
            Some(adb)
                if adb.connected
                    && adb.device_code.as_deref() == Some("monterey")
                    && (adb.retimed_boot_detected == Some(false)
                        || adb.timing_module_pending_reboot
                        || adb.timing_module_installed == Some(false)) =>
            {
                WARN_AMBER
            }
            Some(adb)
                if adb.connected
                    && adb.device_code.as_deref() == Some("seacliff")
                    && ((adb.oc_module.is_none() && adb.panel_max_fps.unwrap_or(90) <= 90)
                        || adb.timing_module_pending_reboot
                        || adb.timing_module_installed == Some(false)) =>
            {
                WARN_AMBER
            }
            _ => BORDER,
        };

        let refresh_label = if self.busy == BusyKind::Refreshing {
            "Refreshing..."
        } else {
            "Refresh"
        };
        let can_refresh = !self.is_busy();

        let mut do_refresh = false;
        let mut do_install_module = false;
        card_frame(border_col).show(ui, |ui| {
            let Some(ref st) = self.status else {
                ui.horizontal(|ui| {
                    paint_status_dot(ui, TEXT_DIM);
                    ui.label(
                        RichText::new("Checking headset over ADB...")
                            .size(12.0)
                            .color(TEXT_MUTED),
                    );
                });
                return;
            };
            let adb = &st.adb;

            if !adb.connected {
                let err_msg = adb.error.as_deref();
                let (dot, title, body) = match err_msg {
                    None | Some("No headset connected over ADB.") => (
                        WARN_AMBER,
                        "No headset detected over USB (ADB)",
                        "Connect your Quest 1 or Quest Pro over USB with USB Debugging enabled so UnLinked can verify the retimed boot image and install the required headset timing module. Without the headset module active, selecting >72 Hz will bootloop Meta Horizon Link.",
                    ),
                    Some(msg) if msg.to_ascii_lowercase().contains("not authorized") => (
                        WARN_AMBER,
                        "Headset awaiting USB authorization",
                        msg,
                    ),
                    Some(msg) => (
                        WARN_AMBER,
                        "ADB connection issue",
                        msg,
                    ),
                };
                if headset_header_row(ui, dot, title, WARN_TEXT, refresh_label, can_refresh) {
                    do_refresh = true;
                }
                ui.add_space(4.0);
                ui.label(RichText::new(body).size(11.5).color(TEXT_MUTED));
                return;
            }

            if !adb.supported {
                let name = adb.device_name.as_deref().unwrap_or("Unknown headset");
                let code = adb.device_code.as_deref().unwrap_or("unknown");
                if headset_header_row(
                    ui,
                    ERR_RED,
                    &format!("{name} ({code}) - Unsupported"),
                    ERR_TEXT,
                    refresh_label,
                    can_refresh,
                ) {
                    do_refresh = true;
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Only Meta Quest 1 and Meta Quest Pro are supported.")
                        .size(11.5)
                        .color(TEXT_MUTED),
                );
                return;
            }

            let code = adb.device_code.as_deref().unwrap_or("");
            if code == "monterey" {
                match adb.retimed_boot_detected {
                    Some(false) => {
                        if headset_header_row(
                            ui,
                            WARN_AMBER,
                            "Meta Quest 1 - Stock 72 Hz boot detected",
                            WARN_TEXT,
                            refresh_label,
                            can_refresh,
                        ) {
                            do_refresh = true;
                        }
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!(
                                "Flash a 90/104 Hz retimed boot image first from Discord ({Q1_DISCORD_CHANNEL}):"
                            ))
                            .size(11.5)
                            .color(TEXT_MUTED),
                        );
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            if compact_ghost_button(
                                ui,
                                &format!("Open Discord ({Q1_DISCORD_CHANNEL})"),
                                true,
                            )
                            .clicked()
                            {
                                open_url_in_browser(Q1_DISCORD_URL);
                            }
                            ui.label(
                                RichText::new(Q1_DISCORD_URL)
                                    .monospace()
                                    .size(10.5)
                                    .color(TEXT_DIM),
                            );
                        });
                    }
                    Some(true) => {
                        if adb.timing_module_pending_reboot {
                            if headset_header_row(
                                ui,
                                WARN_AMBER,
                                "Meta Quest 1 - Reboot headset required",
                                WARN_TEXT,
                                refresh_label,
                                can_refresh,
                            ) {
                                do_refresh = true;
                            }
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Timing module installed - reboot headset to activate before selecting 90/104 Hz.",
                                )
                                .size(11.5)
                                .color(TEXT_MUTED),
                            );
                        } else if adb.timing_module_installed == Some(true) {
                            let is_90_only = adb.panel_max_fps.is_some_and(|f| f > 72 && f < 104);
                            let ready_title = if is_90_only {
                                "Meta Quest 1 - Retimed boot (90 Hz ready)"
                            } else {
                                "Meta Quest 1 - Retimed boot (90 / 104 Hz ready)"
                            };
                            let ready_body = if is_90_only {
                                "Timing module active (90 Hz ready)."
                            } else {
                                "Timing module active (90 / 104 Hz ready)."
                            };
                            if headset_header_row(
                                ui,
                                OK_GREEN,
                                ready_title,
                                TEXT_PRIMARY,
                                refresh_label,
                                can_refresh,
                            ) {
                                do_refresh = true;
                            }
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(ready_body)
                                    .size(11.5)
                                    .color(TEXT_MUTED),
                            );
                        } else if adb.timing_module_installed == Some(false) && st.patch_installed {
                            if headset_header_row(
                                ui,
                                WARN_AMBER,
                                "Meta Quest 1 - Timing module NOT active",
                                WARN_TEXT,
                                refresh_label,
                                can_refresh,
                            ) {
                                do_refresh = true;
                            }
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Timing module NOT active on headset (stock 72 Hz config). Selecting 90/104 Hz will bootloop Meta Horizon Link.",
                                )
                                .size(11.5)
                                .color(TEXT_MUTED),
                            );
                            ui.add_space(6.0);
                            if compact_ghost_button(ui, "Install Timing Module", can_refresh).clicked() {
                                do_install_module = true;
                            }
                        } else {
                            let (dot, title, title_col, mod_txt) = match adb.timing_module_installed {
                                Some(false) => (
                                    WARN_AMBER,
                                    "Meta Quest 1 - Retimed boot (module missing)",
                                    WARN_TEXT,
                                    "Timing module not active yet (will be installed when you click Install Patch).",
                                ),
                                _ => (
                                    OK_GREEN,
                                    "Meta Quest 1 - Retimed boot (90 / 104 Hz ready)",
                                    TEXT_PRIMARY,
                                    "Timing module status unknown (enable adb root or grant shell root in Magisk to verify).",
                                ),
                            };
                            if headset_header_row(
                                ui,
                                dot,
                                title,
                                title_col,
                                refresh_label,
                                can_refresh,
                            ) {
                                do_refresh = true;
                            }
                            ui.add_space(4.0);
                            ui.label(RichText::new(mod_txt).size(11.5).color(TEXT_MUTED));
                        }
                    }
                    None => {
                        if headset_header_row(
                            ui,
                            TEXT_DIM,
                            "Meta Quest 1 - Connected over ADB",
                            TEXT_PRIMARY,
                            refresh_label,
                            can_refresh,
                        ) {
                            do_refresh = true;
                        }
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Boot timing unknown; make sure a 90/104 Hz retimed boot image is installed.",
                            )
                            .size(11.5)
                            .color(TEXT_MUTED),
                        );
                    }
                }
            } else if code == "seacliff" {
                let panel_max = adb.panel_max_fps.unwrap_or(90);
                if adb.oc_module.is_none() && panel_max <= 90 {
                    if headset_header_row(
                        ui,
                        WARN_AMBER,
                        &format!("Meta Quest Pro - Stock {panel_max} Hz detected"),
                        WARN_TEXT,
                        refresh_label,
                        can_refresh,
                    ) {
                        do_refresh = true;
                    }
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Install CreoleVR/quest-pro-display-overclock (qp_refresh120 or qp_refresh165) in Magisk first:",
                        )
                        .size(11.5)
                        .color(TEXT_MUTED),
                    );
                    ui.add_space(6.0);
                    if compact_ghost_button(ui, "Open Quest Pro Overclock Repo", true).clicked() {
                        open_url_in_browser(QPRO_OC_URL);
                    }
                } else {
                    let oc = adb.oc_module.as_deref().unwrap_or("overclock");
                    if adb.timing_module_pending_reboot {
                        if headset_header_row(
                            ui,
                            WARN_AMBER,
                            &format!("Meta Quest Pro - {oc} ({panel_max} Hz) - Reboot required"),
                            WARN_TEXT,
                            refresh_label,
                            can_refresh,
                        ) {
                            do_refresh = true;
                        }
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Timing module installed - reboot headset to activate before selecting >90 Hz.",
                            )
                            .size(11.5)
                            .color(TEXT_MUTED),
                        );
                    } else if adb.timing_module_installed == Some(false) && st.patch_installed {
                        if headset_header_row(
                            ui,
                            WARN_AMBER,
                            &format!("Meta Quest Pro - {oc} ({panel_max} Hz) - Module missing"),
                            WARN_TEXT,
                            refresh_label,
                            can_refresh,
                        ) {
                            do_refresh = true;
                        }
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Timing module NOT active on headset. Selecting >90 Hz will bootloop Meta Horizon Link.",
                            )
                            .size(11.5)
                            .color(TEXT_MUTED),
                        );
                        ui.add_space(6.0);
                        if compact_ghost_button(ui, "Install Timing Module", can_refresh).clicked() {
                            do_install_module = true;
                        }
                    } else {
                        let (dot, title_col, mod_txt) = match adb.timing_module_installed {
                            Some(true) => (OK_GREEN, TEXT_PRIMARY, "Timing module active."),
                            Some(false) => (
                                WARN_AMBER,
                                WARN_TEXT,
                                "Timing module will be generated and installed when you click Install Patch.",
                            ),
                            None => (
                                OK_GREEN,
                                TEXT_PRIMARY,
                                "Timing module status unknown (enable adb root or grant shell root in Magisk to verify).",
                            ),
                        };
                        if headset_header_row(
                            ui,
                            dot,
                            &format!("Meta Quest Pro - {oc} ({panel_max} Hz)"),
                            title_col,
                            refresh_label,
                            can_refresh,
                        ) {
                            do_refresh = true;
                        }
                        ui.add_space(4.0);
                        ui.label(RichText::new(mod_txt).size(11.5).color(TEXT_MUTED));
                    }
                }
            }
        });
        if do_refresh {
            self.spawn_refresh_status(ctx);
        } else if do_install_module {
            self.spawn_action(
                ctx,
                "Install Timing Module",
                "Installing timing module...",
                false,
                |_, adb| install_headset_timing_module(adb),
            );
        }
    }

    fn render_result_banner(&mut self, ui: &mut egui::Ui) {
        let mut dismiss = false;
        let Some(ref res) = self.result else {
            return;
        };
        ui.add_space(12.0);
        let has_warning = res.ok
            && res
                .logs
                .iter()
                .any(|l| l.starts_with("IMPORTANT:") || l.starts_with("ACTION REQUIRED"));
        let border = if !res.ok {
            ERR_RED
        } else if has_warning {
            WARN_AMBER
        } else {
            OK_GREEN
        };
        card_frame(border).show(ui, |ui| {
            ui.horizontal(|ui| {
                paint_status_dot(ui, border);
                ui.label(
                    RichText::new(&res.title)
                        .size(12.0)
                        .strong()
                        .color(if !res.ok {
                            ERR_TEXT
                        } else if has_warning {
                            WARN_TEXT
                        } else {
                            TEXT_PRIMARY
                        }),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if compact_ghost_button(ui, "x", true).on_hover_text("Dismiss").clicked() {
                        dismiss = true;
                    }
                });
            });
            if !res.logs.is_empty() {
                ui.add_space(4.0);
                for item in &res.logs {
                    let is_highlight = item.starts_with("IMPORTANT:")
                        || item.starts_with("ACTION REQUIRED")
                        || item.starts_with("Troubleshooting");
                    let is_numbered = item
                        .as_bytes()
                        .first()
                        .is_some_and(|b| b.is_ascii_digit())
                        && item.get(1..3) == Some(". ");
                    let text = if is_highlight || is_numbered {
                        item.clone()
                    } else {
                        format!("- {item}")
                    };
                    let rich = if is_highlight {
                        RichText::new(text).size(11.0).strong().color(WARN_TEXT)
                    } else {
                        RichText::new(text).size(11.0).color(TEXT_MUTED)
                    };
                    ui.label(rich);
                }
            }
        });
        if dismiss {
            self.result = None;
        }
    }

    fn render_diagnostics_panel(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        if !self.show_diagnostics {
            return;
        }
        ui.add_space(12.0);
        card_frame(BORDER).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("DIAGNOSTICS & LOG")
                        .size(10.5)
                        .strong()
                        .color(TEXT_DIM),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let export_label = if self.busy == BusyKind::ExportingLog {
                        "Saving..."
                    } else {
                        "Save Support Log"
                    };
                    if compact_ghost_button(ui, export_label, !self.is_busy()).clicked() {
                        self.spawn_export_log(ctx);
                    }
                    ui.add_space(6.0);
                    let analyze_label = if self.busy == BusyKind::Diagnosing {
                        "Analyzing..."
                    } else {
                        "Analyze OVRService Log"
                    };
                    if compact_ghost_button(ui, analyze_label, !self.is_busy()).clicked() {
                        self.spawn_diagnose(ctx);
                    }
                });
            });

            if let Some(ref d) = self.diag {
                ui.add_space(6.0);
                let summary = if !d.found {
                    d.error.as_deref().unwrap_or("No log found.").to_string()
                } else {
                    d.findings.join(" ")
                };
                let col = if summary.contains("BOTTLENECK")
                    || summary.contains("MISMATCH")
                    || summary.contains("CRASH DETECTED")
                {
                    WARN_TEXT
                } else if summary.starts_with("OK:") {
                    OK_TEXT
                } else {
                    TEXT_MUTED
                };
                ui.label(RichText::new(summary).size(11.0).color(col));
            }

            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Link bootlooping or won't launch? Click 'Link won't launch? Repair' (bottom-right). Usually the Magisk timing module (q1_link_104hz / qpro_link_oc) is missing, disabled, or pending a headset reboot. Use 'Save Support Log' to share logs.",
                )
                .size(10.5)
                .color(TEXT_DIM),
            );
            ui.add_space(6.0);
            egui::Frame::new()
                .fill(CONSOLE_BG)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .corner_radius(CornerRadius::same(5))
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(130.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut self.tech_log)
                                    .font(FontId::monospace(11.0))
                                    .text_color(Color32::from_rgb(0xc9, 0xd1, 0xd9))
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
            if footer_toggle_button(ui, "Diagnostics & Log", self.show_diagnostics, TEXT_DIM, TEXT_MUTED).clicked() {
                self.show_diagnostics = !self.show_diagnostics;
                let (cur_w, cur_h) = ctx.input(|i| {
                    i.viewport()
                        .inner_rect
                        .map(|r| (r.width(), r.height()))
                        .unwrap_or((BASE_WIN_W, BASE_WIN_H))
                });
                let new_h = if self.show_diagnostics {
                    cur_h + DIAG_EXTRA_H
                } else {
                    (cur_h - DIAG_EXTRA_H).max(BASE_WIN_H)
                };
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(cur_w, new_h)));
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let repair = footer_link_button(
                    ui,
                    "Link won't launch? Repair",
                    !self.is_busy(),
                    LINK_REPAIR,
                    LINK_REPAIR_HOVER,
                )
                .on_hover_text(
                    "Deletes RefreshRate from the registry, closes hung Meta Horizon Link processes, and restarts OVRService.",
                );
                if repair.clicked() {
                    self.spawn_action(
                        ctx,
                        "Meta Horizon Link Repair",
                        "Repairing Meta Horizon Link...",
                        false,
                        |_, _| fix_link_wont_launch(true),
                    );
                }
            });
        });
    }
}

impl eframe::App for UnLinkedApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events();

        egui::TopBottomPanel::bottom("unlinked_footer")
            .show_separator_line(true)
            .frame(
                egui::Frame::new()
                    .fill(FOOTER_BG)
                    .inner_margin(egui::Margin::symmetric(16, 9)),
            )
            .show(ctx, |ui| {
                self.render_footer(ctx, ui);
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_DARK)
                    .inner_margin(egui::Margin::symmetric(24, 18)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.render_hero_brand(ui);
                        ui.add_space(18.0);
                        self.render_primary_action(ctx, ui);
                        ui.add_space(16.0);
                        self.render_headset_strip(ctx, ui);
                        self.render_result_banner(ui);
                        self.render_diagnostics_panel(ctx, ui);
                    });
            });
    }
}

fn headset_header_row(
    ui: &mut egui::Ui,
    dot_color: Color32,
    title: &str,
    title_color: Color32,
    refresh_label: &str,
    can_refresh: bool,
) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        paint_status_dot(ui, dot_color);
        ui.label(
            RichText::new(title)
                .size(12.0)
                .strong()
                .color(title_color),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if compact_ghost_button(ui, refresh_label, can_refresh).clicked() {
                clicked = true;
            }
        });
    });
    clicked
}

fn hero_action_button(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    show_spinner: bool,
    palette: ActionPalette,
) -> egui::Response {
    let desired = Vec2::new(ui.available_width(), 48.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(desired, sense);
    let hovered = enabled && resp.hovered();
    let down = enabled && resp.is_pointer_button_down_on();

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let (fill, border, text_col) = if !enabled {
        (
            palette.disabled_fill,
            palette.disabled_border,
            palette.disabled_text,
        )
    } else if down {
        (palette.active_fill, palette.hover_border, palette.text)
    } else if hovered {
        (palette.hover_fill, palette.hover_border, palette.text)
    } else {
        (palette.fill, palette.border, palette.text)
    };

    ui.painter().rect(
        rect,
        CornerRadius::same(8),
        fill,
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );

    let galley = WidgetText::from(RichText::new(label).size(15.0).strong().color(text_col))
        .into_galley(
            ui,
            Some(TextWrapMode::Truncate),
            (rect.width() - 32.0).max(0.0),
            TextStyle::Button,
        );

    let spinner_size = 14.0;
    let spinner_gap = 8.0;
    let content_w = if show_spinner {
        spinner_size + spinner_gap + galley.size().x
    } else {
        galley.size().x
    };
    let start_x = rect.center().x - content_w * 0.5;
    let text_x = if show_spinner {
        let spinner_rect = Rect::from_center_size(
            Pos2::new(start_x + spinner_size * 0.5, rect.center().y),
            Vec2::splat(spinner_size),
        );
        egui::Spinner::new()
            .size(spinner_size)
            .color(text_col)
            .paint_at(ui, spinner_rect);
        start_x + spinner_size + spinner_gap
    } else {
        start_x
    };

    let text_pos = Pos2::new(text_x, rect.center().y - galley.size().y * 0.5);
    ui.painter().galley(text_pos, galley, text_col);
    resp
}

fn footer_toggle_button(
    ui: &mut egui::Ui,
    text: &str,
    expanded: bool,
    color: Color32,
    hover_color: Color32,
) -> egui::Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(11.5), color);
    let icon_w = 10.0;
    let gap = 5.0;
    let desired = Vec2::new(icon_w + gap + galley.size().x + 4.0, galley.size().y + 2.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let col = if hovered { hover_color } else { color };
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

    let text_pos = Pos2::new(
        rect.left() + icon_w + gap,
        rect.center().y - galley.size().y * 0.5,
    );
    let gw = galley.size().x;
    ui.painter().galley(text_pos, galley, col);
    if hovered {
        let y = rect.bottom() - 1.5;
        ui.painter().line_segment(
            [Pos2::new(text_pos.x, y), Pos2::new(text_pos.x + gw, y)],
            Stroke::new(1.0_f32, col),
        );
    }
    resp
}

fn footer_link_button(
    ui: &mut egui::Ui,
    text: &str,
    enabled: bool,
    color: Color32,
    hover_color: Color32,
) -> egui::Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(11.5), color);
    let desired = galley.size() + Vec2::new(4.0, 2.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(desired, sense);
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let col = if !enabled {
        TEXT_DIM
    } else if hovered {
        hover_color
    } else {
        color
    };
    let text_pos = Pos2::new(rect.left() + 2.0, rect.center().y - galley.size().y * 0.5);
    let gw = galley.size().x;
    ui.painter().galley(text_pos, galley, col);
    if hovered {
        let y = rect.bottom() - 1.5;
        ui.painter()
            .line_segment([Pos2::new(text_pos.x, y), Pos2::new(text_pos.x + gw, y)], Stroke::new(1.0_f32, col));
    }
    resp
}

fn compact_ghost_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    let text_col = if enabled { TEXT_PRIMARY } else { TEXT_DIM };
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(11.5), text_col);
    let desired = Vec2::new(galley.size().x + 16.0, (galley.size().y + 8.0).max(22.0));
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(desired, sense);
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let fill = if hovered { CTRL_HOVER } else { CTRL_BG };
    let border = if hovered {
        BORDER_STRONG
    } else {
        Color32::from_rgb(0x2e, 0x31, 0x39)
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(5),
        fill,
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
    let text_pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, text_col);
    resp
}

fn paint_status_dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.2, color);
}

fn card_frame(border_color: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(PANEL_BG)
        .stroke(Stroke::new(1.0_f32, border_color))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(12, 10))
}

fn apply_flat_dark_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = BG_DARK;
    visuals.panel_fill = BG_DARK;
    visuals.extreme_bg_color = CONSOLE_BG;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.selection.bg_fill = INSTALL_PALETTE.fill;
    visuals.selection.stroke = Stroke::new(1.0_f32, INSTALL_PALETTE.fill);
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
    visuals.widgets.active.bg_fill = INSTALL_PALETTE.active_fill;
    visuals.widgets.active.weak_bg_fill = INSTALL_PALETTE.active_fill;
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    ctx.set_visuals(visuals);
}

pub fn launch_native_gui(asar_path: &Path, adb_path: Option<&str>) -> i32 {
    let mut vp = egui::ViewportBuilder::default()
        .with_inner_size([BASE_WIN_W, BASE_WIN_H])
        .with_min_inner_size([MIN_WIN_W, MIN_WIN_H])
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
    fn install_gate_checks_adb_q1_and_qpro() {
        assert!(!evaluate_install_gate(None).allowed);

        let disconnected = AdbStatus::default();
        assert!(evaluate_install_gate(Some(&disconnected)).allowed);

        let unsupported = AdbStatus {
            connected: true,
            supported: false,
            unsupported_reason: Some("Quest 3 unsupported".to_string()),
            ..Default::default()
        };
        assert!(!evaluate_install_gate(Some(&unsupported)).allowed);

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
