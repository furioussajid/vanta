//! Home: the gaming mode button comes first. Under it, its settings and the last game.
use super::{App, Data, Page, art::Kind, look::*};
use crate::{config::ThemeKind, core::Cmd, library::Game, pad::{self, Buzz}, sound, state::Live};
use egui::*;
use std::{f32::consts::TAU, time::Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase { Off, Hit, On, Falling }
pub struct Fx { phase: Phase, at: Instant, known: bool, /// The travelling light waits until somebody is there again.
    rest: bool }
impl Default for Fx { fn default() -> Self { Self { phase: Phase::Off, at: Instant::now(), known: false, rest: false } } }

fn rnd(i: usize, salt: u32) -> f32 { let mut x = (i as u32).wrapping_mul(0x9E37_79B9) ^ salt.wrapping_mul(0x85EB_CA6B); x ^= x >> 15; x = x.wrapping_mul(0x2C1B_3C6D); x ^= x >> 12; (x & 0xffff) as f32 / 65535.0 }
fn out3(x: f32) -> f32 { 1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(3) }

impl Fx {
    fn go(&mut self, p: Phase) { self.phase = p; self.at = Instant::now(); }
    fn t(&self) -> f32 { self.at.elapsed().as_secs_f32() }
    pub fn moving(&self) -> bool { matches!(self.phase, Phase::Hit | Phase::Falling) && self.t() < 1.2 }
    /// Shows "on" in the same frame as the click. The burst plays over it and never delays anything.
    pub fn ignite(&mut self, level: f32, buzz: f32) { if !matches!(self.phase, Phase::Hit | Phase::On) { self.go(Phase::Hit); sound::play(sound::Kind::Hit, level); pad::buzz(Buzz::On, buzz); } }
    pub fn cool(&mut self, level: f32, buzz: f32) { self.go(Phase::Falling); sound::play(sound::Kind::Fall, level); pad::buzz(Buzz::Off, buzz); }
    pub fn lit(&self) -> bool { matches!(self.phase, Phase::Hit | Phase::On) }

    pub fn step(&mut self, l: &Live, online: bool, level: f32, buzz: f32) {
        if !online { return; }
        if !self.known { self.known = true; if l.gaming { self.phase = Phase::On; } return; }
        let t = self.t();
        match self.phase {
            // Follow changes made elsewhere: a game starting, the tray or the phone.
            Phase::Off if l.gaming => self.ignite(level, buzz),
            Phase::Hit if t > 1.1 && l.gaming => self.go(Phase::On),
            Phase::Hit if t > 6.0 => self.go(Phase::Off),
            Phase::On if !l.gaming => self.cool(level, buzz),
            Phase::Falling if t > 0.3 && !l.gaming => self.go(Phase::Off),
            Phase::Falling if t > 8.0 => self.go(Phase::On),
            _ => {}
        }
    }
    /// How much of the dial is lit.
    fn sweep(&self, motion: bool) -> f32 {
        let t = self.t();
        match self.phase { Phase::Off => 0.0, Phase::On => 1.0, Phase::Hit => if motion { out3(t / 0.16) } else { 1.0 }, Phase::Falling => if motion { (1.0 - out3(t / 0.25)).max(0.0) } else { 0.0 } }
    }
    /// Overall energy, used for glow.
    pub fn heat(&self) -> f32 { let t = self.t(); match self.phase { Phase::Off => 0.0, Phase::On => 1.0, Phase::Hit => 1.0 + (-t * 5.0).exp(), Phase::Falling => (1.0 - t * 4.0).max(0.0) } }
}

pub fn glow(p: &Painter, c: Pos2, r: f32, col: Color32) {
    let mut m = Mesh::default();
    m.colored_vertex(c, col);
    // Two rings of colour give a soft falloff instead of a visible cone.
    for (k, a) in [(0.45, 0.42), (1.0, 0.0)] { for i in 0..=56 { let an = i as f32 / 56.0 * TAU; m.colored_vertex(c + vec2(an.cos(), an.sin()) * r * k, col.gamma_multiply(a)); } }
    for i in 0..56u32 { m.add_triangle(0, 1 + i, 2 + i); let (a, b) = (1 + i, 58 + i); m.add_triangle(a, a + 1, b); m.add_triangle(a + 1, b, b + 1); }
    p.add(m);
}

fn dir(deg: f32) -> Vec2 { let a = deg.to_radians(); vec2(a.cos(), a.sin()) }

/// Name, value and an optional second value in a row. Returns where the next one starts.
fn item(p: &Painter, t: &Skin, at: Pos2, name: &str, value: &str, extra: Option<(String, Color32)>) -> f32 {
    let r = p.text(at, Align2::LEFT_BOTTOM, name, FontId::proportional(13.5), t.dim);
    let r = p.text(pos2(r.right() + 7.0, at.y + 4.0), Align2::LEFT_BOTTOM, value, num(23.0), t.text);
    let x = extra.map_or(r.right(), |(s, c)| p.text(pos2(r.right() + 7.0, at.y + 4.0), Align2::LEFT_BOTTOM, s, num(23.0), c).right());
    x + 26.0
}

impl App {
    /// The game Home and AI help refer to: the one running, else the last one played.
    pub fn front<'a>(&self, d: &'a Data) -> Option<&'a Game> {
        d.games.iter().find(|g| Some(&g.name) == d.live.game.as_ref()).or_else(|| d.games.iter().find(|g| g.id == self.cfg.last_game)).or(d.games.first())
    }

    /// One centred line of live numbers. Drawn once out of sight to learn its width.
    fn numbers(&self, p: &Painter, t: &Skin, l: &Live, mut x: f32, y: f32) -> f32 {
        let h = &l.hw;
        let deg = |v: Option<f32>, limit| v.map(|v| (format!("{v:.0}°"), match warmth(t, v.into(), limit) { c if c == t.accent => t.text, c => c }));
        if l.fps > 0.0 {
            x = item(p, t, pos2(x, y), "FPS", &format!("{:.0}", l.fps), None);
            if l.low1 > 0.0 { x = item(p, t, pos2(x, y), "1% low", &format!("{:.0}", l.low1), None); }
            if let Some(v) = l.latency { x = item(p, t, pos2(x, y), "Delay", &format!("{v:.0} ms"), None); }
        }
        x = item(p, t, pos2(x, y), "CPU", &format!("{:.0}%", h.cpu), deg(h.cpu_temp, self.cfg.cpu_alert));
        if let Some(g) = h.gpu { x = item(p, t, pos2(x, y), "GPU", &format!("{g:.0}%"), deg(h.gpu_temp, self.cfg.gpu_alert)); }
        x = item(p, t, pos2(x, y), "RAM", &format!("{:.1} GB", h.ram_used), None);
        if let Some(v) = l.net.ping { x = item(p, t, pos2(x, y), "Ping", &format!("{v:.0} ms"), None); }
        x
    }

    pub fn play(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        let l = &d.live;
        let area = ui.available_rect_before_wrap();
        // The glow may reach behind the top bar, so this painter is not cut to the page.
        let p = ui.ctx().layer_painter(ui.layer_id());
        let mid = area.center().x - 7.0;
        let foot = area.bottom() - 22.0;
        let top = foot - 134.0;

        // The button, as large as the space above the panels allows.
        let r = ((top - area.top() - 78.0) / 2.0).clamp(110.0, 220.0);
        let c = pos2(mid, area.top() + 12.0 + r);
        self.dial(ui, &p, t, l, c, r, area.width());

        let (apps, services) = (if self.cfg.close_apps { self.cfg.apps.len() } else { 0 }, self.cfg.services.len());
        let count = |n: usize, s: &str| format!("{n} {s}{}", if n == 1 { "" } else { "s" });
        let chosen = match (apps, services) { (0, 0) => String::new(), (a, 0) => count(a, "app"), (0, s) => count(s, "service"), (a, s) => format!("{} and {}", count(a, "app"), count(s, "service")) };
        let (line, col) = if let Some(a) = &l.alert { (a.clone(), HOT) }
            else if l.busy && l.gaming { ("Closing your apps in the background".into(), t.dim) }
            else if l.busy { ("Opening your apps again".into(), t.dim) }
            else if let Some(g) = &l.game { (format!("Playing {g}"), t.text) }
            else if l.gaming { (if l.replay == "Ready" { "Ready to play. Instant replay is recording.".into() } else { "Ready to play".into() }, t.text) }
            else if !d.ready && d.online { ("Finish setup to see FPS and heat".into(), WARM) }
            else if self.cfg.auto_detect { ("Also turns on by itself when a game starts".into(), t.dim) } else { (String::new(), t.dim) };
        p.text(pos2(mid, c.y + r + 27.0), Align2::CENTER_CENTER, line, bold(20.0), col);

        let gap = 14.0;
        let w = ((area.width() - 40.0).min(1140.0) - 2.0 * gap) / 3.0;
        let at = |i: f32| Rect::from_min_size(pos2(mid - 1.5 * w - gap + i * (w + gap), top), vec2(w, 88.0));
        if panel(ui, t, at(0.0), "Apps to close", &if chosen.is_empty() { "Nothing chosen yet".to_string() } else { format!("{chosen} chosen") }, 0.0).clicked() { self.page = Page::Boost; }
        if !d.ready && d.online {
            if panel(ui, t, at(1.0), if l.setting_up { "Waiting for Windows" } else { "Finish setup" }, "One permission for FPS, heat and phone", 0.0).clicked() { self.cmd(Cmd::Setup); }
        } else {
            let on: Vec<&str> = [(self.cfg.set_power, "power plan"), (self.cfg.set_game_mode, "Game Mode"), (self.cfg.disable_dvr, "recording off"), (self.cfg.net_tune, "network")].iter().filter(|x| x.0).map(|x| x.1).collect();
            let s = on.join(", ");
            let s = s.chars().next().map(|c| c.to_uppercase().collect::<String>() + &s[c.len_utf8()..]).unwrap_or("Nothing turned on".into());
            if panel(ui, t, at(1.0), "Gaming mode options", &s, 0.0).clicked() { self.page = Page::Mode; }
        }
        let q = at(2.0);
        if l.game.is_some() {
            if panel(ui, t, q, "Save replay", &format!("The last {} seconds, or press {}", self.cfg.replay_secs, self.cfg.key_replay), 0.0).clicked() { self.cmd(Cmd::SaveReplay); }
        } else if let Some(g) = self.front(d).cloned() {
            let name = g.name.replace(['™', '®'], "");
            let note = d.reports.iter().find(|r| r.game == g.name && r.fps > 0.0).map_or("Turns gaming mode on and starts it".into(), |r| format!("Last session: {:.0} FPS", r.fps));
            let hit = panel(ui, t, q, &format!("Play {name}"), &note, 50.0).clicked();
            let pic = Rect::from_min_size(q.min + vec2(12.0, 10.0), vec2(45.0, 68.0));
            if let Some(x) = self.art.get(ui.ctx(), &g, Kind::Cover) { let s = x.resolution_vec2(); let k = (pic.width() / s.x).max(pic.height() / s.y); Image::new(&x).uv(Rect::from_center_size(pos2(0.5, 0.5), pic.size() / (s * k))).corner_radius(t.radius.min(6)).paint_at(ui, pic); }
            if hit { self.fx.ignite(self.cfg.level(), self.cfg.buzz()); self.cmd(Cmd::Launch { id: g.id.clone() }); }
        } else if panel(ui, t, q, "Add a game", "Choose its program file", 0.0).clicked() { self.page = Page::Library; }

        // The help for the controller takes this place while one is in use.
        if self.cfg.home_numbers && !self.pad.on {
        let wide = self.numbers(&p.with_clip_rect(Rect::NOTHING), t, l, 0.0, foot) - 26.0;
        self.numbers(&p, t, l, mid - wide / 2.0, foot);
        }

        ui.allocate_rect(area, Sense::hover());
        if self.fx.moving() { ui.ctx().request_repaint(); }
        else if self.cfg.motion && l.gaming && ui.input(|i| i.focused) {
            let (now, still) = ui.input(|i| (i.time as f32, i.pointer.time_since_last_movement()));
            // Somebody is back: the light sets off again with its next round.
            if !self.fx.rest { ui.ctx().request_repaint_after(std::time::Duration::from_millis(33)); }
            else if still <= 30.0 { ui.ctx().request_repaint_after(std::time::Duration::from_secs_f32((1.0 - (now * 0.32).fract()) / 0.32 + 0.02)); }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn dial(&mut self, ui: &mut Ui, p: &Painter, t: &Skin, l: &Live, mut c: Pos2, r: f32, span: f32) {
        let motion = self.cfg.motion;
        let now = ui.input(|i| i.time) as f32;
        let (fx, el) = (self.fx.phase, self.fx.t());
        let (sweep, heat) = (self.fx.sweep(motion), self.fx.heat());
        let q = r / 215.0;
        if motion && fx == Phase::Hit { c += vec2((el * 91.0).sin(), (el * 113.0).cos()) * 5.0 * (-el * 11.0).exp(); }
        // In the steady state one bright spot travels round the dial. Only its few ticks are drawn again, and after half a
        // minute without the mouse it stops, always outside the dial.
        let spot = (now * 0.32).fract() * 1.25 - 0.12;
        if !(-0.09..1.09).contains(&spot) { self.fx.rest = ui.input(|i| i.pointer.time_since_last_movement()) > 30.0; }
        let travels = fx == Phase::On && motion && !self.fx.rest;
        let resp = ui.interact(Rect::from_center_size(c, Vec2::splat(r * 2.0)), Id::unique("dial"), Sense::click());
        resp.widget_info(|| WidgetInfo::selected(Role::Switch, true, l.gaming, "Gaming mode"));
        let hover = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
        glow(p, c, r * (1.7 + heat * 0.7), t.accent.gamma_multiply(0.10 + 0.10 * hover + heat * 0.27));
        p.circle_filled(c, r * 1.02, Color32::from_black_alpha(150));

        let r = r * if resp.is_pointer_button_down_on() { 0.965 } else { 1.0 + 0.02 * hover };

        // 270 degrees of ticks, a long one every ten. Fewer when small, so they stay separate.
        let n = if q < 0.75 { 61 } else { 121 };
        for i in 0..n {
            let x = i as f32 / (n - 1) as f32;
            let v = dir(135.0 + 270.0 * x);
            let on = x <= sweep && sweep > 0.0;
            let major = i % 10 == 0;
            let edge = (1.0 - (sweep - x).abs() * 14.0).max(0.0) * if self.fx.moving() { 1.0 } else { 0.0 };
            let run = if travels { (1.0 - (spot - x).abs() * 11.0).max(0.0) } else { 0.0 };
            let col = if on { t.accent.lerp_to_gamma(Color32::WHITE, (edge + run * 0.8).min(1.0)) } else { Color32::from_white_alpha((70.0 + 90.0 * hover) as u8) };
            let inner = r * if major { 0.83 } else { 0.885 } - (edge + run * 0.5) * r * 0.04;
            let (a, b) = (c + v * inner, c + v * r * 0.965);
            if on && t.kind != ThemeKind::Minimal { p.line_segment([a, b], Stroke::new(8.0 * q.max(0.6), t.accent.gamma_multiply(0.13 + 0.2 * edge))); }
            p.line_segment([a, b], Stroke::new(if major { 3.6 } else { 2.2 } * q.max(0.7), col));
        }
        let (big, small) = match fx {
            Phase::Off | Phase::Falling => ("Turn on", "Gaming mode"),
            _ => ("On", "Click to turn off"),
        };
        let pop = if fx == Phase::Hit && motion { 1.0 + 0.30 * (-el * 11.0).exp() } else { 1.0 };
        p.text(c - vec2(0.0, r * 0.07), Align2::CENTER_CENTER, big, hero(r * 0.36 * pop), t.text);
        p.text(c + vec2(0.0, r * 0.26), Align2::CENTER_CENTER, small, FontId::proportional((r * 0.10).clamp(13.0, 18.0)), if self.fx.lit() { t.accent } else { t.dim });

        if fx == Phase::Hit && motion {
            for (k, delay) in [(1.0, 0.0), (0.55, 0.07)] {
                let x = (el - delay) / 0.8;
                if (0.0..1.0).contains(&x) { p.circle_stroke(c, r + out3(x) * span * 0.62, Stroke::new(16.0 * (1.0 - x) * k + 0.5, t.accent.lerp_to_gamma(Color32::WHITE, 0.35 * (1.0 - x)).gamma_multiply((1.0 - x).powi(2) * k))); }
            }
            for i in 0..70 {
                let (a, sp, life) = (rnd(i, 1) * 360.0, 0.35 + rnd(i, 2) * 1.25, 0.35 + rnd(i, 3) * 0.6);
                let x = el / life;
                if x >= 1.0 { continue; }
                let at = |x: f32| c + dir(a) * (r + out3(x) * sp * r * 1.9) + vec2(0.0, x * x * 70.0);
                p.line_segment([at((x - 0.07).max(0.0)), at(x)], Stroke::new(1.2 + 2.0 * rnd(i, 4) * (1.0 - x), Color32::WHITE.lerp_to_gamma(t.accent, (x * 2.4).min(1.0)).gamma_multiply(1.0 - x)));
            }
            p.rect_filled(ui.ctx().content_rect(), 0, Color32::WHITE.gamma_multiply(0.22 * (-el * 14.0).exp()));
        }
        if resp.clicked() {
            self.flip_gaming(false);
        }
    }

    /// Cover art that lifts on hover. Games without any art get their own icon.
    pub fn poster(&mut self, ui: &mut Ui, t: &Skin, g: &crate::library::Game, r: Rect) -> Response {
        let resp = ui.interact(r, Id::unique(("poster", &g.id)), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Open {}", g.name)));
        let k = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
        let r = r.translate(vec2(0.0, -7.0 * k));
        let p = ui.painter();
        let rad = t.radius.min(12);
        if k > 0.0 { glow(p, r.center(), r.height() * 0.85, t.accent.gamma_multiply(0.34 * k)); }
        if let Some(x) = self.art.get(ui.ctx(), g, Kind::Cover) {
            // Fill the poster without stretching.
            let s = x.resolution_vec2();
            let k = (r.width() / s.x).max(r.height() / s.y);
            Image::new(&x).uv(Rect::from_center_size(pos2(0.5, 0.5), r.size() / (s * k))).corner_radius(rad).paint_at(ui, r);
        } else {
            let seed = g.name.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
            let hue = ecolor::Hsva::new((seed % 360) as f32 / 360.0, 0.70, 0.07, 1.0);
            p.rect_filled(r, rad, hue);
            if let Some(x) = self.art.get(ui.ctx(), g, Kind::Icon) { let s = r.width() * 0.56; Image::new(&x).paint_at(ui, Rect::from_center_size(r.center() - vec2(0.0, r.height() * 0.10), Vec2::splat(s))); }
            let job = text::LayoutJob::simple(g.name.clone(), bold((r.width() * 0.135).max(14.0)), Color32::WHITE, r.width() - 16.0);
            let gal = ui.painter().layout_job(job);
            ui.painter().with_clip_rect(r).galley(pos2(r.left() + 8.0, r.bottom() - gal.size().y - 9.0), gal, Color32::WHITE);
        }
        ui.painter().rect_stroke(r, rad, Stroke::new(1.0 + 1.5 * k, t.text.gamma_multiply(0.16).lerp_to_gamma(t.accent, k)), StrokeKind::Inside);
        resp
    }
}
