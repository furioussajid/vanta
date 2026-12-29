//! Theme colours and the hand-drawn widgets.
use super::play::glow;
use crate::config::{Config, FontKind, ThemeKind};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use egui::{self, *, epaint::PathStroke};

#[derive(Clone, Copy)]
pub struct Skin { pub kind: ThemeKind, pub accent: Color32, pub bg: Color32, pub card: Color32, pub line: Color32, pub text: Color32, pub dim: Color32, pub radius: u8 }
pub const HOT: Color32 = Color32::from_rgb(255, 77, 90);
pub const WARM: Color32 = Color32::from_rgb(255, 186, 64);

impl Skin {
    pub fn of(c: &Config) -> Self {
        let accent = Color32::from_rgb(c.accent[0], c.accent[1], c.accent[2]);
        let rgb = Color32::from_rgb;
        match c.theme {
            ThemeKind::Minimal => Self { kind: c.theme, accent, bg: rgb(13, 14, 16), card: Color32::from_rgba_unmultiplied(26, 27, 31, 232), line: rgb(56, 58, 66), text: rgb(244, 244, 246), dim: rgb(172, 174, 184), radius: 14 },
            ThemeKind::Neon => Self { kind: c.theme, accent, bg: rgb(6, 7, 12), card: Color32::from_rgba_unmultiplied(13, 16, 26, 230), line: rgb(44, 52, 76), text: rgb(240, 246, 255), dim: rgb(160, 172, 200), radius: 0 },
            ThemeKind::Glass => Self { kind: c.theme, accent, bg: rgb(24, 29, 46), card: Color32::from_rgba_unmultiplied(200, 214, 255, 26), line: Color32::from_white_alpha(52), text: Color32::WHITE, dim: rgb(208, 216, 234), radius: 22 },
        }
    }
    pub fn apply(&self, ctx: &Context) {
        ctx.set_theme(egui::Theme::Dark);
        ctx.global_style_mut(|s| {
            let v = &mut s.visuals;
            *v = Visuals::dark();
            v.override_text_color = Some(self.text);
            // Letters sit on whole pixels: sharper. The gentler curve keeps dark text on bright buttons smooth.
            v.text_options.subpixel_binning = false;
            v.text_options.color_transfer_function = epaint::FontColorTransferFunction::Gamma(0.8);
            v.panel_fill = Color32::TRANSPARENT;
            // Solid: what lies under a menu or a hint must not show through its words.
            v.window_fill = if self.kind == ThemeKind::Glass { Color32::from_rgb(52, 62, 92) } else { self.bg.blend(self.card) };
            v.window_stroke = Stroke::new(1.0, self.line);
            v.extreme_bg_color = if self.kind == ThemeKind::Glass { Color32::from_black_alpha(60) } else { self.bg };
            v.selection.bg_fill = self.accent.gamma_multiply(0.45);
            v.selection.stroke = Stroke::new(1.0, self.accent);
            v.hyperlink_color = self.accent;
            v.slider_trailing_fill = true;
            let r = CornerRadius::same(self.radius.min(10));
            for (w, fill, line) in [(&mut v.widgets.inactive, self.line.gamma_multiply(0.6), self.line), (&mut v.widgets.hovered, self.line, self.accent.gamma_multiply(0.7)), (&mut v.widgets.active, self.line, self.accent), (&mut v.widgets.open, self.line, self.accent)] {
                w.bg_fill = fill; w.weak_bg_fill = fill; w.corner_radius = r; w.bg_stroke = Stroke::new(1.0, line); w.fg_stroke = Stroke::new(1.2, self.text); w.expansion = 0.0;
            }
            v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.line);
            s.spacing.item_spacing = vec2(10.0, 9.0);
            s.spacing.button_padding = vec2(13.0, 7.0);
            s.spacing.interact_size.y = 30.0;
            s.spacing.slider_width = 170.0;
            for (k, z) in [(TextStyle::Body, 14.5), (TextStyle::Button, 14.5), (TextStyle::Small, 12.5)] { s.text_styles.insert(k, FontId::proportional(z)); }
        });
    }
    /// Page colour with a little light from above.
    pub fn backdrop(&self, ctx: &Context) {
        let r = ctx.content_rect();
        let p = ctx.layer_painter(LayerId::background());
        p.rect_filled(r, 0, self.bg);
        match self.kind {
            ThemeKind::Glass => { glow(&p, r.left_top() + vec2(160.0, 40.0), r.width() * 0.8, self.accent.gamma_multiply(0.28)); glow(&p, r.right_bottom(), r.width() * 0.7, Color32::from_rgb(120, 90, 200).gamma_multiply(0.32)); }
            ThemeKind::Neon => glow(&p, r.right_top(), r.width() * 0.6, self.accent.gamma_multiply(0.13)),
            ThemeKind::Minimal => {}
        }
    }
    /// A game's wide art. On Home it stays behind the button; elsewhere it is only a hint at the top.
    pub fn art(&self, ctx: &Context, t: &TextureHandle, alpha: f32, strength: f32, home: bool) {
        let r = ctx.content_rect();
        let size = t.resolution_vec2();
        let scale = (r.width() / size.x).max(r.height() / size.y);
        let show = r.size() / (size * scale);
        let uv = Rect::from_center_size(pos2(0.5, 0.5), show);
        let mut m = Mesh::with_texture(t.id());
        let (nx, ny) = (24, 20);
        let ease = |x: f32| { let x = x.clamp(0.0, 1.0); x * x * (3.0 - 2.0 * x) };
        for y in 0..=ny { for x in 0..=nx {
            let (u, v) = (x as f32 / nx as f32, y as f32 / ny as f32);
            // Darker where words sit: the top bar and the lower half.
            let k = if home { strength * (0.35 + 0.65 * ease(v / 0.2)) * (1.0 - 0.85 * ease((v - 0.45) / 0.45)) } else { 0.32 * strength * (1.0 - ease(v / 0.75)) };
            let tint = if self.kind == ThemeKind::Neon { Color32::WHITE.lerp_to_gamma(self.accent, 0.14) } else { Color32::WHITE };
            m.vertices.push(epaint::Vertex { pos: pos2(r.left() + r.width() * u, r.top() + r.height() * v), uv: pos2(uv.left() + uv.width() * u, uv.top() + uv.height() * v), color: tint.gamma_multiply((k * alpha).clamp(0.0, 1.0)) });
            if x < nx && y < ny { let i = (y * (nx + 1) + x) as u32; let d = nx as u32 + 1; m.add_triangle(i, i + 1, i + d); m.add_triangle(i + 1, i + d, i + d + 1); }
        } }
        ctx.layer_painter(LayerId::background()).add(m);
    }
    /// A block of content. Space and a hairline separate blocks, not boxes.
    pub fn card<R>(&self, ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
        ui.add_space(12.0);
        let r = ui.vertical(|ui| { ui.set_min_width(ui.available_width()); add(ui) }).inner;
        self.rule(ui);
        r
    }
    fn rule(&self, ui: &mut Ui) {
        ui.add_space(14.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, self.line.gamma_multiply(0.8)));
    }
    /// Settings block: what it is on the left, the controls on the right.
    pub fn section<R>(&self, ui: &mut Ui, title: &str, help: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
        ui.add_space(16.0);
        let r = ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(270.0, 0.0), Layout::top_down(Align::Min), |ui| { ui.set_width(270.0); ui.label(RichText::new(title).font(bold(24.0))); if !help.is_empty() { self.dim(ui, help); } });
            ui.add_space(34.0);
            ui.vertical(|ui| { ui.set_width(ui.available_width()); ui.spacing_mut().item_spacing.y = 12.0; add(ui) }).inner
        }).inner;
        self.rule(ui);
        r
    }
    pub fn dim(&self, ui: &mut Ui, s: impl Into<String>) { ui.add(Label::new(RichText::new(s).color(self.dim).size(13.5)).wrap()); }
    pub fn title(&self, ui: &mut Ui, s: &str) { ui.label(RichText::new(s).font(bold(21.0))); }
    pub fn primary(&self, ui: &mut Ui, s: &str) -> Response {
        let r = ui.add(Button::new(RichText::new(s).font(bold(18.0)).color(self.on_accent())).fill(self.accent).stroke(Stroke::NONE));
        // An outline in the accent colour would not show on it.
        own_mark(ui, &r);
        if r.has_focus() { ui.painter().rect_stroke(r.rect, self.radius.min(10), Stroke::new(2.0, self.text), StrokeKind::Outside); }
        r
    }
    pub fn on_accent(&self) -> Color32 { let c = self.accent; if c.r() as u32 * 3 + c.g() as u32 * 6 + c.b() as u32 > 1200 { Color32::from_rgb(8, 14, 24) } else { Color32::WHITE } }
}

/// Titles and buttons.
pub fn bold(size: f32) -> FontId { sized(size, "bold", 0) }
/// Live values, where digits matter most.
pub fn num(size: f32) -> FontId { sized(size, "num", 1) }
/// The word on the big button.
pub fn hero(size: f32) -> FontId { sized(size, "hero", 2) }
/// Fonts of the same size differ in width, so each has its own factor in thousandths.
static FIT: [AtomicU32; 3] = [const { AtomicU32::new(1000) }; 3];
fn sized(size: f32, family: &str, i: usize) -> FontId {
    let s = size * FIT[i].load(Relaxed) as f32 / 1000.0;
    // Whole sizes are sharper. Large words can grow smoothly.
    FontId::new(if s < 40.0 { s.round() } else { s }, FontFamily::Name(family.into()))
}

/// The mix uses each font for what it does best: Segoe UI for small text, Outfit for titles,
/// Space Grotesk for numbers, Sora for the big button.
pub fn set_fonts(ctx: &Context, kind: FontKind) {
    let dir = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default()).join("Fonts");
    let mut f = FontDefinitions::default();
    let mut add = |n: &str, d: FontData| { f.font_data.insert(n.into(), std::sync::Arc::new(d)); };
    let system = std::fs::read(dir.join("segoeui.ttf")).ok().map(|b| add("segoe", FontData::from_owned(b))).is_some();
    let system = system && std::fs::read(dir.join("seguisb.ttf")).ok().map(|b| add("segoe-bold", FontData::from_owned(b))).is_some();
    add("outfit", FontData::from_static(include_bytes!("../../assets/Outfit-Regular.ttf")));
    add("outfit-bold", FontData::from_static(include_bytes!("../../assets/Outfit-SemiBold.ttf")));
    add("sora", FontData::from_static(include_bytes!("../../assets/Sora-Regular.ttf")));
    add("sora-bold", FontData::from_static(include_bytes!("../../assets/Sora-SemiBold.ttf")));
    add("grotesk", FontData::from_static(include_bytes!("../../assets/SpaceGrotesk-Medium.ttf")));
    add("grotesk-bold", FontData::from_static(include_bytes!("../../assets/SpaceGrotesk-Bold.ttf")));
    let segoe = if system { ("segoe", "segoe-bold", 840) } else { ("outfit", "outfit-bold", 860) };
    let (outfit, sora, grotesk) = (("outfit", "outfit-bold", 860), ("sora", "sora-bold", 760), ("grotesk", "grotesk-bold", 820));
    let (body, title, number, big) = match kind {
        FontKind::Mix => (segoe, outfit, grotesk, sora),
        FontKind::Segoe => (segoe, segoe, segoe, segoe), FontKind::Outfit => (outfit, outfit, outfit, outfit), FontKind::Sora => (sora, sora, sora, sora), FontKind::Grotesk => (grotesk, grotesk, grotesk, grotesk),
    };
    let base = f.families[&FontFamily::Proportional].clone();
    for (fam, n) in [(FontFamily::Proportional, body.0), (FontFamily::Name("bold".into()), title.1), (FontFamily::Name("num".into()), number.1), (FontFamily::Name("hero".into()), big.1)] {
        // Segoe UI fills in letters the others lack.
        let mut v = vec![n.to_string()];
        if system && n != "segoe" { v.push("segoe".into()); }
        v.extend(base.iter().cloned());
        f.families.insert(fam, v);
    }
    for (slot, k) in FIT.iter().zip([title.2, number.2, big.2]) { slot.store(k, Relaxed); }
    ctx.set_fonts(f);
}

/// Text box with the usual right-click menu.
pub fn field(ui: &mut Ui, edit: TextEdit) -> Response {
    let r = ui.add(edit);
    r.context_menu(|ui| {
        for (name, cmd) in [("Paste", ViewportCommand::RequestPaste), ("Copy", ViewportCommand::RequestCopy), ("Cut", ViewportCommand::RequestCut)] {
            if ui.button(name).clicked() { r.request_focus(); ui.ctx().send_viewport_cmd(cmd); ui.close(); }
        }
    });
    r
}

/// Left-aligned label in a fixed-width column.
pub fn cell(ui: &mut Ui, w: f32, text: impl Into<WidgetText>) -> Response {
    ui.allocate_ui_with_layout(vec2(w, 26.0), Layout::left_to_right(Align::Center), |ui| { ui.set_min_width(w); ui.add(Label::new(text).truncate()) }).inner
}

/// For things that show by themselves that they are chosen, so the controller adds no second outline.
pub fn own_mark(ui: &Ui, r: &Response) { if r.has_focus() { ui.data_mut(|d| d.insert_temp(Id::unique("own mark"), r.id)); } }

/// One raised tile in a row of equal tiles.
pub fn tile(ui: &mut Ui, t: &Skin, w: f32, add: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| { ui.set_max_width(w); Frame::new().fill(t.card).corner_radius(t.radius).inner_margin(12).show(ui, |ui| { ui.set_width(w - 24.0); add(ui) }) });
}

/// Wide button with a title, a line of detail and room for a picture on the left.
pub fn panel(ui: &mut Ui, t: &Skin, r: Rect, title: &str, detail: &str, pic: f32) -> Response {
    let resp = ui.interact(r, Id::unique(("panel", r.left() as i32)), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, title));
    own_mark(ui, &resp);
    let k = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
    let r = if resp.is_pointer_button_down_on() { r.shrink(2.0) } else { r };
    let p = ui.painter();
    let fill = if t.kind == ThemeKind::Glass { Color32::from_rgba_unmultiplied(90, 104, 150, 150) } else { t.card };
    p.rect(r, t.radius.min(16), fill.lerp_to_gamma(t.accent, 0.10 * k), Stroke::new(1.0 + 0.8 * k, t.line.lerp_to_gamma(t.accent, k)), StrokeKind::Inside);
    let x = r.left() + 20.0 + pic;
    let room = r.right() - 44.0 - x;
    for (s, font, col, y) in [(title, bold(23.0), t.text, -13.0), (detail, FontId::proportional(13.5), t.dim, 14.0)] {
        let mut job = text::LayoutJob::simple(s.into(), font, col, room);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let g = p.layout_job(job);
        p.galley(pos2(x, r.center().y + y - g.size().y / 2.0), g, col);
    }
    let c = pos2(r.right() - 24.0 + 3.0 * k, r.center().y);
    let s = Stroke::new(2.4, t.dim.lerp_to_gamma(t.accent, k));
    p.line_segment([c + vec2(-4.0, -7.0), c + vec2(3.0, 0.0)], s);
    p.line_segment([c + vec2(3.0, 0.0), c + vec2(-4.0, 7.0)], s);
    resp
}

/// The bare switch. Returns true when flipped.
pub fn switch(ui: &mut Ui, t: &Skin, on: &mut bool, label: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(42.0, 22.0), Sense::click());
    if resp.clicked() { *on = !*on; }
    resp.widget_info(|| WidgetInfo::selected(Role::Switch, true, *on, label));
    own_mark(ui, &resp);
    let k = ui.ctx().animate_bool(resp.id, *on);
    let (p, rad) = (ui.painter(), if t.radius == 0 { 0 } else { 11 });
    p.rect(r, rad, t.line.lerp_to_gamma(t.accent, k), Stroke::new(if resp.has_focus() { 2.0 } else if resp.hovered() { 1.5 } else { 0.0 }, t.text), StrokeKind::Outside);
    let c = pos2(egui::lerp(r.left() + 11.0..=r.right() - 11.0, k), r.center().y);
    let col = if *on { t.on_accent() } else { t.text };
    if t.radius == 0 { p.rect_filled(Rect::from_center_size(c, vec2(14.0, 14.0)), 0, col); } else { p.circle_filled(c, 8.0, col); }
    resp.clicked()
}

/// Switch with a label and an optional explanation. Returns true when flipped.
pub fn toggle(ui: &mut Ui, t: &Skin, on: &mut bool, label: &str, help: &str) -> bool {
    let old = *on;
    ui.horizontal(|ui| {
        switch(ui, t, on, label);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add_space(if help.is_empty() { 3.0 } else { 1.0 });
            if ui.add(Label::new(label).sense(Sense::click()).selectable(false)).clicked() { *on = !*on; }
            if !help.is_empty() { t.dim(ui, help); }
        });
    });
    *on != old
}

pub fn choice<T: PartialEq + Copy>(ui: &mut Ui, label: &str, v: &mut T, all: &[(T, &str)]) -> bool {
    let mut hit = false;
    ui.horizontal(|ui| {
        cell(ui, 130.0, label);
        for (x, n) in all { hit |= ui.selectable_value(v, *x, *n).changed(); }
    });
    hit
}

pub fn warmth(t: &Skin, v: Option<f32>, limit: f32) -> Color32 { match v { Some(v) if v >= limit => HOT, Some(v) if v >= limit - 8.0 => WARM, _ => t.accent } }

pub struct Line<'a> { pub name: &'a str, pub col: Color32, pub pts: Vec<Option<f32>> }
pub fn chart(ui: &mut Ui, t: &Skin, h: f32, unit: &str, lines: &[Line]) {
    let top = lines.iter().flat_map(|l| l.pts.iter().flatten()).copied().fold(1.0, f32::max) * 1.12;
    if lines.len() > 1 || !lines[0].name.is_empty() {
        ui.horizontal(|ui| for l in lines { let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover()); ui.painter().rect_filled(r.shrink(1.0), 2, l.col); t.dim(ui, l.name); });
    }
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let p = ui.painter_at(r);
    let area = Rect::from_min_max(r.min + vec2(44.0, 6.0), r.max - vec2(4.0, 6.0));
    for i in 0..=3 {
        let y = area.bottom() - area.height() * i as f32 / 3.0;
        p.hline(area.x_range(), y, Stroke::new(1.0, t.line.gamma_multiply(0.7)));
        p.text(pos2(area.left() - 7.0, y.clamp(r.top() + 7.0, r.bottom() - 7.0)), Align2::RIGHT_CENTER, format!("{:.0}", top * i as f32 / 3.0), FontId::proportional(11.5), t.dim);
    }
    let mut tip = vec![];
    for l in lines {
        let n = l.pts.len();
        if n < 2 { continue; }
        let at = |i: usize, v: f32| pos2(area.left() + area.width() * i as f32 / (n - 1) as f32, area.bottom() - area.height() * (v / top).min(1.0));
        // Missing values leave a gap instead of a made-up line.
        for run in (0..n).collect::<Vec<_>>().chunk_by(|a, b| l.pts[*a].is_some() && l.pts[*b].is_some()) {
            let pts: Vec<Pos2> = run.iter().filter_map(|&i| l.pts[i].map(|v| at(i, v))).collect();
            if pts.len() < 2 { continue; }
            if t.kind == ThemeKind::Neon { p.line(pts.clone(), PathStroke::new(5.0, l.col.gamma_multiply(0.2))); }
            p.line(pts, PathStroke::new(1.8, l.col));
        }
        if let Some(m) = resp.hover_pos().filter(|m| area.contains(*m)) {
            let i = (((m.x - area.left()) / area.width()) * (n - 1) as f32).round() as usize;
            if let Some(v) = l.pts[i.min(n - 1)] { p.circle_filled(at(i, v), 3.5, l.col); tip.push(format!("{} {v:.0}{unit}", l.name)); }
        }
    }
    if !tip.is_empty() { resp.on_hover_text(tip.join("\n")); }
}

pub fn stat(ui: &mut Ui, t: &Skin, name: &str, value: impl Into<String>, col: Color32) {
    ui.vertical(|ui| { ui.spacing_mut().item_spacing.y = 0.0; ui.label(RichText::new(value).font(num(32.0)).color(col)); t.dim(ui, name); });
}
