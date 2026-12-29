//! The lower part of a game's page: FPS over time, saved graphics setups and copies of its saves.
use super::{App, Data, look::*, storage::size_text};
use crate::{config::{AntiCheat, Config}, core::Cmd, history::{date_text, day_text}, hitch, known::{self, Setup}, library::Game, saves::{self, Copy}, sensors, trend::{self, Point}, tune, win};
use egui::*;
use std::{path::PathBuf, sync::{Arc, Mutex}, thread, time::{Duration, Instant}};

/// What is read from the disk for one game, away from the drawing.
#[derive(Clone, Default)]
struct Found { setups: Vec<Setup>, /// What the file says now. None: Vanta does not know the file.
    now: Option<Vec<(String, String)>>, used: Option<String>, warn: Option<String>, /// Vanta may not write to the file, or the game has protection.
    stop: bool, protected: bool, saves: Option<PathBuf>, copies: Vec<Copy>, points: Vec<Point> }
#[derive(Default)]
pub struct Shown { id: String, at: Option<Instant>, busy: Arc<Mutex<bool>>, found: Arc<Mutex<Option<Found>>>, name: String, dir: Option<String>, ask: Option<String> }

fn look(g: &Game, cfg: &Config, protected: bool) -> Found {
    let exe = known::get(&g.id).map(|k| k.exe).filter(|e| !e.is_empty()).unwrap_or(g.exe.clone());
    let p = if cfg.anti_cheat == AntiCheat::On { None } else { tune::profile(&exe, sensors::card().0.contains("RTX")).filter(|p| p.safe || !protected) };
    let setups = known::setups(&g.id);
    let check = p.as_ref().map(|p| known::state(&g.id, p)).unwrap_or_default();
    Found {
        used: p.as_ref().and_then(|p| setups.iter().find(|s| s.changes(p).is_empty()).map(|s| s.name.clone())),
        warn: check.text(), stop: check.stop, protected, now: p.map(|p| p.reading()), setups,
        saves: saves::find(g, &exe, cfg), copies: saves::list(&g.id), points: trend::of(&trend::all(), g),
    }
}
/// "2026-12-29 14-05-31" as "Today, 14:05".
fn when(stamp: &str) -> String {
    let s: String = stamp.chars().take(19).enumerate().map(|(i, c)| if i > 10 && c == '-' { ':' } else { c }).collect();
    crate::history::local(&s).map_or(s, |t| format!("{}, {}", day_text(t), crate::history::clock_text(t)))
}

impl Shown {
    /// Reads again every few seconds while the page is open.
    fn refresh(&mut self, ctx: &Context, g: &Game, cfg: &Config) -> Option<Found> {
        if self.id != g.id { *self = Self { id: g.id.clone(), ..Default::default() }; }
        if self.at.is_none_or(|a| a.elapsed() > Duration::from_secs(4)) && !*self.busy.lock().unwrap() {
            self.at = Some(Instant::now());
            *self.busy.lock().unwrap() = true;
            let (busy, found, g, cfg, ctx) = (self.busy.clone(), self.found.clone(), g.clone(), cfg.clone(), ctx.clone());
            thread::spawn(move || {
                // Looking for protection reads whole folders, so once per visit is enough.
                let before = found.lock().unwrap().as_ref().map(|f| f.protected);
                let protected = before.unwrap_or_else(|| tune::protected(&g));
                *found.lock().unwrap() = Some(look(&g, &cfg, protected));
                *busy.lock().unwrap() = false;
                ctx.request_repaint();
            });
        }
        self.found.lock().unwrap().clone()
    }
    fn again(&mut self) { self.at = Some(Instant::now() - Duration::from_millis(3200)); }
}

impl App {
    pub fn more_about(&mut self, ui: &mut Ui, t: &Skin, d: &Data, g: &Game) {
        let mut s = std::mem::take(&mut self.shown);
        if let Some(f) = s.refresh(ui.ctx(), g, &self.cfg) {
            self.speed(ui, t, d, g, &f.points);
            self.setups(ui, t, d, g, &f, &mut s);
            self.copies(ui, t, d, g, &f, &mut s);
        }
        self.shown = s;
    }

    /// FPS of each session, with a line where the driver, the game or its settings changed.
    fn speed(&mut self, ui: &mut Ui, t: &Skin, d: &Data, g: &Game, p: &[Point]) {
        let last = d.reports.iter().find(|r| !r.benchmark && r.game == g.name);
        if p.is_empty() && last.is_none() { return; }
        t.section(ui, "FPS history", "Every session of a minute or more.", |ui| {
            if p.len() < 2 { t.dim(ui, "The graph starts after two sessions."); } else {
                let p = &p[p.len().saturating_sub(40)..];
                if let Some((s, k)) = trend::verdict(p) { ui.label(RichText::new(s).font(bold(17.0)).color(if k < -0.07 { WARM } else { t.text })); }
                graph(ui, t, p);
            }
            if let Some(r) = last { stutters(ui, t, &r.drops, r.secs, "Last session: "); }
        });
    }

    fn setups(&mut self, ui: &mut Ui, t: &Skin, d: &Data, g: &Game, f: &Found, s: &mut Shown) {
        let Some(now) = &f.now else { return };
        let playing = d.live.game.as_ref() == Some(&g.name);
        t.section(ui, "Graphics setups", "Save the settings you like and switch between them.", |ui| {
            if let Some(w) = &f.warn { ui.label(RichText::new(w).color(WARM)); }
            for x in &f.setups {
                ui.horizontal(|ui| {
                    let used = f.used.as_ref() == Some(&x.name);
                    cell(ui, 190.0, RichText::new(&x.name).font(bold(17.0)).color(if used { t.accent } else { t.text }));
                    cell(ui, 80.0, RichText::new(x.shot.map_or(String::new(), |s| format!("{:.0} FPS", s.fps))).color(t.dim));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if s.ask.as_ref() == Some(&x.name) {
                            if ui.button("Keep").clicked() { s.ask = None; }
                            if ui.button(RichText::new("Delete").color(HOT)).clicked() { self.cmd(Cmd::SetupDelete { id: g.id.clone(), name: x.name.clone() }); s.ask = None; s.again(); }
                        } else if cross(ui, t, &format!("Delete {}", x.name)).clicked() { s.ask = Some(x.name.clone()); }
                        if used { ui.label(RichText::new("In use").color(t.accent)); }
                        else if ui.add_enabled(!f.stop, Button::new(if playing { "Use and restart" } else { "Use" })).on_hover_text(if playing { "Save in your game first. Vanta closes it, sets this and starts it again." } else { "For the next start of the game" }).clicked() { self.cmd(Cmd::SetupUse { id: g.id.clone(), name: x.name.clone() }); s.again(); }
                        ui.add(Label::new(RichText::new(x.text(4)).color(t.dim).size(13.5)).truncate());
                    });
                });
            }
            ui.horizontal(|ui| {
                let e = field(ui, TextEdit::singleline(&mut s.name).hint_text(if f.setups.is_empty() { "Best picture" } else { "Highest FPS" }).char_limit(40).desired_width(190.0));
                let ok = !s.name.trim().is_empty() && !f.stop;
                let enter = e.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if ui.add_enabled(ok, Button::new("Save current settings")).clicked() || enter && ok { self.cmd(Cmd::SetupSave { id: g.id.clone(), name: std::mem::take(&mut s.name) }); s.again(); }
            });
            t.dim(ui, format!("Now: {}. Changes in the game's menu count once the game has saved them.", tune::read_text(now, 5)));
        });
    }

    fn copies(&mut self, ui: &mut Ui, t: &Skin, d: &Data, g: &Game, f: &Found, s: &mut Shown) {
        let help = if self.cfg.save_backup { format!("Copied when the game closes. The last {} are kept.", self.cfg.save_copies) } else { "Automatic copies are off in Settings.".into() };
        let playing = d.live.game.as_ref() == Some(&g.name);
        t.section(ui, "Save backups", &help, |ui| {
            if f.saves.is_none() { t.dim(ui, "The save folder of this game was not found. Paste it here to back it up. Games that save online have none."); }
            for (i, c) in f.copies.iter().enumerate() {
                ui.horizontal(|ui| {
                    cell(ui, 190.0, RichText::new(when(&c.stamp)).font(bold(17.0)));
                    cell(ui, 80.0, RichText::new(if c.bytes < 1 << 20 { format!("{} KB", c.bytes.div_ceil(1024)) } else { size_text(c.bytes) }).color(t.dim));
                    if c.safety { cell(ui, 230.0, RichText::new("From before you put one back").color(t.dim)); } else if i == 0 { cell(ui, 230.0, RichText::new("Newest").color(t.dim)); }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if s.ask.as_ref() == Some(&c.stamp) {
                            if ui.button("Cancel").clicked() { s.ask = None; }
                            if ui.button(RichText::new("Yes, put back").color(WARM)).clicked() { self.cmd(Cmd::SavesBack { id: g.id.clone(), stamp: c.stamp.clone() }); s.ask = None; s.again(); }
                            t.dim(ui, "Your saves of now are copied first.");
                        } else if ui.add_enabled(!playing && f.saves.is_some(), Button::new("Put back")).on_disabled_hover_text(if playing { "Close the game first" } else { "Choose the save folder first" }).clicked() { s.ask = Some(c.stamp.clone()); }
                    });
                });
            }
            ui.horizontal(|ui| {
                if f.saves.is_some() && ui.button("Copy now").clicked() { self.cmd(Cmd::SavesCopy { id: g.id.clone() }); s.again(); }
                if !f.copies.is_empty() && ui.button("Open copies").clicked() { let p = saves::folder(&g.id); thread::spawn(move || win::shell_open(&p.to_string_lossy(), "", false)); }
                if f.saves.is_some() && s.dir.is_none() && ui.button("Change folder").clicked() { s.dir = Some(f.saves.as_ref().unwrap().to_string_lossy().into()); }
            });
            if f.saves.is_none() && s.dir.is_none() { s.dir = Some(String::new()); }
            let mut close = false;
            if let Some(dir) = &mut s.dir { ui.horizontal(|ui| {
                field(ui, TextEdit::singleline(dir).hint_text("Folder with the saves").desired_width(430.0));
                if ui.button("Use this folder").clicked() {
                    let v = dir.trim().trim_matches('"').to_string();
                    if v.is_empty() || PathBuf::from(&v).is_dir() { if v.is_empty() { self.cfg.save_dirs.remove(&g.id); } else { self.cfg.save_dirs.insert(g.id.clone(), v); } self.changed(true); close = true; } else { self.say("This folder does not exist."); }
                }
                if f.saves.is_some() && ui.button("Cancel").clicked() { close = true; }
            }); }
            if close { s.dir = None; s.again(); }
            if let Some(p) = f.saves.as_ref().filter(|_| s.dir.is_none()) { t.dim(ui, format!("Saves are in {}", p.display())); }
        });
    }
}

/// How often it stuttered and why, for a report or a game's page.
pub fn stutters(ui: &mut Ui, t: &Skin, d: &[hitch::Drop], secs: f32, lead: &str) {
    if d.is_empty() { t.dim(ui, format!("{lead}no stutters noted.")); return; }
    let every = secs / 60.0 / d.len() as f32;
    ui.label(format!("{lead}{} {}{}.", d.len(), if d.len() == 1 { "stutter" } else { "stutters" }, if d.len() > 1 && every >= 1.0 { format!(", about one every {every:.0} min") } else { String::new() }));
    for (why, n) in hitch::summary(d).into_iter().take(4) {
        ui.horizontal(|ui| {
            cell(ui, 40.0, RichText::new(format!("{n}x")).font(num(16.0)).color(t.accent));
            cell(ui, 330.0, RichText::new(why.text()).font(bold(16.0)));
            ui.add(Label::new(RichText::new(why.tip()).color(t.dim).size(13.5)).truncate());
        });
    }
}

/// Small cross for a row, quiet until the pointer is on it.
fn cross(ui: &mut Ui, t: &Skin, label: &str) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let col = if resp.hovered() || resp.has_focus() { HOT } else { t.dim.gamma_multiply(0.7) };
    for k in [1.0, -1.0] { ui.painter().line_segment([r.center() + vec2(-5.0, -5.0 * k), r.center() + vec2(5.0, 5.0 * k)], Stroke::new(1.8, col)); }
    resp.on_hover_text(label)
}

fn graph(ui: &mut Ui, t: &Skin, p: &[Point]) {
    let top = p.iter().map(|p| p.fps).fold(30.0, f32::max) * 1.15;
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 170.0), Sense::hover());
    let q = ui.painter_at(r);
    let area = Rect::from_min_max(r.min + vec2(38.0, 22.0), r.max - vec2(14.0, 24.0));
    for i in 0..=2 {
        let y = area.bottom() - area.height() * i as f32 / 2.0;
        q.hline(area.x_range(), y, Stroke::new(1.0, t.line.gamma_multiply(0.6)));
        q.text(pos2(area.left() - 8.0, y), Align2::RIGHT_CENTER, format!("{:.0}", top * i as f32 / 2.0), FontId::proportional(11.5), t.dim);
    }
    let at = |i: usize, v: f32| pos2(area.left() + area.width() * i as f32 / (p.len() - 1) as f32, area.bottom() - area.height() * (v / top).min(1.0));
    let mut free = area.left();
    for i in 1..p.len() {
        let c = trend::changed(&p[i - 1], &p[i]);
        if c.is_empty() { continue; }
        // On a whole pixel, so that every line has the same strength.
        let x = ((at(i - 1, 0.0).x + at(i, 0.0).x) / 2.0).round() + 0.5;
        q.vline(x, area.y_range(), Stroke::new(1.0, WARM.gamma_multiply(0.7)));
        // Words only where they do not run into each other.
        let s = c.join(", ");
        let g = q.layout_no_wrap(s[..1].to_uppercase() + &s[1..], FontId::proportional(11.5), WARM);
        let from = (x - g.size().x / 2.0).clamp(area.left(), (r.right() - g.size().x).max(area.left()));
        if from >= free { free = from + g.size().x + 10.0; q.galley(pos2(from, r.top() + 3.0), g, WARM); }
    }
    for (col, f) in [(t.dim.gamma_multiply(0.75), (|p: &Point| p.low1) as fn(&Point) -> f32), (t.accent, |p: &Point| p.fps)] {
        q.line((0..p.len()).map(|i| at(i, f(&p[i]))).collect(), epaint::PathStroke::new(1.8, col));
        for i in 0..p.len() { q.circle_filled(at(i, f(&p[i])), if p.len() > 25 { 2.0 } else { 3.0 }, col); }
    }
    for (i, a) in [(0, Align2::LEFT_CENTER), (p.len() - 1, Align2::RIGHT_CENTER)] { q.text(pos2(if i == 0 { area.left() } else { area.right() }, r.bottom() - 8.0), a, day_text(p[i].at), FontId::proportional(11.5), t.dim); }
    let mut x = area.center().x - 70.0;
    for (n, col) in [("Average", t.accent), ("1% low", t.dim)] { q.circle_filled(pos2(x, r.bottom() - 8.0), 3.5, col); x = q.text(pos2(x + 9.0, r.bottom() - 8.0), Align2::LEFT_CENTER, n, FontId::proportional(11.5), t.dim).right() + 16.0; }
    if let Some(m) = resp.hover_pos().filter(|m| area.expand(8.0).contains(*m)) {
        let i = (((m.x - area.left()) / area.width()) * (p.len() - 1) as f32).round().clamp(0.0, (p.len() - 1) as f32) as usize;
        q.circle_filled(at(i, p[i].fps), 5.0, t.accent);
        let driver = if p[i].driver.is_empty() { String::new() } else { format!("\nDriver {}", p[i].driver) };
        resp.on_hover_text(format!("{}\n{:.0} FPS, 1% low {:.0}\n{} played{driver}", date_text(p[i].at), p[i].fps, p[i].low1, crate::history::length_text(p[i].secs / 60)));
    }
}
