//! The window of the installer.
use super::{look::*, window};
use crate::{config::Config, install, setup, tray};
use egui::*;
use std::{sync::{Arc, Mutex}, thread};

enum Stage { Ask, Work(f32, String), Done, Failed(String) }
struct Setup { t: Skin, update: bool, start: bool, desktop: bool, stage: Arc<Mutex<Stage>> }

pub fn run() {
    let icon = IconData { rgba: tray::icon_rgba(64), width: 64, height: 64 };
    let view = ViewportBuilder::default().with_title("Vanta Setup").with_inner_size([580.0, 400.0]).with_resizable(false).with_maximize_button(false).with_icon(icon);
    window::run(view, |ctx| {
        let update = install::dir().join("vanta.exe").exists();
        let c: Config = crate::config::load("config.json").unwrap_or_default();
        let t = Skin::of(&c);
        set_fonts(ctx, c.font);
        t.apply(ctx);
        Setup { t, update, start: !update || c.autostart, desktop: false, stage: Arc::new(Mutex::new(Stage::Ask)) }
    });
}

impl Setup {
    fn begin(&self, ctx: &Context) {
        let (stage, ctx, start, desktop) = (self.stage.clone(), ctx.clone(), self.start, self.desktop);
        *stage.lock().unwrap() = Stage::Work(0.0, "Unpacking".into());
        thread::spawn(move || {
            let r = setup::install(start, desktop, &|k, s| { *stage.lock().unwrap() = Stage::Work(k, s.into()); ctx.request_repaint(); });
            *stage.lock().unwrap() = match r { Ok(()) => Stage::Done, Err(e) => Stage::Failed(e) };
            ctx.request_repaint();
        });
    }
}

impl window::Pages for Setup {
    fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let working = matches!(*self.stage.lock().unwrap(), Stage::Work(..));
        // Closing now would leave half an installation.
        if working && ctx.input(|i| i.viewport().close_requested()) { ctx.send_viewport_cmd(ViewportCommand::CancelClose); }
        let close = || ctx.send_viewport_cmd(ViewportCommand::Close);
        let (mut begin, t) = (false, &self.t);
        CentralPanel::default().frame(Frame::new().fill(t.bg).inner_margin(36)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            ui.label(RichText::new("Vanta").font(hero(44.0)).color(t.text));
            match &*self.stage.lock().unwrap() {
                Stage::Ask => {
                    ui.label(if self.update { "Update Vanta on this PC. Your settings, reports and replays stay." } else { "Gaming mode, game library, overlay and replays in one light app." });
                    ui.add_space(10.0);
                    toggle(ui, t, &mut self.start, "Start Vanta with Windows", "Waits quietly in the tray and notices your games.");
                    toggle(ui, t, &mut self.desktop, "Add a desktop shortcut", "");
                    ui.add_space(6.0);
                    t.dim(ui, format!("Goes to {} and needs about 160 MB. No administrator rights needed.", install::dir().display()));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| { begin = t.primary(ui, if self.update { "Update" } else { "Install" }).clicked(); if ui.button("Cancel").clicked() { close(); } });
                }
                Stage::Work(k, s) => {
                    ui.label(s);
                    ui.add_space(10.0);
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
                    ui.painter().rect_filled(r, 4, t.line);
                    ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(r.width() * k, r.height())), 4, t.accent);
                }
                Stage::Done => {
                    ui.label(if self.update { "Vanta is up to date and waits in the tray." } else { "Vanta is installed and waits in the tray. You also find it in the Start menu." });
                    ui.add_space(10.0);
                    ui.horizontal(|ui| { if t.primary(ui, "Open Vanta").clicked() { let _ = setup::open_vanta(None); close(); } if ui.button("Close").clicked() { close(); } });
                }
                Stage::Failed(e) => {
                    ui.label("Vanta could not be installed.");
                    t.dim(ui, e.as_str());
                    ui.add_space(10.0);
                    ui.horizontal(|ui| { begin = t.primary(ui, "Try again").clicked(); if ui.button("Close").clicked() { close(); } });
                }
            }
        });
        if begin { self.begin(&ctx); }
    }
}
