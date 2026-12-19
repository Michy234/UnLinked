use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, RichText, Sense, Stroke, TextureHandle,
    Vec2,
};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;

use crate::adb::AdbStatus;
use crate::config::{APP_TITLE, APP_VERSION, ICON_PNG, Q1_DISCORD_CHANNEL, Q1_DISCORD_URL, QPRO_OC_URL};
use crate::diagnostics::{diagnose_latest_log, DiagnoseReport};
use crate::ops::{fix_link_wont_launch, get_full_status, install_patch, remove_patch, FullStatus};
use crate::win32::open_url_in_browser;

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
const ERR_TEXT: Color32 = Color32::from_rgb(0xf8, 0x71, 0x71);
const CONSOLE_BG: Color32 = Color32::from_rgb(0x0d, 0x0e, 0x10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallGate {
    pub allowed: bool,
    pub reason: String,
}

pub fn evaluate_install_gate(adb: Option<&AdbStatus>) -> InstallGate {
    let Some(adb) = adb else {
        return InstallGate {
            allowed: false,
            reason: "Checking ADB headset status...".to_string(),
        };
    };
    if !adb.connected {
        return InstallGate {
            allowed: false,
            reason: "Connect a Meta Quest 1 or Meta Quest Pro over ADB first.".to_string(),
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

enum BgEvent {
    StatusReady(FullStatus),
    ActionFinished {
        title: String,
        ok: bool,
        logs: Vec<String>,
        status: FullStatus,
    },
    DiagnoseReady(DiagnoseReport),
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
    busy: bool,
    status: Option<FullStatus>,
    diag: Option<DiagnoseReport>,
    icon_tex: Option<TextureHandle>,
    result: Option<ResultBanner>,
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
            result: None,
            tech_log: "Ready.".to_string(),
        };
        app.spawn_refresh_status(&cc.egui_ctx);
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

    fn spawn_refresh_status(&mut self, ctx: &egui::Context) {
        self.busy = true;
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
                let (patch_color, patch_text) = match &self.status {
                    None => (TEXT_MUTED, "Patch: ..."),
                    Some(st) if st.patch_installed => (OK_GREEN, "Patch: Installed"),
                    Some(_) => (WARN_AMBER, "Patch: Not installed"),
                };
                status_pill(ui, patch_color, patch_text);
                ui.add_space(12.0);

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
            });
        });

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(10.0);
    }

    fn render_headset_card(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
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
                        .add_enabled(!self.busy, egui::Button::new("Refresh"))
                        .clicked()
                    {
                        self.spawn_refresh_status(ctx);
                    }
                });
            });
            ui.add_space(6.0);

            let Some(ref st) = self.status else {
                ui.label(RichText::new("Checking connected headset over ADB...").color(TEXT_MUTED));
                return;
            };
            let adb = &st.adb;

            if !adb.connected {
                let msg = adb
                    .error
                    .as_deref()
                    .unwrap_or("No headset connected over ADB.");
                ui.label(RichText::new(msg).color(WARN_TEXT).size(13.0));
                ui.label(
                    RichText::new(
                        "Connect your Meta Quest 1 or Meta Quest Pro over USB with USB Debugging enabled.",
                    )
                    .color(TEXT_MUTED)
                    .size(12.0),
                );
                return;
            }

            if !adb.supported {
                let msg = adb.unsupported_reason.as_deref().unwrap_or(
                    "Unsupported headset connected. Only Meta Quest 1 and Meta Quest Pro are supported.",
                );
                ui.label(RichText::new(msg).color(ERR_TEXT).size(13.0));
                return;
            }

            let name = adb.device_name.as_deref().unwrap_or("Quest");
            let code = adb.device_code.as_deref().unwrap_or("");
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 3.5, OK_GREEN);
                ui.label(
                    RichText::new(format!("{name} ({code})"))
                        .strong()
                        .size(13.5)
                        .color(TEXT_PRIMARY),
                );
            });
            ui.add_space(4.0);

            if code == "monterey" {
                match adb.retimed_boot_detected {
                    Some(false) => {
                        ui.add_space(4.0);
                        banner_frame(WARN_AMBER).show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "Stock Quest 1 boot image detected (display max: {} Hz).",
                                        adb.panel_max_fps.unwrap_or(72)
                                    ))
                                    .strong()
                                    .color(WARN_TEXT)
                                    .size(12.5),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "Install the 90 Hz / 104 Hz retimed boot patch first from the Discord server in {Q1_DISCORD_CHANNEL}:"
                                    ))
                                    .color(TEXT_PRIMARY)
                                    .size(12.0),
                                );
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    if ui
                                        .button(format!("Open Discord ({Q1_DISCORD_CHANNEL})"))
                                        .clicked()
                                    {
                                        open_url_in_browser(Q1_DISCORD_URL);
                                    }
                                    ui.label(
                                        RichText::new(Q1_DISCORD_URL)
                                            .monospace()
                                            .size(11.5)
                                            .color(TEXT_MUTED),
                                    );
                                });
                            });
                        });
                    }
                    Some(true) => {
                        let mod_txt = match adb.timing_module_installed {
                            Some(true) => "timing module installed",
                            Some(false) => "timing module will be installed automatically",
                            None => "timing module status unknown (root needed)",
                        };
                        ui.label(
                            RichText::new(format!(
                                "Retimed boot image detected (panel max {} Hz) - {mod_txt}.",
                                adb.panel_max_fps.unwrap_or(104)
                            ))
                            .color(TEXT_MUTED)
                            .size(12.0),
                        );
                    }
                    None => {
                        ui.label(
                            RichText::new("Boot timing state unknown. Make sure a 90/104 Hz retimed boot image is installed.")
                                .color(TEXT_MUTED)
                                .size(12.0),
                        );
                    }
                }
            } else if code == "seacliff" {
                let panel_max = adb.panel_max_fps.unwrap_or(90);
                if adb.oc_module.is_none() && panel_max <= 90 {
                    ui.add_space(4.0);
                    banner_frame(WARN_AMBER).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Stock Quest Pro detected ({panel_max} Hz max)."
                                ))
                                .strong()
                                .color(WARN_TEXT)
                                .size(12.5),
                            );
                            ui.label(
                                RichText::new(
                                    "Install CreoleVR/quest-pro-display-overclock (qp_refresh120 or qp_refresh165) in Magisk first.",
                                )
                                .color(TEXT_PRIMARY)
                                .size(12.0),
                            );
                            ui.add_space(4.0);
                            if ui.button("Open Quest Pro Overclock Repo").clicked() {
                                open_url_in_browser(QPRO_OC_URL);
                            }
                        });
                    });
                } else {
                    let oc = adb.oc_module.as_deref().unwrap_or("overclock");
                    let mod_txt = match adb.timing_module_installed {
                        Some(true) => "timing module installed",
                        Some(false) => "timing module will be generated and installed automatically",
                        None => "timing module status unknown (root needed)",
                    };
                    ui.label(
                        RichText::new(format!(
                            "Overclock detected ({oc}, max {panel_max} Hz) - {mod_txt}."
                        ))
                        .color(TEXT_MUTED)
                        .size(12.0),
                    );
                }
            }
        });
    }

    fn render_actions(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let gate = evaluate_install_gate(self.status.as_ref().map(|s| &s.adb));

        ui.columns(2, |cols| {
            let install_btn = egui::Button::new(
                RichText::new("Install Patch")
                    .size(14.0)
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(ACCENT)
            .min_size(Vec2::new(cols[0].available_width(), 40.0));

            let resp = cols[0].add_enabled(!self.busy && gate.allowed, install_btn);
            let resp = if !gate.allowed {
                resp.on_disabled_hover_text(&gate.reason)
            } else {
                resp
            };
            if resp.clicked() {
                self.spawn_action(ctx, "Install Patch", |asar, adb| {
                    install_patch(asar, adb, false, true)
                });
            }

            let remove_btn = egui::Button::new(
                RichText::new("Remove Patch")
                    .size(14.0)
                    .strong()
                    .color(TEXT_PRIMARY),
            )
            .fill(CTRL_BG)
            .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
            .min_size(Vec2::new(cols[1].available_width(), 40.0));

            if cols[1].add_enabled(!self.busy, remove_btn).clicked() {
                self.spawn_action(ctx, "Remove Patch", |asar, adb| {
                    remove_patch(asar, adb, true)
                });
            }
        });

        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "After installing, select your refresh rate directly inside Meta Horizon Link -> Devices -> Graphics Preferences.",
            )
            .size(12.0)
            .color(TEXT_MUTED),
        );

        ui.add_space(10.0);
        let fix_btn = egui::Button::new(
            RichText::new("Fix: Meta Horizon Link won't launch").color(WARN_TEXT),
        )
        .fill(CTRL_BG)
        .stroke(Stroke::new(1.0_f32, WARN_AMBER))
        .min_size(Vec2::new(ui.available_width(), 32.0));

        if ui
            .add_enabled(!self.busy, fix_btn)
            .on_hover_text(
                "Deletes RefreshRate from the registry, closes hung Meta Horizon Link processes, and restarts OVRService",
            )
            .clicked()
        {
            self.spawn_action(ctx, "Meta Horizon Link launch fix", |_, _| {
                fix_link_wont_launch(true)
            });
        }
    }

    fn render_result(&self, ui: &mut egui::Ui) {
        let Some(ref res) = self.result else {
            return;
        };
        ui.add_space(10.0);
        let border = if res.ok { OK_GREEN } else { ERR_RED };
        banner_frame(border).show(ui, |ui| {
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(&res.title)
                        .strong()
                        .color(if res.ok { TEXT_PRIMARY } else { ERR_TEXT }),
                );
                for item in &res.logs {
                    ui.label(RichText::new(format!("  - {item}")).size(12.0).color(TEXT_MUTED));
                }
            });
        });
    }

    fn render_diagnostics_drawer(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        card_frame().show(ui, |ui| {
            egui::CollapsingHeader::new(
                RichText::new("Diagnostics & Log")
                    .strong()
                    .size(12.0)
                    .color(TEXT_MUTED),
            )
            .default_open(false)
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!self.busy, egui::Button::new("Analyze OVRService Log"))
                        .clicked()
                    {
                        self.spawn_diagnose(ctx);
                    }
                    if let Some(ref d) = self.diag {
                        let summary = if !d.found {
                            d.error.as_deref().unwrap_or("No log found.").to_string()
                        } else {
                            d.findings.join(" ")
                        };
                        let col = if summary.contains("BOTTLENECK") || summary.contains("MISMATCH") {
                            WARN_TEXT
                        } else if summary.starts_with("OK:") {
                            Color32::from_rgb(0x56, 0xd3, 0x64)
                        } else {
                            TEXT_MUTED
                        };
                        ui.label(RichText::new(summary).size(11.5).color(col));
                    }
                });
                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(CONSOLE_BG)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(140.0)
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
                    self.render_headset_card(ctx, ui);
                    ui.add_space(12.0);
                    self.render_actions(ctx, ui);
                    self.render_result(ui);
                    self.render_diagnostics_drawer(ctx, ui);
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
        .inner_margin(egui::Margin::symmetric(12, 10))
}

fn status_pill(ui: &mut egui::Ui, dot_color: Color32, text: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 3.5, dot_color);
        ui.label(RichText::new(text).size(12.0).color(TEXT_MUTED));
    });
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
        .with_inner_size([660.0, 490.0])
        .with_min_inner_size([580.0, 440.0])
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
        assert!(!evaluate_install_gate(Some(&disconnected)).allowed);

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
